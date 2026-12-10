//! The requests: latest.json, and the download of this platform's file (update.rs check and download, with the
//! plugin's headers). Only https URLs are fetched (http only on this computer's loopback, for tests and
//! update-e2e.mjs), and a redirect never leaves https.
//!
//! The download is written to a file of its own while a worker thread reads it; the calling thread watches it every
//! TICK: "취소" (`cancel`) and the stall rule return at once, while the worker stops at its next read (at the latest
//! after the per-read timeout) and removes what it wrote. Nothing is returned before the file is verified.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use url::Url;

use crate::manifest::{self, Checked, Manifest, Update};
use crate::{Error, Problem, io_error, signature, staging};

/// latest.json is small; anything bigger is not it.
const MANIFEST_MAX: u64 = 1024 * 1024;
/// The largest updater file accepted (the real ones are a few hundred MB): latest.json is not signed, and a file
/// without end would otherwise fill the disk before its signature is checked.
const DOWNLOAD_MAX: u64 = 2 * 1024 * 1024 * 1024;
/// How often the calling thread looks at the download (progress, 취소, the stall rule).
const TICK: Duration = Duration::from_millis(100);
/// "Not known yet" in Shared::total.
const UNKNOWN: u64 = u64::MAX;

/// update.rs's limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    /// Every request.
    pub connect: Duration,
    /// Each read of every request (a slow download goes on, a dead one ends).
    pub read: Duration,
    /// latest.json: the whole request.
    pub check: Duration,
    /// The download is dropped when no data came for this long (a laptop that slept, a Wi-Fi switch).
    pub stall: Duration,
}

impl Default for Timeouts {
    fn default() -> Timeouts {
        Timeouts {
            connect: Duration::from_secs(15),
            read: Duration::from_secs(60),
            check: Duration::from_secs(20),
            stall: Duration::from_secs(90),
        }
    }
}

/// What a download must be to be kept: signed with the app's key for this platform's file.
#[derive(Clone, Copy, Debug)]
pub struct Verify<'a> {
    /// The public key the app compiles in (tauri.conf.json `pubkey`: base64 of the minisign public key text).
    pub pubkey: &'a str,
    /// kind::expected_file_suffix of this copy.
    pub file_suffix: &'a str,
}

/// A downloaded and verified file, in a folder of its own (staging::download_dir). Kept until `discard` (a retry
/// installs it again without a download); a leftover is removed at a later launch (staging::clean_stale).
#[derive(Debug)]
pub struct Downloaded {
    pub(crate) version: String,
    pub(crate) dir: PathBuf,
    pub(crate) file: PathBuf,
}

impl Downloaded {
    /// The version it is (latest.json's, verified against the signature).
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Removes the download and its folder. Not on Windows after run_installer: the installer runs from there.
    pub fn discard(self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The updater's HTTP client.
#[derive(Clone, Debug)]
pub struct Client {
    app: String,
    user_agent: String,
    timeouts: Timeouts,
}

/// Whether `host` (of a URL) is this computer itself.
fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// A URL the updater may fetch: https, or http on this computer.
pub fn allowed_url(text: &str) -> Result<Url, Error> {
    let url = Url::parse(text).map_err(|e| Error::new(Problem::Other, format!("{text:?}: {e}")))?;
    match url.scheme() {
        "https" => Ok(url),
        "http" if url.host_str().is_some_and(is_loopback_host) => Ok(url),
        _ => Err(Error::new(Problem::Other, format!("{url} is not https"))),
    }
}

fn network(url: &Url, e: impl std::fmt::Display) -> Error {
    Error::new(Problem::Network, format!("{url}: {e}"))
}

impl Client {
    /// `app`: APP_NAME (the temp folders' names); `app_version` goes into the User-Agent.
    pub fn new(app: &str, app_version: &str) -> Client {
        Client::with_timeouts(app, app_version, Timeouts::default())
    }

    pub fn with_timeouts(app: &str, app_version: &str, timeouts: Timeouts) -> Client {
        Client { app: app.to_string(), user_agent: format!("easy-study-desktop/{app_version}"), timeouts }
    }

    /// An agent for `url`: the OS's certificate verifier and trust store as es-api, redirects followed (GitHub's
    /// latest/download answers with two) but never from https to http, status codes as answers, no proxy on loopback.
    fn agent(&self, url: &Url, whole: Option<Duration>) -> Agent {
        let tls = TlsConfig::builder().provider(TlsProvider::Rustls).root_certs(RootCerts::PlatformVerifier).build();
        let loopback = url.host_str().is_some_and(is_loopback_host);
        let mut config = Agent::config_builder()
            .http_status_as_error(false)
            .https_only(url.scheme() == "https")
            .timeout_connect(Some(self.timeouts.connect))
            .timeout_per_read(Some(self.timeouts.read))
            .timeout_global(whole)
            .user_agent(self.user_agent.as_str())
            .tls_config(tls);
        if loopback {
            config = config.proxy(None);
        }
        config.build().into()
    }

    /// Fetches latest.json from `endpoint` and evaluates it for this copy (`current`: this build's version, `keys`:
    /// kind::platform_keys). No content (204) and no release yet (404: before the first one, or without latest.json)
    /// mean nothing newer; any other status is the network's problem.
    pub fn check(&self, endpoint: &str, current: &str, keys: &[String]) -> Result<Checked, Error> {
        let url = allowed_url(endpoint)?;
        let agent = self.agent(&url, Some(self.timeouts.check));
        let response = agent.get(url.as_str()).header("Accept", "application/json").call().map_err(|e| network(&url, e))?;
        match response.status().as_u16() {
            204 | 404 => return Ok(Checked::Latest),
            200..=299 => {}
            status => return Err(network(&url, format!("answered {status}"))),
        }
        let (_, mut body) = response.into_parts();
        let bytes = body.with_config().limit(MANIFEST_MAX).read_to_vec().map_err(|e| network(&url, e))?;
        manifest::evaluate(&Manifest::parse(&bytes)?, current, keys)
    }

    /// Downloads `update`'s file into a new folder in `root` (staging::staging_root of what it replaces), reporting
    /// (received, total) as it goes, and verifies it. `cancel` stops it (Problem::Cancelled; it is not reset here).
    /// On any failure nothing is left behind (a worker still blocked in a read removes its file when the read ends).
    pub fn download(
        &self,
        update: &Update,
        verify: &Verify,
        root: &Path,
        mut progress: impl FnMut(u64, Option<u64>),
        cancel: &AtomicBool,
    ) -> Result<Downloaded, Error> {
        let url = allowed_url(&update.url)?;
        let dir = staging::download_dir(root, &self.app, &update.version).map_err(|e| io_error("download folder", e))?;
        let file = dir.join(staging::file_name(&self.app, &update.version, verify.file_suffix));
        let fail = |e: Error| {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        };

        let shared = Arc::new(Shared::default());
        let started = Instant::now();
        let (tx, rx) = mpsc::channel();
        {
            let (agent, url, file, dir, shared) = (self.agent(&url, None), url.clone(), file.clone(), dir.clone(), shared.clone());
            std::thread::spawn(move || {
                let result = fetch(&agent, &url, &file, &shared, started);
                if result.is_err() {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                let _ = tx.send(result);
            });
        }
        let mut shown = None;
        let mut show = |progress: &mut dyn FnMut(u64, Option<u64>)| {
            let now = shared.progress();
            if shown != Some(now) {
                shown = Some(now);
                progress(now.0, now.1);
            }
        };
        loop {
            match rx.recv_timeout(TICK) {
                Ok(Ok(())) => break,
                Ok(Err(e)) => return fail(e),
                Err(RecvTimeoutError::Timeout) => {
                    show(&mut progress);
                    if cancel.load(SeqCst) {
                        shared.stop.store(true, SeqCst);
                        return fail(Error::new(Problem::Cancelled, "cancelled"));
                    }
                    let idle = started.elapsed().saturating_sub(Duration::from_millis(shared.last_data.load(SeqCst)));
                    if idle > self.timeouts.stall {
                        shared.stop.store(true, SeqCst);
                        return fail(network(&url, format!("no data for {} s", idle.as_secs())));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return fail(Error::new(Problem::Other, "the download's thread ended")),
            }
        }
        show(&mut progress);
        match signature::verify_file(verify.pubkey, &update.signature, &file, &update.version, verify.file_suffix) {
            Ok(()) => Ok(Downloaded { version: update.version.clone(), dir, file }),
            Err(e) => fail(e),
        }
    }
}

/// What the worker and the watching thread share.
struct Shared {
    received: AtomicU64,
    total: AtomicU64,
    /// Milliseconds after the start when data last came (the response's headers count).
    last_data: AtomicU64,
    stop: AtomicBool,
}

impl Default for Shared {
    fn default() -> Shared {
        Shared { received: AtomicU64::new(0), total: AtomicU64::new(UNKNOWN), last_data: AtomicU64::new(0), stop: AtomicBool::new(false) }
    }
}

impl Shared {
    fn progress(&self) -> (u64, Option<u64>) {
        let total = self.total.load(SeqCst);
        (self.received.load(SeqCst), (total != UNKNOWN).then_some(total))
    }

    fn data_came(&self, started: Instant) {
        self.last_data.store(started.elapsed().as_millis() as u64, SeqCst);
    }
}

/// The worker: the request (the plugin's Accept header; no content coding, so the length is the file's) and the
/// body into `file`.
fn fetch(agent: &Agent, url: &Url, file: &Path, shared: &Shared, started: Instant) -> Result<(), Error> {
    let response = agent
        .get(url.as_str())
        .header("Accept", "application/octet-stream")
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|e| network(url, e))?;
    shared.data_came(started);
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(network(url, format!("download request failed with status {status}")));
    }
    let total = response.headers().get("Content-Length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let too_big = || Error::new(Problem::WrongFile, format!("{url}: larger than {DOWNLOAD_MAX} bytes"));
    if total.is_some_and(|t| t > DOWNLOAD_MAX) {
        return Err(too_big());
    }
    shared.total.store(total.unwrap_or(UNKNOWN), SeqCst);
    let mut out = File::create(file).map_err(|e| io_error("writing the download", e))?;
    let mut body = response.into_body().into_reader();
    let mut buf = vec![0; 256 * 1024];
    let mut received = 0u64;
    loop {
        if shared.stop.load(SeqCst) {
            return Err(Error::new(Problem::Cancelled, "stopped"));
        }
        let n = body.read(&mut buf).map_err(|e| network(url, e))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > DOWNLOAD_MAX {
            return Err(too_big());
        }
        out.write_all(&buf[..n]).map_err(|e| io_error("writing the download", e))?;
        shared.received.store(received, SeqCst);
        shared.data_came(started);
    }
    // On disk before anything is replaced with it (an AppImage is renamed into place).
    out.sync_all().map_err(|e| io_error("writing the download", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_this_computer() {
        assert!(allowed_url("https://github.com/Wooangha/easy-study-releases/releases/latest/download/latest.json").is_ok());
        for local in ["http://127.0.0.1:5399/latest.json", "http://localhost:1/x", "http://[::1]:2/x"] {
            assert!(allowed_url(local).is_ok(), "{local}");
        }
        for bad in ["http://example.com/latest.json", "http://192.168.0.2/x", "file:///tmp/latest.json", "ftp://x/y", "not a url"] {
            assert_eq!(allowed_url(bad).unwrap_err().problem, Problem::Other, "{bad}");
        }
        assert_eq!(crate::ENDPOINT, "https://github.com/Wooangha/easy-study-releases/releases/latest/download/latest.json");
        assert!(allowed_url(crate::ENDPOINT).is_ok());
    }

    #[test]
    fn refused_urls_are_never_fetched() {
        // Refused before any connection: no network in tests.
        let client = Client::new("easy-study", "0.7.0");
        assert_eq!(client.check("http://example.com/latest.json", "0.7.0", &[]).unwrap_err().problem, Problem::Other);
        let update = Update {
            version: "0.7.1".into(),
            current: "0.7.0".into(),
            notes: None,
            date: None,
            key: "darwin-aarch64".into(),
            url: "http://example.com/easy-study_0.7.1_aarch64.app.tar.gz".into(),
            signature: String::new(),
        };
        let root = tempfile::tempdir().unwrap();
        let verify = Verify { pubkey: "", file_suffix: "_aarch64.app.tar.gz" };
        let err = client.download(&update, &verify, root.path(), |_, _| {}, &AtomicBool::new(false)).unwrap_err();
        assert_eq!(err.problem, Problem::Other);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
