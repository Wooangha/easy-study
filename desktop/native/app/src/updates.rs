//! In-app updates (DESIGN §24) with es-update, which does the checking, verifying and installing:
//! - Checks: 15 s after launch, then every 6 hours, unless turned off (desktop.json updateCheck); never in smoke runs,
//!   debug builds or trial builds (another identifier: the releases' files would replace the installed app), unless a
//!   build has an update endpoint of its own (an e2e build, build.rs). A manual check (설정 › 정보, the menu) runs at
//!   most every 30 s. Automatic failures stay silent (설정 shows the last one).
//! - An install never stops a recording (the audio would end there); it asks first when an answer or an upload would
//!   stop. Audio not sent yet is safe: the spool is on disk and the next launch sends it. The local server is stopped
//!   before the app's files are replaced, `updatedFrom` is written for the next launch, and the new copy is started
//!   (Windows: the installer restarts it).
//! - Every text is es-i18n's (Update); raw errors (paths, user names) only go to shell.log.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use es_shell::{Dirs, config};
use es_update::{AfterUpdate, Checked, Client, Downloaded, How, Install, Kind, Phase, Problem, Reason, Verify};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, WindowExt, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::app::EasyStudy;
use crate::{IDENTIFIER, VERSION};

const ENDPOINT: &str = env!("ES_UPDATER_ENDPOINT");
const PUBKEY: &str = env!("ES_UPDATER_PUBKEY");
const RELEASE_IDENTIFIER: &str = "dev.easystudy.desktop";
/// Whether this build checks at all (see the top).
const ENABLED: bool = str_eq(IDENTIFIER, RELEASE_IDENTIFIER) || option_env!("ES_UPDATER_CUSTOM").is_some();

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// What the window shows of an update outside 설정: a toast.
pub enum UpdatesEvent {
    Info(String),
    Error(String),
}

impl EventEmitter<UpdatesEvent> for Updates {}

pub struct Updates {
    dirs: Dirs,
    exe: PathBuf,
    /// $APPIMAGE: the file an AppImage update replaces.
    appimage: Option<PathBuf>,
    pub kind: Kind,
    pub install: Install,
    /// Why this copy does not install in the app (one of es-i18n's texts).
    pub reason: Option<&'static str>,
    keys: Vec<String>,
    suffix: Option<&'static str>,
    pub phase: Phase,
    pub found: Option<es_update::Update>,
    /// Bytes received and the size, while downloading.
    pub progress: (u64, Option<u64>),
    pub error: Option<String>,
    /// The notice of an update that did not take: it stays until a check finds something.
    stuck: Option<String>,
    /// The automatic checks are on.
    pub auto: bool,
    /// The banner was put away (나중에) for this version.
    pub dismissed: Option<String>,
    /// The toast of the first launch after an update (the window shows it once it is up).
    pub welcome: Option<String>,
    /// What this launch found of the last one's install (smoke.rs =update reports it).
    pub after: AfterUpdate,
    last_manual: Option<Instant>,
    downloaded: Option<Arc<Downloaded>>,
    cancel: Arc<AtomicBool>,
    schedule: Option<Task<()>>,
}

impl Updates {
    pub fn new(dirs: Dirs, cfg: &config::Config, smoke: bool, cx: &mut Context<Self>) -> Self {
        let os = std::env::consts::OS;
        let exe = std::env::current_exe().unwrap_or_default();
        let appimage = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()).map(PathBuf::from);
        let appdir = std::env::var_os("APPDIR").filter(|p| !p.is_empty()).map(PathBuf::from);
        let bundle = es_update::kind::detect_bundle(os, es_update::kind::bundle_type(), &exe, appimage.as_deref(), appdir.as_deref());
        let (kind, mut install, reason) = es_update::kind::install_kind(os, bundle, appimage.as_deref(), &exe, es_update::kind::arch_package());
        let m = &es_i18n::msg().update;
        let mut reason = reason.map(reason_text);
        if !ENABLED {
            (install, reason) = (Install::None, Some(m.reason_trial));
        } else if cfg!(debug_assertions) && install == Install::InApp {
            (install, reason) = (Install::Download, Some(m.reason_dev));
        }
        let keys = es_update::kind::platform_keys(os, std::env::consts::ARCH, bundle, install);
        let suffix = es_update::kind::expected_file_suffix(os, std::env::consts::ARCH, kind);
        config::log(&dirs, &format!("updates: {kind:?} install {install:?} ({})", exe.display()));
        let mut this = Updates {
            dirs,
            exe,
            appimage,
            kind,
            install,
            reason,
            keys,
            suffix,
            phase: Phase::Idle,
            found: None,
            progress: (0, None),
            error: None,
            stuck: None,
            auto: cfg.update_check != Some(false),
            dismissed: None,
            welcome: None,
            after: AfterUpdate::None,
            last_manual: None,
            downloaded: None,
            cancel: Arc::new(AtomicBool::new(false)),
            schedule: None,
        };
        this.after_update(cfg.updated_from.as_deref());
        // Not in smoke runs: an e2e build cleans nothing outside its own folders.
        if ENABLED && !smoke {
            let (target, current) = (this.target(), VERSION.to_string());
            let dirs = this.dirs.clone();
            std::thread::spawn(move || {
                for (path, result) in es_update::staging::clean_stale(&es_update::staging::cleanup_dirs(target.as_deref()), es_update::APP_NAME, &current) {
                    config::log(&dirs, &format!("updates: removed {} ({})", path.display(), result.err().map(|e| e.to_string()).unwrap_or_else(|| "ok".into())));
                }
            });
        }
        if !smoke && !cfg!(debug_assertions) {
            this.set_auto(this.auto, cx);
        }
        this
    }

    /// What the launch after an install says (updatedFrom, cleared here).
    fn after_update(&mut self, updated_from: Option<&str>) {
        let m = &es_i18n::msg().update;
        self.after = es_update::after_update(updated_from, VERSION);
        match self.after.clone() {
            AfterUpdate::None => return,
            AfterUpdate::Updated { from } => {
                config::log(&self.dirs, &format!("updates: updated from {from} to {VERSION}"));
                let mut text = (m.updated)(VERSION);
                if cfg!(target_os = "macos") {
                    text = format!("{text} {}", m.mac_mic_hint);
                }
                self.welcome = Some(text);
            }
            AfterUpdate::DidNotTake => {
                // Offering the same one-click install again would loop: the release page instead.
                config::log(&self.dirs, &format!("updates: the update did not take; this is still {VERSION}"));
                let text = (m.did_not_take)(VERSION);
                self.stuck = Some(text.clone());
                (self.phase, self.error) = (Phase::Error, Some(text));
                if self.install == Install::InApp {
                    (self.install, self.reason) = (Install::Download, None);
                }
            }
        }
        config::update(&self.dirs, |c| c.updated_from = None);
    }

    /// What an update replaces: the .app, the AppImage.
    fn target(&self) -> Option<PathBuf> {
        match self.kind {
            Kind::App => es_update::kind::bundle_path(&self.exe),
            Kind::Appimage => self.appimage.clone(),
            _ => None,
        }
    }

    pub fn enabled(&self) -> bool {
        ENABLED && self.install != Install::None
    }

    /// The automatic checks on or off (desktop.json updateCheck; None = on).
    pub fn set_auto(&mut self, on: bool, cx: &mut Context<Self>) {
        if on != self.auto {
            config::update(&self.dirs, |c| c.update_check = if on { None } else { Some(false) });
        }
        self.auto = on;
        self.schedule = None;
        if on && self.enabled() && !cfg!(debug_assertions) {
            self.schedule = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(es_update::FIRST_CHECK).await;
                loop {
                    if this.update(cx, |this, cx| this.check(How::Auto, cx)).is_err() {
                        return;
                    }
                    cx.background_executor().timer(es_update::CHECK_EVERY).await;
                }
            }));
        }
        cx.notify();
    }

    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading | Phase::Installing)
    }

    /// Looks for a new version. Manual checks tell what they found (a toast for "latest" and failures).
    pub fn check(&mut self, how: How, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().update;
        if !self.enabled() {
            if how == How::Manual
                && let Some(reason) = self.reason
            {
                cx.emit(UpdatesEvent::Info(reason.to_string()));
            }
            return;
        }
        if self.busy() {
            return;
        }
        if how == How::Manual {
            if self.last_manual.is_some_and(|t| t.elapsed() < es_update::MANUAL_EVERY) && self.phase != Phase::Error {
                // Asked again right away: what the last check found shows again.
                match self.found {
                    Some(_) => self.dismissed = None,
                    None if self.phase == Phase::Latest => cx.emit(UpdatesEvent::Info((m.latest)(VERSION))),
                    None => {}
                }
                cx.notify();
                return;
            }
            self.last_manual = Some(Instant::now());
        }
        let before = self.phase;
        self.phase = Phase::Checking;
        cx.notify();
        let keys = self.keys.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { Client::new(es_update::APP_NAME, VERSION).check(ENDPOINT, VERSION, &keys) }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Checked::Latest) => {
                        config::log(&this.dirs, "updates: up to date");
                        this.stuck = None;
                        (this.phase, this.error) = (Phase::Latest, None);
                        if how == How::Manual {
                            cx.emit(UpdatesEvent::Info((m.latest)(VERSION)));
                        }
                    }
                    Ok(Checked::Found(update)) => {
                        config::log(&this.dirs, &format!("updates: {} found ({})", update.version, update.key));
                        let same = this.found.as_ref().is_some_and(|f| f.version == update.version);
                        if !same {
                            this.downloaded = None;
                        }
                        if how == How::Manual {
                            this.dismissed = None;
                        }
                        this.stuck = None;
                        this.phase = if this.downloaded.is_some() { Phase::Downloaded } else { Phase::Available };
                        this.error = None;
                        this.found = Some(update);
                    }
                    Err(e) => {
                        config::log(&this.dirs, &format!("updates: the check failed: {e}"));
                        let text = (m.could_not_check)(problem_text(e.problem));
                        let held = this.found.as_ref().map(|_| this.downloaded.is_some());
                        let (phase, error) = es_update::after_failure(how, before, held, text.clone(), this.stuck.clone());
                        (this.phase, this.error) = (phase, error);
                        if how == How::Manual && held.is_none() {
                            cx.emit(UpdatesEvent::Error(text));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The status line of 설정 › 정보.
    pub fn status(&self) -> String {
        let m = &es_i18n::msg().update;
        let version = self.found.as_ref().map(|f| f.version.as_str()).unwrap_or("");
        match self.phase {
            Phase::Idle => m.not_checked.into(),
            Phase::Checking => m.checking.into(),
            Phase::Latest => (m.latest)(VERSION),
            Phase::Available => (m.available)(version, VERSION),
            Phase::Downloading => (m.downloading)(self.percent()),
            Phase::Downloaded => (m.downloaded)(version),
            Phase::Installing => (m.installing)(version),
            Phase::Error => self.error.clone().unwrap_or_else(|| m.other.into()),
        }
    }

    fn percent(&self) -> Option<u32> {
        let (got, total) = self.progress;
        total.filter(|t| *t > 0).map(|t| ((got.min(t) * 100) / t) as u32)
    }

    pub fn release_url(&self) -> String {
        es_update::release_url(self.found.as_ref().map(|f| f.version.as_str()))
    }

    pub fn notes(&self) -> Option<String> {
        self.found.as_ref().and_then(|f| f.notes.as_deref()).and_then(es_update::plain_notes)
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.dismissed = self.found.as_ref().map(|f| f.version.clone());
        cx.notify();
    }

    /// The banner's line and whether it offers the install (None: nothing to show).
    pub fn banner(&self) -> Option<(String, bool)> {
        let shown_version = self.found.as_ref().map(|f| f.version.clone());
        match self.phase {
            Phase::Available | Phase::Downloaded if self.dismissed.is_some() && self.dismissed == shown_version => None,
            Phase::Available | Phase::Downloaded => Some((self.status(), true)),
            Phase::Downloading | Phase::Installing => Some((self.status(), false)),
            Phase::Error if self.stuck.is_some() => Some((self.status(), false)),
            _ => None,
        }
    }
}

fn reason_text(reason: Reason) -> &'static str {
    let m = &es_i18n::msg().update;
    match reason {
        Reason::MoveApp => m.reason_move_app,
        Reason::Installer => m.reason_installer,
        Reason::Extracted => m.reason_extracted,
        Reason::Arch => m.reason_arch,
        Reason::Deb => m.reason_deb,
        Reason::Rpm => m.reason_rpm,
        Reason::Dev => m.reason_dev,
    }
}

fn problem_text(problem: Problem) -> &'static str {
    let m = &es_i18n::msg().update;
    match problem {
        Problem::Network => m.network,
        Problem::NoFile => m.no_file,
        Problem::Signature => m.signature,
        Problem::WrongFile => m.wrong_file,
        Problem::Permission if cfg!(target_os = "macos") => m.mac_permission,
        Problem::Permission if cfg!(windows) => m.installer,
        Problem::Permission => m.appimage_permission,
        Problem::Installer => m.installer,
        Problem::Cancelled | Problem::Other => m.other,
    }
}

// ---------------------------------------------------------------------------------------------------------
// The install, which needs the window's root: the recorder and uploads of the workspace, the local server
// ---------------------------------------------------------------------------------------------------------

/// What would stop if the app restarted now.
enum Busy {
    /// A recording: never (its audio would end there).
    Recording,
    /// An answer or an upload: after a question.
    Work,
    Nothing,
}

impl EasyStudy {
    fn update_busy(&self, cx: &App) -> Busy {
        let Some(ws) = &self.connection else { return Busy::Nothing };
        let w = ws.read(cx);
        if w.recorder.read(cx).snapshot.phase != es_core::recording::recorder::RecorderPhase::Idle {
            return Busy::Recording;
        }
        let uploading = !w.uploads.read(cx).list.uploads().is_empty();
        let answering = w.chat.as_ref().is_some_and(|c| c.read(cx).chat.read(cx).any_running());
        if uploading || answering { Busy::Work } else { Busy::Nothing }
    }

    /// "업데이트하고 다시 시작" (the banner, 설정): the install when this copy installs in the app, else the release
    /// page.
    pub fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().update;
        let (install, found, busy_phase, url) = {
            let u = self.updates.read(cx);
            (u.install, u.found.is_some(), u.busy(), u.release_url())
        };
        if install != Install::InApp {
            cx.open_url(&url);
            return;
        }
        if !found || busy_phase {
            return;
        }
        match self.update_busy(cx) {
            Busy::Recording => crate::toast::info(m.blocked_recording, cx),
            Busy::Work => {
                let app = cx.entity().downgrade();
                window.open_alert_dialog(cx, move |alert, _, _| {
                    let app = app.clone();
                    alert
                        .title(m.confirm_title)
                        .description(m.busy_warning)
                        .show_cancel(true)
                        .cancel_text(es_i18n::msg().common.cancel)
                        .ok_text(m.install_restart)
                        .on_ok(move |_, window, cx| {
                            let _ = app.update(cx, |a, cx| a.download_update(window, cx));
                            true
                        })
                });
            }
            Busy::Nothing => self.download_update(window, cx),
        }
    }

    /// The download (unless it is there already), then the install.
    fn download_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let updates = self.updates.clone();
        let (found, have, cancel, target, suffix) = {
            let u = updates.read(cx);
            (u.found.clone(), u.downloaded.clone(), u.cancel.clone(), u.target(), u.suffix)
        };
        let Some(update) = found else { return };
        if let Some(downloaded) = have.filter(|d| d.version() == update.version) {
            self.install_downloaded(downloaded, window, cx);
            return;
        }
        let Some(suffix) = suffix else { return };
        cancel.store(false, SeqCst);
        updates.update(cx, |u, cx| {
            (u.phase, u.progress, u.error) = (Phase::Downloading, (0, None), None);
            cx.notify();
        });
        let progress = Arc::new(Mutex::new((0u64, None::<u64>)));
        let done = Arc::new(AtomicBool::new(false));
        let root = target.as_deref().map(es_update::staging::staging_root).unwrap_or_else(std::env::temp_dir);
        let work = {
            let (progress, done) = (progress.clone(), done.clone());
            cx.background_executor().spawn(async move {
                let result = Client::new(es_update::APP_NAME, VERSION).download(
                    &update,
                    &Verify { pubkey: PUBKEY, file_suffix: suffix },
                    &root,
                    |got, total| *progress.lock().unwrap() = (got, total),
                    &cancel,
                );
                done.store(true, SeqCst);
                result
            })
        };
        // The progress, read a few times a second while the download runs.
        let watch = updates.downgrade();
        cx.spawn(async move |_, cx| {
            while !done.load(SeqCst) {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let now = *progress.lock().unwrap();
                let alive = watch.update(cx, |u, cx| {
                    if u.progress != now {
                        u.progress = now;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
        let dirs = self.dirs.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(downloaded) => {
                    config::log(&dirs, &format!("updates: {} downloaded and verified", downloaded.version()));
                    let downloaded = Arc::new(downloaded);
                    updates.update(cx, |u, cx| {
                        (u.phase, u.downloaded) = (Phase::Downloaded, Some(downloaded.clone()));
                        cx.notify();
                    });
                    this.install_downloaded(downloaded, window, cx);
                }
                Err(e) => {
                    config::log(&dirs, &format!("updates: the download failed: {e}"));
                    let cancelled = e.problem == Problem::Cancelled;
                    let text = (es_i18n::msg().update.failed)(problem_text(e.problem));
                    updates.update(cx, |u, cx| {
                        (u.phase, u.error) = if cancelled { (Phase::Available, None) } else { (Phase::Error, Some(text.clone())) };
                        cx.notify();
                    });
                    if !cancelled {
                        crate::toast::error(text, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The download is verified: the local server stops, the files are replaced and the new copy starts. A recording
    /// that started during the download keeps the download for later.
    fn install_downloaded(&mut self, downloaded: Arc<Downloaded>, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().update;
        if let Busy::Recording = self.update_busy(cx) {
            crate::toast::info((m.kept_download)(m.blocked_recording), cx);
            return;
        }
        let updates = self.updates.clone();
        let (kind, exe, appimage, target) = {
            let u = updates.read(cx);
            (u.kind, u.exe.clone(), u.appimage.clone(), u.target())
        };
        updates.update(cx, |u, cx| {
            u.phase = Phase::Installing;
            cx.notify();
        });
        self.config = config::update(&self.dirs, |c| c.updated_from = Some(VERSION.to_string()));
        let was_local = self.local.is_some();
        let remember = self.config.mode == "local";
        let server = self.local.take();
        self.local_url = None;
        let dirs = self.dirs.clone();
        config::log(&dirs, &format!("updates: installing {}", downloaded.version()));
        let work = cx.background_executor().spawn({
            let dirs = dirs.clone();
            async move {
                if let Some(server) = server {
                    let how = server.stop();
                    config::log(&dirs, &format!("server pid {} stopped for the update ({})", server.pid, how.unwrap_or_default()));
                }
                install(kind, target.as_deref(), &downloaded)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    config::log(&dirs, "updates: installed; restarting");
                    if kind != Kind::Nsis
                        && let Err(e) = relaunch(&exe, appimage.as_deref())
                    {
                        // The new version is in place: it starts at the next launch.
                        config::log(&dirs, &format!("updates: could not start the new copy: {e}"));
                    }
                    cx.quit();
                }
                Err(e) => {
                    config::log(&dirs, &format!("updates: the install failed: {e}"));
                    this.config = config::update(&this.dirs, |c| c.updated_from = None);
                    let text = (es_i18n::msg().update.failed)(problem_text(e.problem));
                    updates.update(cx, |u, cx| {
                        (u.phase, u.error) = (Phase::Error, Some(text.clone()));
                        cx.notify();
                    });
                    crate::toast::error(text, cx);
                    if was_local {
                        this.reconnect_local(remember, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// The update banner over both screens (None: nothing to show).
    pub fn render_update_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &es_i18n::msg().update;
        let u = self.updates.read(cx);
        let (text, offers) = u.banner()?;
        let in_app = u.install == Install::InApp;
        let t = crate::palette::tokens(cx);
        let error = u.phase == Phase::Error;
        // The web's .ghost-btn.small and .primary-btn.small.
        let ghost = move |id: &'static str, label: &'static str| {
            h_flex()
                .id(id)
                .flex_none()
                .gap(px(4.))
                .px(px(8.))
                .py(px(3.))
                .rounded(px(8.))
                .border_1()
                .border_color(t.border)
                .bg(t.surface)
                .text_color(t.text)
                .text_size(px(12.))
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_2).border_color(t.border_strong))
                .child(label)
        };
        let primary = move |id: &'static str, label: &'static str| {
            h_flex()
                .id(id)
                .flex_none()
                .px(px(12.))
                .py(px(5.))
                .rounded(px(8.))
                .bg(t.accent)
                .text_color(t.accent_contrast)
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(move |s| s.bg(t.accent_strong))
                .child(label)
        };
        let url = u.release_url();
        let release_link = move |label: &'static str| {
            let url = url.clone();
            ghost("update-release", label).child(Icon::new(IconName::ExternalLink).size(px(12.))).on_click(move |_, _, cx| cx.open_url(&url))
        };
        // The web's .banner.banner-info (.banner-error when it failed): a full-width line under the top bar.
        let mut row = h_flex()
            .id("update-banner")
            .w_full()
            .flex_wrap()
            .gap(px(10.))
            .px(px(14.))
            .py(px(7.))
            .border_b_1()
            .border_color(t.border)
            .bg(if error { t.danger_soft } else { t.accent_soft })
            .text_color(if error { t.danger } else { t.text })
            .text_size(px(13.))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .when(u.phase == Phase::Available, |r| r.child(Icon::new(IconName::PartyPopper).size(px(14.))))
                    .when(error, |r| r.child(Icon::new(IconName::TriangleAlert).size(px(14.))))
                    .child(text),
            );
        if offers {
            if in_app {
                row = row.child(primary("update-install", m.install_restart).on_click(cx.listener(|this, _, window, cx| this.install_update(window, cx))));
                row = row.child(release_link(m.release_notes));
            } else {
                row = row.child(release_link(m.open_download));
            }
            row = row.child(ghost("update-later", m.later).on_click(cx.listener(|this, _, _, cx| {
                this.updates.update(cx, |u, cx| u.dismiss(cx));
            })));
        } else if error {
            row = row.child(release_link(m.open_download));
        }
        Some(row.into_any_element())
    }
}

/// Replaces the app's files with the download (Windows: starts the installer, which replaces them after the app quit).
fn install(kind: Kind, target: Option<&std::path::Path>, downloaded: &Downloaded) -> Result<(), es_update::Error> {
    let missing = || es_update::Error::new(Problem::Other, "nothing to replace");
    match kind {
        #[cfg(unix)]
        Kind::App => {
            let bundle = target.ok_or_else(missing)?;
            es_update::install::install_app(bundle, downloaded, &es_update::staging::staging_root(bundle))
        }
        #[cfg(unix)]
        Kind::Appimage => {
            let file = target.ok_or_else(missing)?;
            es_update::install::install_appimage(file, downloaded, &es_update::staging::staging_root(file))
        }
        #[cfg(windows)]
        Kind::Nsis => {
            let _ = target;
            let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
            es_update::install::run_installer(downloaded, es_update::install::InstallMode::Passive, &args)
        }
        _ => {
            let _ = (target, downloaded);
            Err(missing())
        }
    }
}

/// Starts the new copy, which waits for this one to end (es_shell::instance::wait_for_previous).
fn relaunch(exe: &std::path::Path, appimage: Option<&std::path::Path>) -> std::io::Result<()> {
    let path = es_update::install::relaunch_path(exe, appimage);
    std::process::Command::new(path).env(es_shell::instance::RELAUNCH_ENV, std::process::id().to_string()).spawn().map(|_| ())
}
