//! Where an update is staged, and what earlier ones left behind. The names are tauri-plugin-updater's, so the Tauri
//! app's leftovers are found here and this crate's by the Tauri app's cleanup: `tauri_current_app*` (the old app while
//! it is replaced), `tauri_updated_app*` (the new .app while it is unpacked) and `<app>-<version>-updater-*` (the
//! plugin's Windows installer folder; here the download's folder on every OS).

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use semver::Version;

/// A leftover of the plugin's kind is removed once it is this old.
const DAY: Duration = Duration::from_secs(24 * 3600);

/// The folder an update of `target` (the .app, the AppImage) is staged in: the first of the temp folder, (Linux) the
/// cache folder and the target's own folder that is on the target's file system, so putting the new app in place is a
/// rename (the plugin's choice for the AppImage; on macOS it used the temp folder alone and failed elsewhere). Windows:
/// the temp folder (the installer copies the files).
pub fn staging_root(target: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(dev) = std::fs::metadata(target).map(|m| m.dev()) {
            let parent = target.parent().map(Path::to_path_buf);
            let found = candidates().into_iter().chain(parent).find(|dir| std::fs::metadata(dir).is_ok_and(|m| m.is_dir() && m.dev() == dev));
            if let Some(dir) = found {
                return dir;
            }
        }
    }
    let _ = target;
    std::env::temp_dir()
}

fn candidates() -> Vec<PathBuf> {
    let mut dirs = vec![std::env::temp_dir()];
    if cfg!(target_os = "linux") {
        dirs.extend(dirs::cache_dir());
    }
    dirs
}

/// The folders to look for leftovers in: the temp folder, (Linux) the cache folder, and the folder of the target (the
/// .app, the AppImage), where staging_root may have put them.
pub fn cleanup_dirs(target: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = candidates();
    if let Some(parent) = target.and_then(Path::parent).filter(|p| !dirs.iter().any(|d| d == p)) {
        dirs.push(parent.to_path_buf());
    }
    dirs
}

/// The plugin's temp folders on macOS and Linux (tempfile adds a random suffix).
pub fn is_plugin_leftover(name: &str) -> bool {
    name.starts_with("tauri_current_app") || name.starts_with("tauri_updated_app")
}

/// `<app>-<version>-updater-<random>`: the version of a download's (or the plugin's Windows installer's) folder.
pub fn updater_leftover(name: &str, app: &str) -> Option<Version> {
    let rest = name.strip_prefix(app)?.strip_prefix('-')?;
    let (version, _) = rest.split_once("-updater-")?;
    Version::parse(version).ok()
}

/// Whether a folder in one of cleanup_dirs is a leftover to remove (`age`: since it was last changed): the plugin's
/// older than a day, a download's once this version is that one or newer (its installer has run: on Windows it may
/// still be running right after an update that did not take, so only then) or older than a day.
pub fn is_stale(name: &str, age: Option<Duration>, app: &str, current: Option<&Version>) -> bool {
    let old = age.is_some_and(|age| age > DAY);
    (is_plugin_leftover(name) && old) || updater_leftover(name, app).is_some_and(|v| old || current.is_some_and(|cur| v <= *cur))
}

/// Removes the leftovers of installs that were cut short (`current`: this build's version) and says what it removed,
/// for the log. Run it at launch, before any download starts.
pub fn clean_stale(dirs: &[PathBuf], app: &str, current: &str) -> Vec<(PathBuf, io::Result<()>)> {
    let current = crate::manifest::parse_version(current);
    let now = SystemTime::now();
    let mut removed = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let age = entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| now.duration_since(t).ok());
            if is_stale(&name, age, app, current.as_ref()) {
                removed.push((entry.path(), std::fs::remove_dir_all(entry.path())));
            }
        }
    }
    removed
}

/// A new folder for a download of `version` in `root`.
pub(crate) fn download_dir(root: &Path, app: &str, version: &str) -> io::Result<PathBuf> {
    Ok(tempfile::Builder::new().prefix(&format!("{app}-{version}-updater-")).tempdir_in(root)?.keep())
}

/// The download's file name: on Windows the plugin's installer name (the NSIS installer runs from it), else the
/// app, the version and the asset's own ending.
pub(crate) fn file_name(app: &str, version: &str, suffix: &str) -> String {
    if suffix.ends_with(".exe") { format!("{app}-{version}-installer.exe") } else { format!("{app}-{version}{suffix}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_updater_folders() {
        assert!(is_plugin_leftover("tauri_current_appAbC123") && is_plugin_leftover("tauri_updated_app9x"));
        assert!(!is_plugin_leftover("easy-study") && !is_plugin_leftover("tauri_rpm_update1"));
        assert_eq!(updater_leftover("easy-study-0.5.1-updater-a1b2c3", "easy-study"), Some(Version::new(0, 5, 1)));
        let pre = updater_leftover("easy-study-0.5.0-e2e.2-updater-x", "easy-study");
        assert_eq!(pre.map(|v| v.to_string()).as_deref(), Some("0.5.0-e2e.2"));
        assert_eq!(updater_leftover("other-0.5.1-updater-x", "easy-study"), None);
        assert_eq!(updater_leftover("easy-study-notes", "easy-study"), None);

        let cur = Version::new(0, 7, 0);
        let (fresh, old) = (Some(Duration::from_secs(60)), Some(DAY * 2));
        let stale = |name, age| is_stale(name, age, "easy-study", Some(&cur));
        assert!(!stale("tauri_current_appX", fresh) && stale("tauri_current_appX", old) && !stale("tauri_updated_appX", None));
        // A download of this version or an older one: its install ran. A newer one only when old.
        assert!(stale("easy-study-0.7.0-updater-x", fresh) && stale("easy-study-0.6.20-updater-x", fresh));
        assert!(!stale("easy-study-0.7.1-updater-x", fresh) && stale("easy-study-0.7.1-updater-x", old));
        assert!(!stale("easy-study-notes", old) && !stale("library", old));
        assert!(!is_stale("easy-study-0.6.0-updater-x", fresh, "easy-study", None));
    }

    #[test]
    fn download_names() {
        assert_eq!(file_name("easy-study", "0.7.0", "_x64-setup.exe"), "easy-study-0.7.0-installer.exe");
        assert_eq!(file_name("easy-study", "0.7.0", "_aarch64.app.tar.gz"), "easy-study-0.7.0_aarch64.app.tar.gz");
        assert_eq!(file_name("easy-study", "0.7.0", "_amd64.AppImage"), "easy-study-0.7.0_amd64.AppImage");
        let root = tempfile::tempdir().unwrap();
        let dir = download_dir(root.path(), "easy-study", "0.7.0").unwrap();
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(updater_leftover(&name, "easy-study"), Some(Version::new(0, 7, 0)));
        assert!(dir.is_dir() && dir.parent() == Some(root.path()));
    }

    #[test]
    fn leftovers_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let dir = root.path().join(name);
            std::fs::create_dir_all(dir.join("inside")).unwrap();
            std::fs::write(dir.join("inside/file"), b"x").unwrap();
            dir
        };
        let (installed, newer, plugin_old, plugin_new) =
            (make("easy-study-0.7.0-updater-a"), make("easy-study-0.8.0-updater-b"), make("tauri_current_appOld"), make("tauri_updated_appNew"));
        let other = make("easy-study");
        std::fs::write(root.path().join("easy-study-0.1.0-updater-file"), b"not a folder").unwrap();
        // Two days old (Windows cannot open a folder this way: there it stays fresh).
        #[cfg(unix)]
        std::fs::File::open(&plugin_old).unwrap().set_modified(SystemTime::now() - DAY * 2).unwrap();
        let removed = clean_stale(&[root.path().to_path_buf(), root.path().join("missing")], "easy-study", "0.7.0");
        assert!(removed.iter().all(|(_, r)| r.is_ok()), "{removed:?}");
        let mut paths: Vec<&PathBuf> = removed.iter().map(|(p, _)| p).collect();
        paths.sort();
        let expected = if cfg!(unix) { vec![&installed, &plugin_old] } else { vec![&installed] };
        assert_eq!(paths, expected);
        assert!(!installed.exists() && plugin_old.exists() != cfg!(unix));
        assert!(newer.is_dir() && plugin_new.is_dir() && other.is_dir() && root.path().join("easy-study-0.1.0-updater-file").is_file());
    }

    #[test]
    fn staged_on_the_targets_file_system() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("easy-study.AppImage");
        std::fs::write(&target, b"x").unwrap();
        let staging = staging_root(&target);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let dev = |p: &Path| std::fs::metadata(p).unwrap().dev();
            assert_eq!(dev(&staging), dev(&target));
            assert!(staging == std::env::temp_dir() || staging == root.path());
        }
        #[cfg(windows)]
        assert_eq!(staging, std::env::temp_dir());
        // A target that does not exist: the temp folder.
        assert_eq!(staging_root(&root.path().join("missing")), std::env::temp_dir());
        let dirs = cleanup_dirs(Some(&target));
        assert_eq!(dirs.first(), Some(&std::env::temp_dir()));
        assert_eq!(dirs.last().map(PathBuf::as_path), Some(root.path()));
    }
}
