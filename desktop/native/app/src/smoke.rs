//! Smoke tests (EASY_STUDY_DESKTOP_SMOKE, for CI and local checks; the Tauri app's, src-tauri/src/main.rs). Every line
//! of the result starts with "EASY_STUDY_DESKTOP_SMOKE"; exit 0 = fine, 2 the server or the connection failed, 3
//! timeout (EASY_STUDY_DESKTOP_SMOKE_TIMEOUT, default 120 s), 4 the checks failed, 5 the chooser stayed busy after a
//! failure.
//!   =1               start this computer's server directly (as a remembered "이 컴퓨터에서 실행" does) or, with
//!                    EASY_STUDY_DESKTOP_SMOKE_URL (+ _CODE), connect to that server (as the chooser);
//!   =chooser         only check that the chooser shows (a frame drawn, nothing busy);
//!   =chooser-local   the chooser's "연결" for "이 컴퓨터에서 실행";
//!   =chooser-remote  EASY_STUDY_DESKTOP_SMOKE_URL / _CODE filled in, then the chooser's "연결" for "다른 컴퓨터".
//!   =update          (an e2e build with an update endpoint of its own, desktop/scripts/native-update-e2e.mjs) the
//!                    check, the download and the install as "업데이트하고 다시 시작" runs them; the copy it starts
//!                    (with the same environment) reports "ok: updated from <old> to <new>" in shell.log and exits.
//! Once connected: /api/health and /api/auth/status answer and the library shows. This computer's server only (or
//! any with EASY_STUDY_DESKTOP_SMOKE_WRITE=1, a test server): a one-page PDF uploads and converts, its slide images
//! load (PNG/WebP), the library lists it, the lecture opens and the window loads its images through the app's image
//! client (the document is deleted again); GET /api/asr finds the speech recognition engine and ffmpeg (skipped with
//! EASY_STUDY_DESKTOP_SMOKE_ASR=0). EASY_STUDY_DESKTOP_SMOKE_WRITE=1 also streams a chat turn (the test server's fake
//! CLIs answer: events arrive, the stream ends in 60 s). A smoke run neither hands over to another running copy (it
//! would exit 0 without testing anything) nor changes what opens at launch.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use es_api::{Client, Method};
use es_shell::Dirs;
use es_shell::config;
use gpui_kit::*;

use crate::app::{EasyStudy, Mode};
use crate::images::ServerImages;
use crate::workspace::{Screen, Workspace};

pub const ENV: &str = "EASY_STUDY_DESKTOP_SMOKE";
const PDF: &[u8] = include_bytes!("smoke.pdf");
const POLL: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Smoke {
    Off,
    Direct,
    Chooser,
    ChooserLocal,
    ChooserRemote,
    Update,
}

impl Smoke {
    pub fn from_env() -> Smoke {
        Smoke::parse(&std::env::var(ENV).unwrap_or_default())
    }

    pub fn parse(value: &str) -> Smoke {
        match value.trim() {
            "" | "0" => Smoke::Off,
            "chooser" => Smoke::Chooser,
            "chooser-local" => Smoke::ChooserLocal,
            "chooser-remote" => Smoke::ChooserRemote,
            "update" => Smoke::Update,
            _ => Smoke::Direct,
        }
    }

    pub fn on(self) -> bool {
        self != Smoke::Off
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// EASY_STUDY_DESKTOP_SMOKE_URL / _CODE (=1 connects there instead of starting this computer's server).
pub fn remote_target() -> Option<(String, Option<String>)> {
    Some((env("EASY_STUDY_DESKTOP_SMOKE_URL")?, env("EASY_STUDY_DESKTOP_SMOKE_CODE")))
}

fn say(dirs: &Dirs, msg: &str) {
    println!("{ENV} {msg}");
    config::log(dirs, &format!("smoke: {msg}"));
}

/// The run: one verdict, then the app exits with its code.
struct Run {
    app: WeakEntity<EasyStudy>,
    dirs: Dirs,
    images: Arc<ServerImages>,
    done: Cell<bool>,
    checking: Cell<bool>,
}

impl Run {
    /// Says `msg`, stops this computer's server (waiting for it: the process exits right after) and exits.
    fn verdict(&self, code: i32, msg: &str, cx: &mut App) {
        if self.done.replace(true) {
            return;
        }
        say(&self.dirs, msg);
        let server = self.app.upgrade().and_then(|app| app.update(cx, |a, _| a.local.take()));
        if let Some(server) = server {
            let how = server.stop();
            config::log(&self.dirs, &format!("server pid {} stopped ({})", server.pid, how.unwrap_or_default()));
        }
        std::process::exit(code);
    }
}

/// Drives the app in `window` for `smoke` (=1 is started by EasyStudy::launch itself).
pub fn start(app: Entity<EasyStudy>, smoke: Smoke, images: Arc<ServerImages>, window: &mut Window, cx: &mut App) {
    let dirs = app.read(cx).dirs.clone();
    let run = Rc::new(Run { app: app.downgrade(), dirs, images, done: Cell::new(false), checking: Cell::new(false) });
    say(&run.dirs, &format!("mode {smoke:?}"));

    let secs = env("EASY_STUDY_DESKTOP_SMOKE_TIMEOUT").and_then(|s| s.parse().ok()).unwrap_or(120u64);
    let timeout = run.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(secs)).await;
        cx.update(|cx| timeout.verdict(3, &format!("FAIL timed out after {secs} s"), cx));
    })
    .detach();

    let watched = run.clone();
    cx.observe(&app, move |app, cx| watch(&watched, &app, cx)).detach();

    let driver = run.clone();
    window.on_next_frame(move |window, cx| {
        let Some(app) = driver.app.upgrade() else { return };
        match smoke {
            Smoke::Chooser => {
                let a = app.read(cx);
                if a.busy.is_none() && a.connection.is_none() {
                    driver.verdict(0, "ok: the chooser shows", cx);
                } else {
                    driver.verdict(4, &format!("FAIL the chooser is not idle (busy {:?}, error {:?})", a.busy, a.error), cx);
                }
            }
            Smoke::ChooserLocal => app.update(cx, |a, cx| {
                a.mode = Mode::Local;
                a.connect(window, cx);
            }),
            Smoke::ChooserRemote => {
                let Some((url, code)) = remote_target() else {
                    return driver.verdict(4, "FAIL =chooser-remote needs EASY_STUDY_DESKTOP_SMOKE_URL", cx);
                };
                app.update(cx, |a, cx| {
                    a.mode = Mode::Remote;
                    a.url.update(cx, |s, cx| s.set_value(url, window, cx));
                    a.code.update(cx, |s, cx| s.set_value(code.unwrap_or_default(), window, cx));
                    a.connect(window, cx);
                });
            }
            Smoke::Update => update(&driver, &app, window, cx),
            Smoke::Direct | Smoke::Off => {}
        }
    });
}

/// =update: the first copy installs what its endpoint offers and quits (the app starts the new copy, which reports).
fn update(run: &Rc<Run>, app: &Entity<EasyStudy>, window: &mut Window, cx: &mut App) {
    use es_update::{AfterUpdate, How, Install, Phase};
    let updates = app.read(cx).updates.clone();
    let (after, enabled, install, reason) = {
        let u = updates.read(cx);
        (u.after.clone(), u.enabled(), u.install, u.reason)
    };
    match after {
        AfterUpdate::Updated { from } => return run.verdict(0, &format!("ok: updated from {from} to {}", crate::VERSION), cx),
        AfterUpdate::DidNotTake => return run.verdict(4, &format!("FAIL the update did not take: this is still {}", crate::VERSION), cx),
        AfterUpdate::None => {}
    }
    if !enabled || install != Install::InApp {
        return run.verdict(4, &format!("FAIL this build does not install updates itself ({install:?}: {})", reason.unwrap_or("")), cx);
    }
    say(&run.dirs, &format!("{}: checking", crate::VERSION));
    let (watched, app) = (run.clone(), app.downgrade());
    let seen = Cell::new(None::<Phase>);
    window
        .observe(&updates, cx, move |updates, window, cx| {
            let (phase, status, found) = {
                let u = updates.read(cx);
                (u.phase, u.status(), u.found.as_ref().map(|f| f.version.clone()))
            };
            if seen.replace(Some(phase)) == Some(phase) {
                return;
            }
            match phase {
                Phase::Available => {
                    say(&watched.dirs, &format!("found {}", found.unwrap_or_default()));
                    let _ = app.update(cx, |a, cx| a.install_update(window, cx));
                }
                Phase::Downloading | Phase::Downloaded | Phase::Installing => say(&watched.dirs, &format!("{phase:?}")),
                Phase::Latest => watched.verdict(4, "FAIL no newer version found", cx),
                Phase::Error => watched.verdict(4, &format!("FAIL {status}"), cx),
                Phase::Idle | Phase::Checking => {}
            }
        })
        .detach();
    updates.update(cx, |u, cx| u.check(How::ForInstall, cx));
}

/// Every change of the app: a failure ends the run, a connection starts the checks.
fn watch(run: &Rc<Run>, app: &Entity<EasyStudy>, cx: &mut App) {
    if run.done.get() {
        return;
    }
    let a = app.read(cx);
    if let Some(error) = a.error.clone() {
        let code = if a.busy.is_some() { 5 } else { 2 };
        return run.verdict(code, &format!("FAIL the connection failed: {error}"), cx);
    }
    let Some(ws) = a.connection.clone() else { return };
    if run.checking.replace(true) {
        return;
    }
    let local = ws.read(cx).remote.is_none();
    let run = run.clone();
    cx.spawn(async move |cx| {
        let report = check(&run, &ws, local, cx).await;
        cx.update(|cx| {
            let failed: Vec<&String> = report.iter().filter(|l| l.starts_with("FAIL")).collect();
            if failed.is_empty() {
                run.verdict(0, &format!("ok: {}", report.join("; ")), cx);
            } else {
                run.verdict(4, &format!("FAIL {} check(s): {}", failed.len(), report.join("; ")), cx);
            }
        });
    })
    .detach();
}

/// The checks once connected: each line is "ok …", "FAIL …" or a note.
async fn check(run: &Rc<Run>, ws: &Entity<Workspace>, local: bool, cx: &mut AsyncApp) -> Vec<String> {
    let flag = |name: &str| env(name).map(|v| v == "1");
    let write = flag("EASY_STUDY_DESKTOP_SMOKE_WRITE").unwrap_or(false);
    let asr = local && env("EASY_STUDY_DESKTOP_SMOKE_ASR").is_none_or(|v| v != "0");
    let client = cx.update(|cx| ws.read(cx).client.clone());

    let api = client.clone();
    let mut report = cx.background_executor().spawn(async move { api_checks(&api, asr) }).await;

    // The library shows (its first load ended).
    let shown = wait(cx, Duration::from_secs(30), |cx| {
        let lib = &ws.read(cx).lib;
        !matches!(lib.docs, crate::workspace::Load::Loading) && !matches!(lib.courses, crate::workspace::Load::Loading)
    })
    .await;
    let failed_load = cx.update(|cx| {
        let lib = &ws.read(cx).lib;
        [lib.docs.failed(), lib.courses.failed()].into_iter().flatten().next().map(|e| e.to_string())
    });
    report.push(match (shown, failed_load) {
        (true, None) => "ok library shown".into(),
        (_, Some(e)) => format!("FAIL library: {e}"),
        (false, None) => "FAIL library: still loading".into(),
    });

    if local || write {
        let api = client.clone();
        let ingested = cx.background_executor().spawn(async move { ingest(&api) }).await;
        match ingested {
            Ok((doc_id, lines)) => {
                report.extend(lines);
                report.extend(open_lecture(run, ws, &doc_id, cx).await);
                if write {
                    let api = client.clone();
                    let id = doc_id.clone();
                    report.push(cx.background_executor().spawn(async move { chat_turn(&api, &id) }).await);
                }
                let api = client.clone();
                let deleted = cx.background_executor().spawn(async move { api.delete_doc(&doc_id) }).await;
                report.push(match deleted {
                    Ok(()) => "ok deleted".into(),
                    Err(e) => format!("FAIL delete: {e}"),
                });
            }
            Err(e) => report.push(format!("FAIL ingest: {e}")),
        }
    }
    report
}

/// Polls `done` (on the main thread) until it holds or `limit` passes.
async fn wait(cx: &mut AsyncApp, limit: Duration, mut done: impl FnMut(&mut App) -> bool) -> bool {
    let mut waited = Duration::ZERO;
    loop {
        if cx.update(&mut done) {
            return true;
        }
        if waited >= limit {
            return false;
        }
        cx.background_executor().timer(POLL).await;
        waited += POLL;
    }
}

/// The library lists the new lecture, it opens, and the window loads its images through the app (ServerImages).
async fn open_lecture(run: &Rc<Run>, ws: &Entity<Workspace>, doc_id: &str, cx: &mut AsyncApp) -> Vec<String> {
    let mut lines = Vec::new();
    let Some(window) = cx.update(|cx| cx.active_window().or_else(|| cx.windows().into_iter().next())) else {
        return vec!["FAIL no window".into()];
    };
    let _ = window.update(cx, |_, window, cx| ws.update(cx, |w, cx| w.reload(false, window, cx)));
    let listed = wait(cx, Duration::from_secs(20), |cx| ws.read(cx).lib.docs.ready().is_some_and(|docs| docs.iter().any(|d| d.id == doc_id))).await;
    lines.push(if listed { "ok listed".into() } else { "FAIL the library does not list the new lecture".into() });
    let before = run.images.served();
    let _ = window.update(cx, |_, window, cx| ws.update(cx, |w, cx| w.open_lecture_at(doc_id, None, window, cx)));
    let opened = wait(cx, Duration::from_secs(20), |cx| matches!(ws.read(cx).screen, Screen::Lecture(_))).await;
    // Drawn here too: a window behind another app's gets no frames from the system (a local run), and the check is
    // that the lecture asks the app's image client for its slides.
    let drawn = opened
        && wait(cx, Duration::from_secs(30), |cx| {
            let _ = window.update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            run.images.served() > before
        })
        .await;
    lines.push(match (opened, drawn) {
        (true, true) => format!("ok lecture open, {} image(s) loaded", run.images.served() - before),
        (true, false) => "FAIL the lecture's images did not load in the window".into(),
        (false, _) => "FAIL the lecture did not open".into(),
    });
    let _ = window.update(cx, |_, window, cx| ws.update(cx, |w, cx| w.back_to_library(window, cx)));
    lines
}

fn api_checks(client: &Client, asr: bool) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(match client.health() {
        Ok(h) => {
            let providers: Vec<String> = h
                .providers
                .iter()
                .map(|p| format!("{}:{}", p.id, if p.available { p.version.clone().unwrap_or_else(|| "yes".into()) } else { "no".into() }))
                .collect();
            format!("ok health {} [{}]", h.version.unwrap_or_default(), providers.join(", "))
        }
        Err(e) => format!("FAIL health: {e}"),
    });
    lines.push(match client.auth_status() {
        Ok(a) => format!("ok auth required {}, signed in {}", a.auth_required, a.authenticated),
        Err(e) => format!("FAIL auth status: {e}"),
    });
    if asr {
        lines.push(match client.get_json::<serde_json::Value>("/api/asr") {
            Ok(a) => {
                let yes = |k: &str| a.get(k).and_then(|v| v.as_bool()) == Some(true);
                let what = format!(
                    "engine {} {}, ffmpeg {}, acceleration {}",
                    yes("engineAvailable"),
                    a.get("engineVersion").and_then(|v| v.as_str()).unwrap_or("-"),
                    yes("ffmpegAvailable"),
                    a.get("acceleration").map(|v| v.to_string()).unwrap_or_default()
                );
                if yes("engineAvailable") && yes("ffmpegAvailable") { format!("ok asr {what}") } else { format!("FAIL asr {what}") }
            }
            Err(e) => format!("FAIL asr: {e}"),
        });
    }
    lines
}

/// Uploads the PDF, waits for its conversion, loads its images: the new document's id and the lines.
fn ingest(client: &Client) -> Result<(String, Vec<String>), String> {
    let doc = client.upload_doc(PDF.to_vec(), "easy-study smoke test.pdf", None).map_err(|e| format!("upload: {e}"))?;
    let mut lines = Vec::new();
    let mut status = doc.status.clone();
    let mut error = None;
    for _ in 0..300 {
        if status != "processing" {
            break;
        }
        std::thread::sleep(POLL);
        let now = client.doc(&doc.id).map_err(|e| format!("conversion: {e}"))?;
        status = now.status;
        error = now.error;
    }
    if status != "ready" {
        let _ = client.delete_doc(&doc.id);
        return Err(format!("conversion: {status}{}", error.map(|e| format!(" ({e})")).unwrap_or_default()));
    }
    lines.push("ok converted".into());
    for path in ["slides/1.png", "view/1.webp", "thumbs/1.webp"] {
        lines.push(match client.get_bytes(&format!("/api/docs/{}/{path}", doc.id)) {
            Ok(bytes) if image_kind(&bytes).is_some() => format!("ok {path} {} {} B", image_kind(&bytes).unwrap_or_default(), bytes.len()),
            Ok(bytes) => format!("FAIL {path}: not an image ({} B)", bytes.len()),
            Err(e) => format!("FAIL {path}: {e}"),
        });
    }
    Ok((doc.id, lines))
}

fn image_kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// A chat turn streamed as SSE on a test server (its fake CLIs answer): events arrive and the stream ends in 60 s.
fn chat_turn(client: &Client, doc_id: &str) -> String {
    let session: serde_json::Value = match client.send_json(Method::POST, &format!("/api/docs/{doc_id}/sessions"), &serde_json::json!({ "provider": "claude-code" })) {
        Ok(s) => s,
        Err(e) => return format!("FAIL session: {e}"),
    };
    let Some(sid) = session.get("id").and_then(|v| v.as_str()) else { return "FAIL session: no id".into() };
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut events = 0;
    let mut late = false;
    let body = serde_json::json!({ "text": "smoke", "slide": 1 });
    let streamed = client.stream(Method::POST, &format!("/api/docs/{doc_id}/sessions/{sid}/messages"), Some(&body), |_| {
        events += 1;
        late = std::time::Instant::now() > deadline;
        !late
    });
    match streamed {
        Ok(()) if !late && events > 0 => format!("ok chat stream, {events} event(s)"),
        Ok(()) => format!("FAIL chat stream: {events} event(s){}", if late { ", not ended in 60 s" } else { "" }),
        Err(e) => format!("FAIL chat stream: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{PDF, Smoke, image_kind};

    #[test]
    fn modes_and_the_pdf() {
        assert_eq!(Smoke::parse(""), Smoke::Off);
        assert_eq!(Smoke::parse("0"), Smoke::Off);
        assert_eq!(Smoke::parse("1"), Smoke::Direct);
        assert_eq!(Smoke::parse(" chooser-remote "), Smoke::ChooserRemote);
        assert!(PDF.starts_with(b"%PDF-"));
        assert_eq!(image_kind(b"\x89PNG\r\n\x1a\nrest"), Some("png"));
        assert_eq!(image_kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(image_kind(b"<html>"), None);
    }
}
