//! One running copy of the app per identifier (the Tauri app's single-instance plugin): the first launch listens on
//! 127.0.0.1 (a port the system picks) and writes the port with a random token to <config>/instance.json; a later
//! launch reads it, connects, sends the token and, answered "ok", exits — the first copy comes to the front instead.
//! The token keeps a stray connection (another program, an old file) from counting as a handover: anything else is
//! answered nothing and dropped. A file whose copy is gone fails to connect, and the new launch takes over. The
//! library lock still keeps two servers off one library.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const FILE: &str = "instance.json";
/// A handover that takes longer than this did not happen (the other copy hangs): this launch goes on.
const HANDOVER_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Serialize, Deserialize)]
struct Record {
    port: u16,
    token: String,
}

/// What this launch is.
pub enum Claim {
    /// The first copy: `listen` brings the others' handovers (None: no loopback port or no file — the app runs
    /// without the handover, as the Tauri app did without a D-Bus session).
    First(Option<Instance>),
    /// Another copy runs and came to the front: this one exits.
    HandedOver,
}

pub struct Instance {
    listener: TcpListener,
    token: String,
    file: PathBuf,
}

/// Set on the copy an update relaunches: the pid of the copy that installed it and is quitting. The new copy waits for
/// it to end before it claims (wait_for_previous), or it would hand over to the copy that is going away.
pub const RELAUNCH_ENV: &str = "EASY_STUDY_DESKTOP_RELAUNCHED_FROM";

/// A relaunched copy (RELAUNCH_ENV) waits up to `limit` for the previous one to end.
pub fn wait_for_previous(limit: Duration) {
    let Some(pid) = std::env::var(RELAUNCH_ENV).ok().and_then(|p| p.parse::<u32>().ok()) else { return };
    let start = std::time::Instant::now();
    while alive(pid) && start.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Windows relaunches through the installer, after the app has quit.
#[cfg(not(unix))]
fn alive(_pid: u32) -> bool {
    false
}

/// Hands over to a running copy, or becomes the one (`config_dir` is the app's settings folder).
pub fn claim(config_dir: &Path) -> Claim {
    let file = config_dir.join(FILE);
    if let Ok(bytes) = std::fs::read(&file)
        && let Ok(record) = serde_json::from_slice::<Record>(&bytes)
        && hand_over(&record)
    {
        return Claim::HandedOver;
    }
    Claim::First(bind(config_dir, &file))
}

fn hand_over(record: &Record) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], record.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, HANDOVER_TIMEOUT) else { return false };
    let _ = stream.set_read_timeout(Some(HANDOVER_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HANDOVER_TIMEOUT));
    if stream.write_all(format!("{}\n", record.token).as_bytes()).is_err() {
        return false;
    }
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).is_ok() && answer.trim() == "ok"
}

fn bind(config_dir: &Path, file: &Path) -> Option<Instance> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let token = token();
    std::fs::create_dir_all(config_dir).ok()?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(&Record { port, token: token.clone() }).ok()?).ok()?;
    std::fs::rename(&tmp, file).ok()?;
    Some(Instance { listener, token, file: file.to_path_buf() })
}

/// 128 bits that differ from launch to launch (std's per-process hash keys, the clock, the pid).
fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..2u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        h.write_u8(i);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

impl Instance {
    /// Calls `on_handover` (on a thread of its own) each time a later launch hands over.
    pub fn listen(self, on_handover: impl Fn() + Send + 'static) {
        std::thread::Builder::new()
            .name("instance".into())
            .spawn(move || {
                for stream in self.listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(HANDOVER_TIMEOUT));
                    let mut line = String::new();
                    if BufReader::new(&stream).take_line(&mut line) && line.trim() == self.token {
                        // Before the answer: the launch that handed over may exit (or look) as soon as it reads it.
                        on_handover();
                        let _ = stream.write_all(b"ok\n");
                    }
                }
            })
            .ok();
    }

    /// The file other launches read (tests).
    pub fn file(&self) -> &Path {
        &self.file
    }
}

trait TakeLine {
    fn take_line(self, line: &mut String) -> bool;
}

impl<R: BufRead> TakeLine for R {
    /// One line of at most 128 bytes.
    fn take_line(self, line: &mut String) -> bool {
        self.take(128).read_line(line).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_second_launch_hands_over_and_a_stale_file_does_not_count() {
        let dir = std::env::temp_dir().join(format!("es-instance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Claim::First(Some(first)) = claim(&dir) else { panic!("the first launch is the one") };
        let seen = Arc::new(AtomicUsize::new(0));
        let counted = seen.clone();
        let file = first.file().to_path_buf();
        first.listen(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        assert!(matches!(claim(&dir), Claim::HandedOver));
        assert_eq!(seen.load(Ordering::SeqCst), 1);

        // A wrong token is no handover: that launch becomes the first (and writes its own file).
        let record: Record = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        std::fs::write(&file, serde_json::to_vec(&Record { port: record.port, token: "nope".into() }).unwrap()).unwrap();
        assert!(matches!(claim(&dir), Claim::First(_)));
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
