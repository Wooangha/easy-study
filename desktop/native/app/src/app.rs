//! The window's root: where the app is connected, and the two screens (the chooser, chooser.rs; the app on a server,
//! workspace.rs). Work that blocks (the server's start, the network) runs on the background executor; its results come
//! back to this entity, tagged with the attempt they belong to (`attempt`), so a late answer of an abandoned attempt
//! changes nothing.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use es_api::remote;
use es_api::{Auth, Client, HealthResponse};
use es_shell::config::{self, Config, Theme};
use es_shell::server::{self, Event, LocalServer, StartOptions};
use es_shell::{Dirs, sessions};
use futures::StreamExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Theme as KitTheme, ThemeMode};
use gpui_kit::*;

use crate::images::ServerImages;
use crate::workspace::Workspace;
use crate::{ChangeConnection, VERSION};

/// A remembered connection that stayed up this long was not what brought the app down.
const AUTO_CONNECT_SETTLED: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Local,
    Remote,
}

/// A library folder the user picked that does not look like a library: used only after "이 폴더 쓰기".
pub struct PendingLibrary {
    pub path: PathBuf,
    pub warning: String,
}

pub struct EasyStudy {
    pub dirs: Dirs,
    pub config: Config,
    pub mode: Mode,
    pub url: Entity<InputState>,
    pub code: Entity<InputState>,
    pub remember: bool,
    /// What the app is doing (the chooser's status line, the buttons off).
    pub busy: Option<String>,
    pub error: Option<String>,
    /// A message that is not an error (the library changed, the last launch crashed).
    pub notice: Option<String>,
    pub show_log: bool,
    /// The chooser's 앱 설정 unfolded (the Tauri chooser's <details>, folded at first).
    pub settings_open: bool,
    pub pending_library: Option<PendingLibrary>,
    /// This computer's server, while it runs (also behind the chooser).
    pub local: Option<LocalServer>,
    /// Its URL once ready, and whether it is shared (the login is on: the app sends the access code).
    pub local_url: Option<(String, bool)>,
    /// The addresses other devices can use while it runs shared (its ready line's `share.urls`).
    pub share_urls: Vec<String>,
    /// The next start of this computer's server makes a new access code (접속 코드 새로 만들기).
    reset_code: bool,
    /// A port the server could not bind this launch.
    avoid_port: Option<u16>,
    /// The app on the server it is connected to.
    pub connection: Option<Entity<Workspace>>,
    /// Slide images come through it (GPUI's HTTP client), from the connected server only.
    images: Arc<ServerImages>,
    /// The connection attempt the background work belongs to.
    attempt: u64,
    /// This connection was opened at launch from the saved choice.
    auto_connect: bool,
    /// A smoke run (smoke.rs): it connects by itself or through the chooser, never from the saved choice.
    pub smoke: crate::smoke::Smoke,
    /// In-app updates (updates.rs).
    pub updates: Entity<crate::updates::Updates>,
    _subs: Vec<Subscription>,
}

impl EasyStudy {
    pub fn new(dirs: Dirs, images: Arc<ServerImages>, smoke: crate::smoke::Smoke, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let m = es_i18n::msg();
        let config = config::load(&dirs);
        let url = cx.new(|cx| InputState::new(window, cx).placeholder(remote::URL_EXAMPLE));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder(m.chooser.code_placeholder).masked(true));
        if let Some(saved) = &config.remote_url {
            let shown = saved.trim_end_matches('/').to_string();
            url.update(cx, |s, cx| s.set_value(shown, window, cx));
        }
        let mut subs = Vec::new();
        for input in [&url, &code] {
            subs.push(cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.connect(window, cx);
                }
            }));
        }
        subs.push(cx.observe_window_appearance(window, |this, window, cx| this.apply_theme(window, cx)));
        let updates = cx.new(|cx| crate::updates::Updates::new(dirs.clone(), &config, smoke.on(), cx));
        subs.push(cx.observe(&updates, |_, _, cx| cx.notify()));
        subs.push(cx.subscribe_in(&updates, window, |_, _, event: &crate::updates::UpdatesEvent, _, cx| {
            match event {
                crate::updates::UpdatesEvent::Info(text) => crate::toast::info(text.clone(), cx),
                crate::updates::UpdatesEvent::Error(text) => crate::toast::error(text.clone(), cx),
            }
        }));
        if let Some(text) = updates.update(cx, |u, _| u.welcome.take()) {
            cx.spawn_in(window, async move |_, cx| {
                let _ = cx.update(|_, cx| crate::toast::info(text, cx));
            })
            .detach();
        }
        let config = config::load(&dirs);
        let mode = if config.mode == "remote" { Mode::Remote } else { Mode::Local };
        let mut this = EasyStudy {
            dirs,
            config,
            mode,
            url,
            code,
            remember: true,
            busy: None,
            error: None,
            notice: None,
            show_log: false,
            settings_open: false,
            pending_library: None,
            local: None,
            local_url: None,
            share_urls: Vec::new(),
            reset_code: false,
            avoid_port: None,
            connection: None,
            images,
            attempt: 0,
            auto_connect: false,
            smoke,
            updates,
            _subs: subs,
        };
        this.apply_theme(window, cx);
        this.launch(window, cx);
        this
    }

    /// The saved choice at launch: connect right away, unless the last launch ended right after doing so.
    fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.smoke.on() {
            // What opens at launch stays as it is (remember = the saved choice).
            self.remember = !self.config.mode.is_empty();
            if self.smoke == crate::smoke::Smoke::Direct {
                match crate::smoke::remote_target() {
                    Some((url, code)) => self.connect_remote(url, code, self.config.mode == "remote", window, cx),
                    None => self.connect_local(self.config.mode == "local", window, cx),
                }
            }
            return;
        }
        let crashed = self.config.auto_connect_pending;
        if crashed {
            self.config = config::update(&self.dirs, |c| c.auto_connect_pending = false);
            if !self.config.mode.is_empty() {
                config::log(&self.dirs, "the app closed right after its last automatic connection: the chooser comes first");
                self.notice = Some(es_i18n::msg().launch.crashed.into());
                return;
            }
        }
        let remote_url = self.config.remote_url.clone();
        match (self.config.mode.as_str(), remote_url) {
            ("local", _) => {
                self.auto_connect = true;
                self.config = config::update(&self.dirs, |c| c.auto_connect_pending = true);
                self.connect_local(true, window, cx);
            }
            ("remote", Some(saved)) => {
                self.auto_connect = true;
                self.config = config::update(&self.dirs, |c| c.auto_connect_pending = true);
                self.connect_remote(saved, None, true, window, cx);
            }
            _ => {}
        }
    }

    pub fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.config.theme() {
            Theme::System => KitTheme::sync_system_appearance(Some(window), cx),
            Theme::Light => KitTheme::change(ThemeMode::Light, Some(window), cx),
            Theme::Dark => KitTheme::change(ThemeMode::Dark, Some(window), cx),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) {
        self.config = config::update(&self.dirs, |c| c.set_theme(theme));
        self.apply_theme(window, cx);
        cx.notify();
    }

    /// "연결".
    pub fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        match self.mode {
            Mode::Local => self.connect_local(self.remember, window, cx),
            Mode::Remote => {
                let url = self.url.read(cx).value().to_string();
                let code = self.code.read(cx).value().to_string();
                self.connect_remote(url, Some(code), self.remember, window, cx);
            }
        }
    }

    /// This computer's server again (an update that could not be installed had stopped it).
    pub fn reconnect_local(&mut self, remember: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.connection = None;
        self.images.set_client(None);
        self.connect_local(remember, window, cx);
    }

    fn connect_local(&mut self, remember: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.config = config::update(&self.dirs, |c| c.mode = if remember { "local".into() } else { String::new() });
        self.error = None;
        self.notice = None;
        if let Some((url, shared)) = self.local_url.clone() {
            self.open_local(url, shared, window, cx);
            return;
        }
        if self.local.is_some() {
            return; // starting
        }
        self.attempt += 1;
        let attempt = self.attempt;
        self.busy = Some(es_i18n::msg().server.starting.into());
        cx.notify();
        let library = config::library(&self.dirs, &self.config);
        let port = server::pick_port(self.config.port, self.avoid_port);
        self.config = config::update(&self.dirs, |c| c.port = Some(port));
        let resources = match es_shell::paths::resource_dir() {
            Ok(dir) => dir,
            Err(e) => return self.fail((es_i18n::msg().common.no_resource_dir)(&e), window, cx),
        };
        let mut opts = StartOptions {
            resources,
            library: library.path,
            models: self.dirs.models_dir(),
            log_dir: self.dirs.log_dir(),
            port,
            share: self.config.share,
            reset_code: std::mem::take(&mut self.reset_code),
            path_env: String::new(),
            lang: es_i18n::lang().id(),
        };
        let dirs = self.dirs.clone();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
        cx.spawn_in(window, async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    let (path_env, how) = es_shell::pathenv::wait();
                    opts.path_env = path_env;
                    config::log(&dirs, &format!("starting the server on port {port}, library {}; PATH ({how})", opts.library.display()));
                    LocalServer::start(opts, move |event| {
                        let _ = tx.unbounded_send(event);
                    })
                })
                .await;
            let ok = this
                .update_in(cx, |this, window, cx| match started {
                    _ if this.attempt != attempt => false,
                    Ok(server) => {
                        config::log(&this.dirs, &format!("spawned server pid {} port {}", server.pid, server.port));
                        this.local = Some(server);
                        true
                    }
                    Err(e) => {
                        this.fail(e, window, cx);
                        false
                    }
                })
                .unwrap_or(false);
            if !ok {
                return;
            }
            while let Some(event) = rx.next().await {
                if this.update_in(cx, |this, window, cx| this.on_server_event(event, window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn on_server_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let m = es_i18n::msg();
        match event {
            Event::Ready(ready) => {
                config::log(&self.dirs, &format!("server ready {}{}", ready.url, if ready.share.is_some() { " (shared)" } else { "" }));
                let shared = ready.share.is_some();
                self.share_urls = ready.share.clone().unwrap_or_default();
                self.local_url = Some((ready.url.clone(), shared));
                self.open_local(ready.url, shared, window, cx);
            }
            Event::Exited(exit) => {
                let port = self.local.take().map(|s| s.port);
                self.local_url = None;
                config::log(&self.dirs, &format!("server exited on its own ({}), ready: {}", exit.how, exit.was_ready));
                if exit.port_taken && self.avoid_port.is_none() {
                    self.avoid_port = port;
                    self.config = config::update(&self.dirs, |c| c.port = None);
                    self.busy = None;
                    config::log(&self.dirs, "the port is taken: trying another port");
                    self.connect_local(self.config.mode == "local", window, cx);
                    return;
                }
                let message = if exit.was_ready { (m.server.exited)(&exit.how) } else { (m.server.not_started)(&exit.how) };
                self.fail(message, window, cx);
            }
            Event::TimedOut => {
                self.local = None;
                self.fail((m.server.not_ready)(server::READY_TIMEOUT.as_secs()), window, cx);
            }
        }
    }

    /// This computer's server is ready: its health, then the app.
    fn open_local(&mut self, url: String, shared: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(origin) = url::Url::parse(&url) else { return };
        let library = self.local.as_ref().map(|s| s.library.clone());
        let auth = match (shared, library.and_then(|l| server::access_code(&l))) {
            (true, Some(code)) => Auth::Bearer(code),
            _ => Auth::None,
        };
        let client = Client::new(origin.clone(), auth, VERSION);
        self.attempt += 1;
        let attempt = self.attempt;
        self.busy = Some(es_i18n::msg().chooser.connecting.into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let probe = client.clone();
            let health = cx
                .background_executor()
                .spawn(async move { probe.health().map_err(|e| e.to_string()).and_then(|h| remote::check_version(&origin, &h).map(|_| h)) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.attempt != attempt {
                    return;
                }
                match health {
                    Ok(health) => this.connected(client, health, None, window, cx),
                    Err(e) => this.fail(e, window, cx),
                }
            });
        })
        .detach();
    }

    fn connect_remote(&mut self, url: String, code: Option<String>, remember: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.notice = None;
        let origin = match remote::parse(&url) {
            Ok(origin) => origin,
            Err(e) => {
                self.fail(e, window, cx);
                return;
            }
        };
        self.attempt += 1;
        let attempt = self.attempt;
        self.busy = Some(es_i18n::msg().chooser.checking.into());
        cx.notify();
        let saved = sessions::get(&self.dirs, origin.as_str());
        let target = origin.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { remote::connect(&target, code.as_deref(), saved.as_deref(), VERSION) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.attempt != attempt {
                    return;
                }
                match result {
                    Ok(connected) => {
                        let key = origin.as_str();
                        match &connected.session {
                            Some(token) => sessions::set(&this.dirs, key, token),
                            None => sessions::forget(&this.dirs, key),
                        }
                        this.config = config::update(&this.dirs, |c| {
                            c.remote_url = Some(key.to_string());
                            c.mode = if remember { "remote".into() } else { String::new() };
                        });
                        config::log(&this.dirs, &format!("connected to {key} (login: {})", connected.session.is_some()));
                        this.code.update(cx, |s, cx| s.set_value("", window, cx));
                        // Another computer's server is used: this computer's is not needed.
                        this.stop_local();
                        this.connected(connected.client, connected.health, Some(key.to_string()), window, cx);
                    }
                    Err(e) => {
                        let shown = (es_i18n::msg().launch.saved_failed)(&e);
                        this.fail(if this.auto_connect { shown } else { e }, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn connected(&mut self, client: Client, health: HealthResponse, remote: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = None;
        self.error = None;
        let images = self.images.clone();
        let ui_file = self.dirs.data_dir().join("ui-state.json");
        self.connection = Some(cx.new(|cx| Workspace::new(client, health, remote, &images, ui_file, window, cx)));
        if std::mem::take(&mut self.auto_connect) {
            let dirs = self.dirs.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(AUTO_CONNECT_SETTLED).await;
                config::update(&dirs, |c| c.auto_connect_pending = false);
            })
            .detach();
        }
        cx.notify();
    }

    /// An attempt failed: the chooser, with the error.
    fn fail(&mut self, message: String, _window: &mut Window, cx: &mut Context<Self>) {
        config::log(&self.dirs, &format!("connection failed: {message}"));
        self.busy = None;
        self.error = Some(message);
        self.connection = None;
        self.images.set_client(None);
        self.auto_connect = false;
        cx.notify();
    }

    /// "연결 대상 바꾸기…": back to the chooser. This computer's server keeps running behind it.
    pub fn change_connection(&mut self, _: &ChangeConnection, _window: &mut Window, cx: &mut Context<Self>) {
        self.attempt += 1;
        self.busy = None;
        if let Some(conn) = self.connection.take() {
            self.mode = if conn.read(cx).remote.is_some() { Mode::Remote } else { Mode::Local };
        }
        self.images.set_client(None);
        cx.notify();
    }

    /// What opens at launch: the connection in use (자동) or the chooser.
    pub fn set_startup(&mut self, auto: bool, cx: &mut Context<Self>) {
        let remote = self.connection.as_ref().is_some_and(|w| w.read(cx).remote.is_some());
        let mode = match (auto, remote) {
            (false, _) => "",
            (true, true) => "remote",
            (true, false) => "local",
        };
        self.config = config::update(&self.dirs, |c| c.mode = mode.into());
        cx.notify();
    }

    /// 다른 기기에서 접속 허용 / 접속 코드 새로 만들기 while this computer's server does not run: its next start.
    pub fn set_share(&mut self, share: Option<bool>, reset_code: bool) {
        if let Some(on) = share {
            self.config = config::update(&self.dirs, |c| c.share = on);
        }
        self.reset_code |= reset_code;
        config::log(&self.dirs, &format!("sharing {:?}, new code {reset_code}: applies at the next local start", share));
    }

    /// The same, with this computer's server running: it stops, then starts again with the change (the chooser shows
    /// meanwhile; the app opens again on it once it is ready).
    pub fn restart_local(&mut self, share: Option<bool>, reset_code: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.set_share(share, reset_code);
        let remember = self.config.mode == "local";
        self.attempt += 1;
        self.connection = None;
        self.images.set_client(None);
        self.local_url = None;
        self.share_urls.clear();
        self.busy = Some(es_i18n::msg().server.starting.into());
        cx.notify();
        let stopping = self.local.take();
        let dirs = self.dirs.clone();
        config::log(&self.dirs, "restarting the server (sharing changed)");
        cx.spawn_in(window, async move |this, cx| {
            if let Some(server) = stopping {
                let pid = server.pid;
                let how = cx.background_executor().spawn(async move { server.stop() }).await;
                config::log(&dirs, &format!("server pid {pid} stopped ({})", how.unwrap_or_default()));
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                this.connect_local(remember, window, cx);
            });
        })
        .detach();
    }

    /// ⌘, (the menu, the top bar's ⚙): the settings dialog.
    pub fn open_settings(&mut self, _: &crate::OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        crate::settings::open(Some(cx.entity()), self.connection.clone(), window, cx);
    }

    pub fn stop_local(&mut self) {
        self.local_url = None;
        self.share_urls.clear();
        if let Some(server) = self.local.take() {
            let dirs = self.dirs.clone();
            std::thread::spawn(move || {
                let how = server.stop();
                config::log(&dirs, &format!("server pid {} stopped ({})", server.pid, how.unwrap_or_default()));
            });
        }
    }

    /// The library folder: the folder picker, then the check.
    pub fn pick_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(es_i18n::msg().library.pick_title.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| match config::library_warning(&path) {
                Some(warning) => {
                    this.pending_library = Some(PendingLibrary { path, warning });
                    cx.notify();
                }
                None => this.set_library(Some(path), window, cx),
            });
        })
        .detach();
    }

    pub fn set_library(&mut self, path: Option<PathBuf>, _window: &mut Window, cx: &mut Context<Self>) {
        self.pending_library = None;
        match config::set_library(&self.dirs, path.as_deref()) {
            Ok(library) => {
                self.config = config::load(&self.dirs);
                let running_elsewhere = self.local.as_ref().is_some_and(|s| s.library != library.path);
                config::log(&self.dirs, &format!("library set to {}", library.path.display()));
                if running_elsewhere {
                    self.stop_local();
                }
                let m = &es_i18n::msg().library;
                self.notice = Some(if running_elsewhere { m.changed_stopping } else { m.changed }.into());
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    pub fn open_library_folder(&mut self, cx: &mut Context<Self>) {
        let library = config::library(&self.dirs, &self.config).path;
        let _ = std::fs::create_dir_all(&library);
        cx.open_with_system(&library);
    }
}

impl Render for EasyStudy {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.connection {
            Some(workspace) => workspace.clone().into_any_element(),
            None => self.render_chooser(window, cx).into_any_element(),
        };
        let banner = self.render_update_banner(cx);
        // A workspace draws the messages itself, under its top bar.
        let toasts = if self.connection.is_none() { crate::toast::layer(cx) } else { None };
        div()
            .id("easy-study")
            .relative()
            .flex()
            .flex_col()
            .key_context("EasyStudy")
            .on_action(cx.listener(Self::change_connection))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(|this, _: &crate::CheckForUpdates, _, cx| {
                this.updates.update(cx, |u, cx| u.check(es_update::How::Manual, cx));
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .children(banner)
            .child(div().flex_1().min_h_0().child(body))
            .children(toasts)
    }
}

use gpui_kit::component::ActiveTheme;
