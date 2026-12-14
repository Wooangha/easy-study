//! easy-study, the native desktop app (DESIGN §30): one window, first the chooser (where the server runs: this
//! computer or another one, DESIGN §19), then the app on that server. The window is GPUI through gpui-kit; what
//! happens around it (settings, folders, the bundled server, the API) is in crates/. A library, so that the UI tests
//! (tests/ui.rs) build the same views; src/main.rs only calls `run`.

pub mod app;
pub mod annotate;
pub mod annotations;
pub mod asr_settings;
pub mod assets;
pub mod audio_player;
pub mod chat;
pub mod chat_panel;
pub mod notes;
pub mod chooser;
pub mod dnd;
pub mod images;
pub mod layer;
pub mod digest;
pub mod feeds;
pub mod library;
pub mod markdown;
pub mod llm;
pub mod memos;
pub mod organize;
pub mod palette;
pub mod picker;
pub mod recorder;
pub mod recording_bar;
pub mod recording_uploads;
pub mod recordings_panel;
pub mod settings;
pub mod smoke;
pub mod versions;
pub mod state;
pub mod toast;
pub mod updates;
pub mod viewer;
pub mod workspace;

use gpui_kit::*;

/// The app's identifier: its settings, data and log folders. Without ES_IDENTIFIER a build is the trial app
/// (`dev.easystudy.desktop.next`), which never touches the installed app's library or settings.
pub const IDENTIFIER: &str = match option_env!("ES_IDENTIFIER") {
    Some(id) => id,
    None => "dev.easystudy.desktop.next",
};
/// The app's version (package.json, build.rs).
pub const VERSION: &str = env!("ES_VERSION");

actions!(easy_study, [Quit, ChangeConnection, OpenSettings, CheckForUpdates]);

fn window_title() -> &'static str {
    if IDENTIFIER == "dev.easystudy.desktop.next" { "easy-study next" } else { "easy-study" }
}

/// The app: its window, until it is closed.
pub fn run() {
    // The user's PATH (their login shell) for the server and the CLIs it runs: resolved while the window opens.
    es_shell::pathenv::start_resolving();
    let dirs = es_shell::Dirs::for_app(IDENTIFIER);
    es_shell::config::rotate(&dirs.log_dir().join("shell.log"), 1024 * 1024);
    es_shell::pathenv::use_cache(dirs.config_dir().join("path-cache.txt"));
    es_shell::config::log(&dirs, &format!("easy-study {VERSION} (native) {IDENTIFIER}; language {}", es_i18n::describe()));
    let smoke = smoke::Smoke::from_env();
    // A second launch brings the running copy to the front and ends here (not a smoke run: handed over, it would
    // exit 0 without testing anything).
    // After an update: the copy that installed this one may still be quitting.
    es_shell::instance::wait_for_previous(std::time::Duration::from_secs(20));
    let instance = match smoke.on() {
        true => None,
        false => match es_shell::instance::claim(&dirs.config_dir()) {
            es_shell::instance::Claim::HandedOver => {
                es_shell::config::log(&dirs, "another copy of the app runs: handed over to it");
                return;
            }
            es_shell::instance::Claim::First(instance) => instance,
        },
    };
    // The first launch after the update from the Tauri app takes over the web client's settings (state.rs).
    if let Some(servers) = state::import_webview(&dirs.data_dir().join("ui-state.json"), &dirs.config_dir().join("webview-export.json")) {
        es_shell::config::log(&dirs, &format!("took over the web client's settings ({servers} server(s))"));
    }

    gpui_kit::application().with_assets(assets::AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        palette::install(cx);
        let images = images::ServerImages::new();
        cx.set_http_client(images.clone());
        viewer::bind_keys(cx);
        picker::bind_keys(cx);
        cx.on_action(|_: &Quit, cx| cx.quit());
        if let Some(instance) = instance {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
            instance.listen(move || {
                let _ = tx.unbounded_send(());
            });
            cx.spawn(async move |cx| {
                use futures::StreamExt;
                while rx.next().await.is_some() {
                    cx.update(|cx| {
                        cx.activate(true);
                        if let Some(window) = cx.windows().into_iter().next() {
                            let _ = window.update(cx, |_, window, _| window.activate_window());
                        }
                    });
                }
            })
            .detach();
        }
        #[cfg(target_os = "macos")]
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None), KeyBinding::new("cmd-shift-k", ChangeConnection, None), KeyBinding::new("cmd-,", OpenSettings, None)]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None), KeyBinding::new("ctrl-shift-k", ChangeConnection, None), KeyBinding::new("ctrl-,", OpenSettings, None)]);
        let m = es_i18n::msg();
        cx.set_menus(vec![
            Menu { name: "easy-study".into(), disabled: false, items: vec![
                    MenuItem::action(m.settings.open, OpenSettings),
                    MenuItem::action(m.update.menu_check, CheckForUpdates),
                    MenuItem::action(m.main.change_connection, ChangeConnection),
                    MenuItem::separator(),
                    MenuItem::action("Quit", Quit),
                ],
            },
        ]);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(840.)), cx))),
            window_min_size: Some(size(px(480.), px(400.))),
            // The trial app's window says so (it runs beside the installed app).
            titlebar: Some(TitlebarOptions { title: Some(window_title().into()), ..Default::default() }),
            // Linux: the Wayland app id and X11 WM_CLASS, matched against the installed easy-study.desktop (its file
            // name and StartupWMClass), which gives the window its icon and name in the dock.
            app_id: Some("easy-study".into()),
            ..Default::default()
        };
        let dirs = dirs.clone();
        gpui_kit::open_window(options, cx, move |window, cx| {
            let root = cx.new(|cx| app::EasyStudy::new(dirs, images.clone(), smoke, window, cx));
            if smoke.on() {
                smoke::start(root.clone(), smoke, images, window, cx);
            }
            root
        })
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
