// G5 (update bridge): the GPUI app as the old Tauri updater installs it. Copied as `easy-study` into a folder and
// packaged from there as easy-study.app (xtask package), served as an update to a Tauri e2e build; when the old app
// installs it and restarts, this runs in its place: it reads desktop.json like the shell does
// (EASY_STUDY_DESKTOP_HOME/config, else the app config dir), takes `updatedFrom` (and clears it, keeping every other
// key), writes e2e-result.json next to it, shows what it found for three seconds and quits.
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::*;
use serde_json::{Value, json};

const IDENTIFIER: &str = match option_env!("ES_IDENTIFIER") {
    Some(id) => id,
    None => "dev.easystudy.desktop",
};
const VERSION: &str = match option_env!("ES_VERSION") {
    Some(v) => v,
    None => "0.0.0",
};

fn config_dir() -> PathBuf {
    match std::env::var_os("EASY_STUDY_DESKTOP_HOME").filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home).join("config"),
        // Tauri's app_config_dir: <config dir>/<identifier> (macOS ~/Library/Application Support, Windows
        // %APPDATA%, Linux $XDG_CONFIG_HOME).
        None => dirs::config_dir().unwrap_or_else(std::env::temp_dir).join(IDENTIFIER),
    }
}

fn take_updated_from() -> (Option<String>, String) {
    let dir = config_dir();
    let file = dir.join("desktop.json");
    let mut config: Value = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
    let from = config.get("updatedFrom").and_then(Value::as_str).map(str::to_string);
    if from.is_some()
        && let Some(map) = config.as_object_mut()
    {
        map.remove("updatedFrom");
        let _ = std::fs::write(&file, serde_json::to_string_pretty(&config).unwrap());
    }
    let result = json!({
        "app": "gpui",
        "identifier": IDENTIFIER,
        "version": VERSION,
        "updatedFrom": from,
        "exe": std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
        "configKeys": config.as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
    });
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("e2e-result.json"), serde_json::to_string_pretty(&result).unwrap());
    eprintln!("e2e-result: {result}");
    (from, dir.display().to_string())
}

struct Updated {
    line: String,
}

impl Render for Updated {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().items_center().justify_center().bg(white()).text_xl().child(self.line.clone())
    }
}

fn main() {
    let (from, dir) = take_updated_from();
    let line = match from {
        Some(from) => format!("GPUI easy-study {VERSION} — {from}에서 업데이트됨"),
        None => format!("GPUI easy-study {VERSION} ({dir})"),
    };
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(640.), px(200.)), cx))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| Updated { line })).detach_and_log_err(cx);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
