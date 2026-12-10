//! The app's folders: the same as the Tauri app's for the same identifier (Tauri 2.11's PathResolver), so an update
//! keeps desktop.json, the default library, the speech models and the logs.
//!
//! | folder | macOS | Windows | Linux |
//! |---|---|---|---|
//! | config (desktop.json) | ~/Library/Application Support/<id> | %APPDATA%\<id> | $XDG_CONFIG_HOME/<id> |
//! | data (library, models) | ~/Library/Application Support/<id> | %LOCALAPPDATA%\<id> | $XDG_DATA_HOME/<id> |
//! | logs | ~/Library/Logs/<id> | %LOCALAPPDATA%\<id>\logs | $XDG_DATA_HOME/<id>/logs |
//!
//! Test override (never set by the app itself): `EASY_STUDY_DESKTOP_HOME=<dir>` puts config, logs and data under
//! <dir>/config, <dir>/logs and <dir>/data.

use std::fs;
use std::path::{Path, PathBuf};

pub const ENV_HOME: &str = "EASY_STUDY_DESKTOP_HOME";
/// Where the bundled programs are (Node, the packed server, whisper, ffmpeg), for development and tests only.
pub const ENV_RESOURCES: &str = "EASY_STUDY_DESKTOP_RESOURCES";

/// The package name of the Linux packages (/usr/lib/<name> holds the resources).
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
const PACKAGE: &str = "easy-study";

#[derive(Clone, Debug)]
pub struct Dirs {
    pub config: PathBuf,
    pub logs: PathBuf,
    pub data: PathBuf,
}

pub(crate) fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Dirs {
    /// The folders of the app with this identifier (EASY_STUDY_DESKTOP_HOME wins). Nothing is created here.
    pub fn for_app(identifier: &str) -> Dirs {
        if let Some(home) = env_dir(ENV_HOME) {
            return Dirs::under(&home);
        }
        let fallback = || std::env::temp_dir().join("easy-study");
        let config = dirs::config_dir().map(|d| d.join(identifier)).unwrap_or_else(fallback);
        let data = dirs::data_local_dir().map(|d| d.join(identifier)).unwrap_or_else(fallback);
        #[cfg(target_os = "macos")]
        let logs = dirs::home_dir().map(|d| d.join("Library/Logs").join(identifier)).unwrap_or_else(fallback);
        #[cfg(not(target_os = "macos"))]
        let logs = dirs::data_local_dir().map(|d| d.join(identifier).join("logs")).unwrap_or_else(fallback);
        Dirs { config, logs, data }
    }

    /// The test layout: <home>/config, <home>/logs, <home>/data.
    pub fn under(home: &Path) -> Dirs {
        Dirs { config: home.join("config"), logs: home.join("logs"), data: home.join("data") }
    }

    pub fn config_dir(&self) -> PathBuf {
        ensure(self.config.clone())
    }

    pub fn log_dir(&self) -> PathBuf {
        ensure(self.logs.clone())
    }

    /// App data (the default library, the speech models). Lecture PDFs and notes live here: owner only.
    pub fn data_dir(&self) -> PathBuf {
        let dir = ensure(self.data.clone());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        dir
    }

    pub fn default_library(&self) -> PathBuf {
        self.data_dir().join("library")
    }

    pub fn models_dir(&self) -> PathBuf {
        self.data_dir().join("models")
    }
}

fn ensure(dir: PathBuf) -> PathBuf {
    let _ = fs::create_dir_all(&dir);
    dir
}

/// The bundled programs: EASY_STUDY_DESKTOP_RESOURCES, else next to a binary built by cargo the repository's
/// desktop/resources (what desktop/scripts/prepare.mjs fills), else where the installers put them (Tauri's
/// resource_dir: Contents/Resources on macOS, the exe's folder on Windows, /usr/lib/easy-study on Linux).
pub fn resource_dir() -> Result<PathBuf, String> {
    if let Some(dir) = env_dir(ENV_RESOURCES) {
        return Ok(dir);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_dir = exe.parent().ok_or("no exe folder")?.to_path_buf();
    if in_cargo_target(&exe_dir) {
        return Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../resources"));
    }
    #[cfg(windows)]
    {
        Ok(exe_dir)
    }
    #[cfg(target_os = "macos")]
    {
        exe_dir.join("../Resources").canonicalize().map_err(|e| e.to_string())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Ok(dir) = exe_dir.join(format!("../lib/{PACKAGE}")).canonicalize() {
            return Ok(dir);
        }
        if let Some(appdir) = std::env::var_os("APPDIR").filter(|d| !d.is_empty()) {
            return Ok(PathBuf::from(appdir).join(format!("usr/lib/{PACKAGE}")));
        }
        Ok(PathBuf::from(format!("/usr/lib/{PACKAGE}")))
    }
}

/// A binary cargo built: inside a `target` folder next to a Cargo.toml.
fn in_cargo_target(exe_dir: &Path) -> bool {
    exe_dir.ancestors().any(|d| d.file_name().is_some_and(|n| n == "target") && d.parent().is_some_and(|p| p.join("Cargo.toml").is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_follow_tauri() {
        let dirs = Dirs::for_app("dev.easystudy.desktop.test");
        if env_dir(ENV_HOME).is_none() {
            assert!(dirs.config.ends_with("dev.easystudy.desktop.test"));
            assert!(dirs.data.ends_with("dev.easystudy.desktop.test"));
            #[cfg(target_os = "macos")]
            {
                assert!(dirs.config.ends_with("Library/Application Support/dev.easystudy.desktop.test"));
                assert!(dirs.logs.ends_with("Library/Logs/dev.easystudy.desktop.test"));
            }
            #[cfg(not(target_os = "macos"))]
            assert!(dirs.logs.ends_with("dev.easystudy.desktop.test/logs"));
        }
        let home = Dirs::under(Path::new("/x"));
        assert_eq!((home.config, home.logs, home.data), (PathBuf::from("/x/config"), PathBuf::from("/x/logs"), PathBuf::from("/x/data")));
    }

    #[test]
    fn a_test_binary_finds_the_repositorys_resources() {
        assert!(in_cargo_target(std::env::current_exe().unwrap().parent().unwrap()));
        assert!(resource_dir().unwrap().ends_with("resources"));
    }
}
