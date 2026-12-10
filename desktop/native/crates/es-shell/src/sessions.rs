//! The login sessions the app keeps for other computers' servers (es-api: `Auth::Session`): `remote-sessions.json` in
//! the data folder (owner only), origin → the session's token. The Tauri app kept the same thing as the WebView's
//! session cookie; the access code itself is never stored. A server ends a session after 30 days unused, on logout,
//! and when its access code is renewed: the app then asks for the code again.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crate::paths::Dirs;

fn file(dirs: &Dirs) -> PathBuf {
    dirs.data_dir().join("remote-sessions.json")
}

fn load_all(dirs: &Dirs) -> BTreeMap<String, String> {
    fs::read(file(dirs)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_all(dirs: &Dirs, all: &BTreeMap<String, String>) {
    let path = file(dirs);
    let tmp = path.with_extension("json.tmp");
    let Ok(bytes) = serde_json::to_vec_pretty(all) else { return };
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut f) = options.open(&tmp)
        && std::io::Write::write_all(&mut f, &bytes).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}

/// The session kept for `origin` ("http://host:port/").
pub fn get(dirs: &Dirs, origin: &str) -> Option<String> {
    load_all(dirs).remove(origin)
}

pub fn set(dirs: &Dirs, origin: &str, token: &str) {
    let mut all = load_all(dirs);
    all.insert(origin.to_string(), token.to_string());
    save_all(dirs, &all);
}

pub fn forget(dirs: &Dirs, origin: &str) {
    let mut all = load_all(dirs);
    if all.remove(origin).is_some() {
        save_all(dirs, &all);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_kept_per_origin_for_the_owner_only() {
        let home = std::env::temp_dir().join(format!("es-shell-sessions-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let dirs = Dirs::under(&home);
        assert_eq!(get(&dirs, "http://a:1/"), None);
        set(&dirs, "http://a:1/", "t1");
        set(&dirs, "https://b/", "t2");
        assert_eq!(get(&dirs, "http://a:1/").as_deref(), Some("t1"));
        forget(&dirs, "http://a:1/");
        assert_eq!(get(&dirs, "http://a:1/"), None);
        assert_eq!(get(&dirs, "https://b/").as_deref(), Some("t2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(file(&dirs)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::remove_dir_all(&home).unwrap();
    }
}
