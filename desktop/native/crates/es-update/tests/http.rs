//! The updater's requests against a small HTTP server on 127.0.0.1 (a port the system picks; nothing else is
//! contacted): latest.json and its answers, and the download — its headers, progress, signature, a stall, 취소 — down to
//! the install of what it fetched into folders of the test. Signatures come from a throwaway key made in memory.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use es_update::{Checked, Client, Problem, Timeouts, Update, Verify};

/// A request the server got.
#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: Vec<(String, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn read_request(stream: &mut BufReader<TcpStream>) -> Option<Seen> {
    let mut line = String::new();
    stream.read_line(&mut line).ok()?;
    let path = line.split_whitespace().nth(1)?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        stream.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (n, v) = h.split_once(':')?;
        headers.push((n.trim().to_string(), v.trim().to_string()));
    }
    Some(Seen { path, headers })
}

type Seens = Arc<Mutex<Vec<Seen>>>;

/// A server that answers every connection (each on its own thread) with `answer`; returns its origin and what it saw.
fn serve(answer: impl Fn(&Seen, &mut TcpStream) + Send + Sync + 'static) -> (String, Seens) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let seen: Seens = Arc::default();
    let (answer, log) = (Arc::new(answer), seen.clone());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let (answer, log) = (answer.clone(), log.clone());
            thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                if let Some(request) = read_request(&mut reader) {
                    log.lock().unwrap().push(request.clone());
                    answer(&request, reader.get_mut());
                }
            });
        }
    });
    (origin, seen)
}

fn respond(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// A throwaway key, made in memory (never a file, never the release key).
struct TestKey(minisign::KeyPair);

impl TestKey {
    fn new() -> TestKey {
        TestKey(minisign::KeyPair::generate_unencrypted_keypair().unwrap())
    }

    /// As tauri.conf.json holds it.
    fn pubkey(&self) -> String {
        b64(self.0.pk.to_box().unwrap().into_string().as_bytes())
    }

    /// As latest.json holds it: what `tauri signer sign --app-version <version>` writes for `file`.
    fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
        let comment = format!("timestamp:1790628524\tfile:{file}\tversion:{version}");
        let sig = minisign::sign(Some(&self.0.pk), &self.0.sk, data, Some(&comment), Some("signature from tauri secret key")).unwrap();
        b64(sig.to_string().as_bytes())
    }
}

fn timeouts() -> Timeouts {
    Timeouts { connect: Duration::from_secs(2), read: Duration::from_secs(10), check: Duration::from_secs(1), stall: Duration::from_millis(400) }
}

fn client() -> Client {
    Client::with_timeouts("easy-study", "0.6.20", timeouts())
}

fn keys(list: &[&str]) -> Vec<String> {
    list.iter().map(|k| k.to_string()).collect()
}

fn update(url: String, signature: String) -> Update {
    Update { version: "0.7.0".into(), current: "0.6.20".into(), notes: None, date: None, key: "test".into(), url, signature }
}

/// An AppImage as far as the installer looks: ELF, then anything.
fn appimage_bytes(fill: u8, len: usize) -> Vec<u8> {
    let mut bytes = b"\x7fELF".to_vec();
    bytes.resize(len, fill);
    bytes
}

fn empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().next().is_none()
}

#[test]
fn latest_json_is_read_through_redirects() {
    let latest = serde_json::json!({
        "version": "0.7.0",
        "notes": "고친 점",
        "pub_date": "2026-12-01T00:00:00Z",
        "platforms": {
            "darwin-aarch64": { "url": "https://example.invalid/easy-study_0.7.0_aarch64.app.tar.gz", "signature": "s1" },
            "linux-x86_64-appimage": { "url": "https://example.invalid/easy-study_0.7.0_amd64.AppImage", "signature": "s2" },
        }
    })
    .to_string();
    let (origin, seen) = serve(move |req, stream| match req.path.as_str() {
        "/releases/latest/download/latest.json" => respond(stream, "302 Found", &[("Location", "/releases/download/v0.7.0/latest.json")], b""),
        "/releases/download/v0.7.0/latest.json" => respond(stream, "200 OK", &[("Content-Type", "application/json")], latest.as_bytes()),
        _ => respond(stream, "404 Not Found", &[], b""),
    });
    let endpoint = format!("{origin}/releases/latest/download/latest.json");
    let found = client().check(&endpoint, "0.6.20", &keys(&["darwin-aarch64-app", "darwin-aarch64"])).unwrap();
    let Checked::Found(u) = found else { panic!("{found:?}") };
    assert_eq!((u.version.as_str(), u.key.as_str(), u.signature.as_str()), ("0.7.0", "darwin-aarch64", "s1"));
    assert_eq!((u.notes.as_deref(), u.date.as_deref()), (Some("고친 점"), Some("2026-12-01T00:00:00Z")));
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].header("Accept"), Some("application/json"));
    assert_eq!(seen[1].header("User-Agent"), Some("easy-study-desktop/0.6.20"));
    // Up to date, and a deb install that checks through the AppImage's key.
    assert_eq!(client().check(&endpoint, "0.7.0", &keys(&["darwin-aarch64"])).unwrap(), Checked::Latest);
    assert!(matches!(client().check(&endpoint, "0.6.20", &keys(&["linux-x86_64-appimage"])).unwrap(), Checked::Found(u) if u.signature == "s2"));
    // latest.json without this platform's file.
    let err = client().check(&endpoint, "0.6.20", &keys(&["windows-x86_64-nsis", "windows-x86_64"])).unwrap_err();
    assert_eq!(err.problem, Problem::NoFile);
}

#[test]
fn what_each_answer_means() {
    let (origin, _) = serve(|req, stream| match req.path.as_str() {
        "/none" => respond(stream, "404 Not Found", &[], b"Not Found"),
        "/empty" => respond(stream, "204 No Content", &[], b""),
        "/down" => respond(stream, "503 Service Unavailable", &[], b"busy"),
        "/html" => respond(stream, "200 OK", &[], b"<html>a login page</html>"),
        "/slow" => {
            thread::sleep(Duration::from_secs(3));
            respond(stream, "200 OK", &[], b"{}");
        }
        _ => respond(stream, "500 Internal Server Error", &[], b""),
    });
    let check = |path: &str| client().check(&format!("{origin}{path}"), "0.6.20", &keys(&["darwin-aarch64"]));
    // No release yet (or no latest.json in it), nothing to say: nothing newer.
    assert_eq!(check("/none").unwrap(), Checked::Latest);
    assert_eq!(check("/empty").unwrap(), Checked::Latest);
    assert_eq!(check("/down").unwrap_err().problem, Problem::Network);
    assert_eq!(check("/html").unwrap_err().problem, Problem::Other);
    let started = Instant::now();
    assert_eq!(check("/slow").unwrap_err().problem, Problem::Network);
    assert!(started.elapsed() < Duration::from_millis(2500), "{:?}", started.elapsed());
    // Nobody listens there: a port that was just free.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let refused = client().check(&format!("http://127.0.0.1:{port}/latest.json"), "0.6.20", &[]).unwrap_err();
    assert_eq!(refused.problem, Problem::Network);
}

#[test]
fn a_download_is_verified_and_shows_its_progress() {
    let key = TestKey::new();
    let file = appimage_bytes(7, 700_000);
    let signature = key.sign(&file, "easy-study_0.7.0_amd64.AppImage", "0.7.0");
    let body = file.clone();
    let (origin, seen) = serve(move |_, stream| respond(stream, "200 OK", &[("Content-Type", "application/octet-stream")], &body));
    let root = tempfile::tempdir().unwrap();
    let pubkey = key.pubkey();
    let verify = Verify { pubkey: &pubkey, file_suffix: "_amd64.AppImage" };
    let mut seen_progress = Vec::new();
    let update = update(format!("{origin}/easy-study_0.7.0_amd64.AppImage"), signature);
    let downloaded = client().download(&update, &verify, root.path(), |r, t| seen_progress.push((r, t)), &AtomicBool::new(false)).unwrap();
    assert_eq!(std::fs::read(downloaded.path()).unwrap(), file);
    assert_eq!(downloaded.version(), "0.7.0");
    assert_eq!(downloaded.path().file_name().unwrap(), "easy-study-0.7.0_amd64.AppImage");
    let folder = downloaded.path().parent().unwrap();
    assert!(folder.file_name().unwrap().to_string_lossy().starts_with("easy-study-0.7.0-updater-") && folder.parent() == Some(root.path()));
    assert_eq!(seen_progress.last(), Some(&(file.len() as u64, Some(file.len() as u64))));
    assert!(seen_progress.windows(2).all(|w| w[0].0 <= w[1].0));
    let request = seen.lock().unwrap()[0].clone();
    assert_eq!(request.header("Accept"), Some("application/octet-stream"));
    assert_eq!(request.header("Accept-Encoding"), Some("identity"));

    // The install of what came: over an AppImage in a folder of the test.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let apps = root.path().join("Apps");
        std::fs::create_dir(&apps).unwrap();
        let installed = apps.join("easy-study_0.6.20_amd64.AppImage");
        std::fs::write(&installed, appimage_bytes(1, 1000)).unwrap();
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
        es_update::install::install_appimage(&installed, &downloaded, root.path()).unwrap();
        assert_eq!(std::fs::read(&installed).unwrap(), file);
        assert_eq!(std::fs::metadata(&installed).unwrap().permissions().mode() & 0o777, 0o755);
    }
    downloaded.discard();
    let left: Vec<_> = std::fs::read_dir(root.path()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(left.iter().all(|n| n == "Apps"), "{left:?}");
}

#[test]
fn nothing_unverified_is_kept() {
    let key = TestKey::new();
    let file = appimage_bytes(3, 50_000);
    let body = file.clone();
    let (origin, _) = serve(move |req, stream| match req.path.as_str() {
        "/missing" => respond(stream, "404 Not Found", &[], b"Not Found"),
        _ => respond(stream, "200 OK", &[], &body),
    });
    let root = tempfile::tempdir().unwrap();
    let pubkey = key.pubkey();
    let verify = Verify { pubkey: &pubkey, file_suffix: "_amd64.AppImage" };
    let url = format!("{origin}/easy-study_0.7.0_amd64.AppImage");
    let download = |update: &Update, verify: &Verify| client().download(update, verify, root.path(), |_, _| {}, &AtomicBool::new(false));
    let cases = [
        // Another key's signature.
        ("another key", update(url.clone(), TestKey::new().sign(&file, "easy-study_0.7.0_amd64.AppImage", "0.7.0")), Problem::Signature),
        // The right key, for another version (latest.json pairs a new number with an old file).
        ("another version", update(url.clone(), key.sign(&file, "easy-study_0.6.19_amd64.AppImage", "0.6.19")), Problem::Signature),
        // The right key and version, for another platform's file.
        ("another platform", update(url.clone(), key.sign(&file, "easy-study_0.7.0_aarch64.AppImage", "0.7.0")), Problem::WrongFile),
        ("not there", update(format!("{origin}/missing"), key.sign(&file, "easy-study_0.7.0_amd64.AppImage", "0.7.0")), Problem::Network),
    ];
    for (what, update, problem) in cases {
        let err = download(&update, &verify).unwrap_err();
        assert_eq!(err.problem, problem, "{what}: {err}");
        assert!(empty(root.path()), "{what}");
    }
    // This copy's key and file.
    let ok = update(url, key.sign(&file, "easy-study_0.7.0_amd64.AppImage", "0.7.0"));
    download(&ok, &verify).unwrap().discard();
    assert!(empty(root.path()));
}

#[test]
fn a_stalled_download_ends_and_a_cancelled_one_stops() {
    // Headers and the first bytes, then nothing for a while.
    let (origin, _) = serve(|_, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(&[0; 1000]);
        let _ = stream.flush();
        thread::sleep(Duration::from_secs(4));
    });
    let root = tempfile::tempdir().unwrap();
    let verify = Verify { pubkey: "", file_suffix: "_amd64.AppImage" };
    let update = update(format!("{origin}/easy-study_0.7.0_amd64.AppImage"), String::new());

    let started = Instant::now();
    let mut last = (0, None);
    let err = client().download(&update, &verify, root.path(), |r, t| last = (r, t), &AtomicBool::new(false)).unwrap_err();
    assert_eq!(err.problem, Problem::Network, "{err}");
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert!(last.0 > 0 && last.0 <= 1000 && last.1 == Some(1_000_000), "{last:?}");
    assert!(empty(root.path()));

    // 취소 as soon as data comes.
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let err = client().download(&update, &verify, root.path(), |r, _| cancel.store(r > 0, SeqCst), &cancel).unwrap_err();
    assert_eq!(err.problem, Problem::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3), "{:?}", started.elapsed());
    assert!(empty(root.path()));
}

#[cfg(unix)]
#[test]
fn a_macos_update_is_downloaded_and_swapped_in() {
    // CI's archive: one top folder easy-study.app/.
    let archive = {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let files = [("easy-study.app/Contents/MacOS/easy-study", b"new binary".as_slice(), 0o755), ("easy-study.app/Contents/Info.plist", b"<plist/>", 0o644)];
        for (path, bytes, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, path, bytes).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    };
    let key = TestKey::new();
    let signature = key.sign(&archive, "easy-study_0.7.0_aarch64.app.tar.gz", "0.7.0");
    let body = archive.clone();
    let (origin, _) = serve(move |_, stream| respond(stream, "200 OK", &[], &body));
    let root = tempfile::tempdir().unwrap();
    let bundle = root.path().join("Applications/easy-study.app");
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::fs::write(bundle.join("Contents/MacOS/easy-study"), b"old binary").unwrap();
    let staging = root.path().join("staging");
    std::fs::create_dir(&staging).unwrap();

    let pubkey = key.pubkey();
    let verify = Verify { pubkey: &pubkey, file_suffix: "_aarch64.app.tar.gz" };
    let update = update(format!("{origin}/easy-study_0.7.0_aarch64.app.tar.gz"), signature);
    let downloaded = client().download(&update, &verify, &staging, |_, _| {}, &AtomicBool::new(false)).unwrap();
    es_update::install::install_app(&bundle, &downloaded, &staging).unwrap();
    downloaded.discard();
    assert_eq!(std::fs::read(bundle.join("Contents/MacOS/easy-study")).unwrap(), b"new binary");
    assert!(empty(&staging));
    let exe = bundle.join("Contents/MacOS/easy-study");
    assert_eq!(es_update::install::relaunch_path(&exe, None), exe);
}
