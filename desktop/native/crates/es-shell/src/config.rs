//! The app's own settings (desktop.json in the config folder), the library folder and the app's log (DESIGN §19).
//! The same file and fields as the Tauri shell's (desktop/src-tauri/src/config.rs); fields this build does not know
//! are kept when it rewrites the file.
//!
//! Test override (never set by the app itself): `EASY_STUDY_DESKTOP_LIBRARY=<dir>`: the library folder, whatever the
//! settings say.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::lock;
use crate::paths::{Dirs, env_dir};

pub const ENV_LIBRARY: &str = "EASY_STUDY_DESKTOP_LIBRARY";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// What opens at launch ("다음에도 바로 연결"): "local", "remote" or "" (the chooser).
    #[serde(default)]
    pub mode: String,
    /// The last remote server, origin only (the access code is never stored here).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    /// The local server's port (the Tauri app kept it for the page origin; kept here so an update keeps the port).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// A library folder the user picked; None = <data dir>/library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    /// The app's theme: "" = the system's, "light" or "dark".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub theme: String,
    /// Automatic update checks at launch and every 6 hours (None = on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_check: Option<bool>,
    /// The version an in-app update was installed from (set just before the install, read once at the next launch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_from: Option<String>,
    /// Set before a remembered connection opens at launch, cleared once it has been up for a while (or the app quit
    /// normally): still set at the next launch means the app died right after connecting, and the chooser comes first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_connect_pending: bool,
    /// "다른 기기에서 접속 허용": the local server listens on every interface with the login on. The access code
    /// itself lives only in the library's .auth.json, which the server owns.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub share: bool,
    /// The Tauri app's loopback relay port for plain-http remote servers (unused by the native app; kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_port: Option<u16>,
    /// Fields this build does not know (written by a newer version): kept when an older build rewrites the file.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// The theme setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Config {
    pub fn theme(&self) -> Theme {
        match self.theme.as_str() {
            "light" => Theme::Light,
            "dark" => Theme::Dark,
            _ => Theme::System,
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = match theme {
            Theme::System => String::new(),
            Theme::Light => "light".into(),
            Theme::Dark => "dark".into(),
        };
    }
}

/// Where the local server keeps its library, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    pub path: PathBuf,
    pub is_default: bool,
    pub from_env: bool,
}

/// Serializes read-modify-write of desktop.json (several threads change it).
static CONFIG_LOCK: Mutex<()> = Mutex::new(());

fn config_file(dirs: &Dirs) -> PathBuf {
    dirs.config_dir().join("desktop.json")
}

/// Whether the settings file exists (false on the very first launch).
pub fn exists(dirs: &Dirs) -> bool {
    config_file(dirs).is_file()
}

pub fn load(dirs: &Dirs) -> Config {
    fs::read(config_file(dirs)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Loads, changes and saves the settings (atomically: temp file + rename).
pub fn update(dirs: &Dirs, change: impl FnOnce(&mut Config)) -> Config {
    let _guard = lock(&CONFIG_LOCK);
    let mut cfg = load(dirs);
    change(&mut cfg);
    let path = config_file(dirs);
    let tmp = path.with_extension("json.tmp");
    if let Ok(bytes) = serde_json::to_vec_pretty(&cfg)
        && fs::write(&tmp, bytes).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
    cfg
}

pub fn library(dirs: &Dirs, cfg: &Config) -> Library {
    if let Some(dir) = env_dir(ENV_LIBRARY) {
        let path = std::path::absolute(&dir).unwrap_or(dir);
        return Library { path, is_default: false, from_env: true };
    }
    match cfg.library.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => Library { path: PathBuf::from(p), is_default: false, from_env: false },
        None => Library { path: dirs.default_library(), is_default: true, from_env: false },
    }
}

/// A non-empty folder without any sign of an easy-study library (a documents folder picked by mistake): the question
/// to ask before using it.
pub fn library_warning(dir: &Path) -> Option<String> {
    let texts = &es_i18n::msg().library;
    let entries: Vec<_> = match fs::read_dir(dir) {
        Ok(entries) => entries.flatten().take(500).collect(),
        Err(e) => return Some((texts.unreadable)(&e.to_string())),
    };
    let names: Vec<String> = entries.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let visible = names.iter().filter(|n| !matches!(n.as_str(), ".DS_Store" | "desktop.ini" | "Thumbs.db")).count();
    let markers = ["layout.json", "courses", ".server.lock", ".auth.json"];
    let is_library = names.iter().any(|n| markers.contains(&n.as_str())) || entries.iter().any(|e| e.path().join("doc.json").is_file());
    (visible > 0 && !is_library).then(|| {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string());
        (texts.not_a_library)(&name)
    })
}

/// Uses `dir` as the library (None = the default one): a writable folder. Returns the new library.
pub fn set_library(dirs: &Dirs, dir: Option<&Path>) -> Result<Library, String> {
    let texts = &es_i18n::msg().library;
    if env_dir(ENV_LIBRARY).is_some() {
        return Err((texts.from_env)(ENV_LIBRARY));
    }
    let chosen = match dir {
        None => None,
        Some(dir) => {
            if !dir.is_absolute() || !dir.is_dir() {
                return Err((texts.not_a_folder)(&dir.display().to_string()));
            }
            let probe = dir.join(format!(".easy-study-write-test-{}", std::process::id()));
            fs::write(&probe, b"").map_err(|e| (texts.not_writable)(&dir.display().to_string(), &e.to_string()))?;
            let _ = fs::remove_file(&probe);
            (dir != dirs.default_library()).then(|| dir.to_string_lossy().into_owned())
        }
    };
    let cfg = update(dirs, |c| c.library = chosen);
    Ok(library(dirs, &cfg))
}

fn stamp() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{}.{:03}", now.as_secs(), now.subsec_millis())
}

/// Appends a line to `file`.
pub fn append_log(file: &Path, line: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "{line}");
    }
}

/// The app's own log: <log dir>/shell.log (the Tauri shell's file name, kept).
pub fn log(dirs: &Dirs, msg: &str) {
    append_log(&dirs.log_dir().join("shell.log"), &format!("[{}] {msg}", stamp()));
}

/// Keeps a log file below `max` bytes across launches (one previous generation: <name>.1).
pub fn rotate(file: &Path, max: u64) {
    if fs::metadata(file).map(|m| m.len() > max).unwrap_or(false) {
        let _ = fs::rename(file, file.with_extension("log.1"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_written_by_a_newer_build_survive_a_rewrite() {
        let newer = r#"{"mode":"local","port":5351,"theme":"dark","updateCheck":false,"futureSetting":{"a":[1,2]},"other":"x"}"#;
        let mut cfg: Config = serde_json::from_str(newer).unwrap();
        assert_eq!((cfg.mode.as_str(), cfg.port, cfg.theme(), cfg.update_check), ("local", Some(5351), Theme::Dark, Some(false)));
        cfg.mode = String::new();
        let written: serde_json::Value = serde_json::to_value(&cfg).unwrap();
        assert_eq!(written["futureSetting"], serde_json::json!({ "a": [1, 2] }));
        assert_eq!(written["other"], "x");
        assert_eq!(written["mode"], "");
        // Defaults stay out of the file.
        let plain: serde_json::Value = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(plain, serde_json::json!({ "mode": "" }));
        assert_eq!(Config::default().theme(), Theme::System);
        let pending: Config = serde_json::from_str(r#"{"mode":"remote","autoConnectPending":true,"updatedFrom":"0.5.0"}"#).unwrap();
        assert!(pending.auto_connect_pending && pending.extra.is_empty());
        assert_eq!(pending.updated_from.as_deref(), Some("0.5.0"));
        // The Tauri app's fields (0.5.1): read back, written only when set.
        let shared: Config = serde_json::from_str(r#"{"mode":"","port":5378,"share":true,"proxyPort":5379}"#).unwrap();
        assert!(shared.share && shared.extra.is_empty());
        assert_eq!(shared.proxy_port, Some(5379));
        let written: serde_json::Value = serde_json::to_value(&shared).unwrap();
        assert_eq!(written, serde_json::json!({ "mode": "", "port": 5378, "share": true, "proxyPort": 5379 }));
        let mut themed = Config::default();
        for theme in [Theme::Light, Theme::Dark, Theme::System] {
            themed.set_theme(theme);
            assert_eq!(themed.theme(), theme);
        }
        assert_eq!(themed.theme, "");
    }

    #[test]
    fn update_rewrites_the_file_and_keeps_unknown_keys() {
        let home = std::env::temp_dir().join(format!("es-shell-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let dirs = Dirs::under(&home);
        assert!(!exists(&dirs));
        fs::create_dir_all(&dirs.config).unwrap();
        fs::write(dirs.config.join("desktop.json"), r#"{"mode":"remote","remoteUrl":"http://host:5180/","futureSetting":1}"#).unwrap();
        let cfg = update(&dirs, |c| c.mode = "local".into());
        assert_eq!(cfg.mode, "local");
        let raw: serde_json::Value = serde_json::from_slice(&fs::read(dirs.config.join("desktop.json")).unwrap()).unwrap();
        assert_eq!(raw, serde_json::json!({ "mode": "local", "remoteUrl": "http://host:5180/", "futureSetting": 1 }));
        let lib = library(&dirs, &cfg);
        if env_dir(ENV_LIBRARY).is_none() {
            assert_eq!(lib, Library { path: home.join("data/library"), is_default: true, from_env: false });
        }
        fs::remove_dir_all(&home).unwrap();
    }
}
