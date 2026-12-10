//! What the next app takes over from the page (DESIGN §24). The native app that replaces this shell cannot read the
//! WebView's storage, so before an update is installed (install_gate, update.rs) and when the user leaves a page for
//! another connection (main.rs leave_page, bridge.rs `choose`) the shell asks the page (window.__easyStudyExport,
//! web/src/main.tsx) for
//! - its settings: the web client's localStorage items (names without the `easy-study:` prefix → the stored strings),
//!   saved in <config dir>/webview-export.json under the page's server: "local" for this computer's, otherwise the
//!   remote server's URL as desktop.json `remoteUrl` has it (a relayed page included); a page the shell cannot place
//!   is not saved. What the file has for other servers stays;
//! - how many recordings still hold audio in the page's IndexedDB that its server does not have (-1: it cannot
//!   tell): the install waits while there are any.
//!
//! A page without the hook (an older remote server's UI) gives nothing, and the install goes on as before. What a page
//! says is checked (it may be another computer's): strings only, at most MAX_ITEMS items and MAX_BYTES, names without
//! control characters; none of it goes into the log.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use tauri::AppHandle;

use crate::bridge::{self, Gate};
use crate::config::{self, lock};
use crate::{i18n, proxy, update};

pub const FILE: &str = "webview-export.json";
/// The page's caps (web/src/lib/storage.ts EXPORT_MAX_*): what is past them is left out here too.
pub const MAX_ITEMS: usize = 2000;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_NAME_BYTES: usize = 512;
/// The key of this computer's own server.
pub const LOCAL: &str = "local";

/// The hook's answer with the page's origin (a navigation may have replaced the page since the shell looked).
pub const EXPORT_JS: &str =
    "JSON.stringify(typeof window.__easyStudyExport === 'function' ? { origin: location.origin, page: window.__easyStudyExport() } : null)";

/// Serializes read-merge-write of the file (an install and a change of connection may overlap).
static FILE_LOCK: Mutex<()> = Mutex::new(());

/// window.__easyStudyExport(), checked.
#[derive(Debug, PartialEq)]
pub struct PageExport {
    pub items: Map<String, Value>,
    /// Recordings whose audio only the page has; None: the page cannot tell (-1, or anything but a count).
    pub unsent: Option<u64>,
}

impl PageExport {
    /// What EXPORT_JS gave for a page of `origin`. None: no hook, another page (a navigation came first), or not an
    /// export this shell knows (v 1). Items that are not strings, have a name that is empty, too long or has control
    /// characters, or do not fit the caps (in name order) are left out.
    pub fn parse(answer: &Value, origin: &str) -> Option<PageExport> {
        let answer = answer.as_object()?;
        if answer.get("origin").and_then(Value::as_str) != Some(origin) {
            return None;
        }
        let page = answer.get("page")?.as_object()?;
        if page.get("v").and_then(Value::as_u64) != Some(1) {
            return None;
        }
        let unsent = page.get("unsentRecordings").and_then(Value::as_u64);
        let mut items = Map::new();
        let mut bytes = 0;
        if let Some(given) = page.get("items").and_then(Value::as_object) {
            let mut names: Vec<&String> = given.keys().collect();
            names.sort();
            for name in names {
                if items.len() >= MAX_ITEMS {
                    break;
                }
                let Some(value) = given[name].as_str() else { continue };
                let size = name.len() + value.len();
                if name.is_empty() || name.len() > MAX_NAME_BYTES || name.chars().any(char::is_control) || bytes + size > MAX_BYTES {
                    continue;
                }
                bytes += size;
                items.insert(name.clone(), Value::String(value.to_string()));
            }
        }
        Some(PageExport { items, unsent })
    }

    /// Recorded audio only the page has, or the page cannot tell: the install waits.
    pub fn holds_audio(&self) -> bool {
        self.unsent != Some(0)
    }
}

/// The key of a page's server in the file: LOCAL for this computer's server, otherwise the remote server's URL in
/// desktop.json `remoteUrl`'s form (`<origin>/`): the relay's target for a relayed page, `remote_url` for a page shown
/// directly. None: neither (the shell cannot tell whose page it is).
pub fn server_key(origin: &str, local: bool, relay_target: Option<&str>, remote_url: Option<&str>) -> Option<String> {
    if local {
        return Some(LOCAL.to_string());
    }
    let parse = |s: &str| tauri::Url::parse(s).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
    let remote = match relay_target {
        Some(target) => parse(target)?,
        None => remote_url.and_then(parse).filter(|u| crate::origin_of(u) == origin)?,
    };
    Some(format!("{}/", crate::origin_of(&remote)))
}

/// One server's entry.
pub fn entry(origin: &str, exported_at: &str, app_version: &str, items: Map<String, Value>) -> Value {
    json!({ "origin": origin, "exportedAt": exported_at, "appVersion": app_version, "items": items })
}

/// The file's content with `entry` under `key`; the other servers' entries of `existing` stay (a file that is not v 1
/// is replaced).
pub fn merged(existing: Option<&[u8]>, key: &str, entry: Value) -> Value {
    let mut exports = existing
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .filter(|file| file.get("v").and_then(Value::as_u64) == Some(1))
        .and_then(|mut file| match file.get_mut("exports").map(Value::take) {
            Some(Value::Object(exports)) => Some(exports),
            _ => None,
        })
        .unwrap_or_default();
    exports.insert(key.to_string(), entry);
    json!({ "v": 1, "exports": exports })
}

/// Merges `entry` into <dir>/webview-export.json (atomically: temp file + rename).
pub fn save(dir: &Path, key: &str, entry: Value) -> io::Result<()> {
    let _guard = lock(&FILE_LOCK);
    let path = dir.join(FILE);
    let file = merged(fs::read(&path).ok().as_deref(), key, entry);
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(&file)?)?;
    fs::rename(&tmp, &path)
}

/// Asks the page the main window shows and saves its settings. None: no page (the chooser), or a page without the
/// hook. Blocks up to eval_json's 10 s: worker threads only.
pub fn export_page(app: &AppHandle) -> Option<PageExport> {
    if !bridge::shows_page(app) {
        return None;
    }
    let origin = crate::origin_of(&crate::main_window(app)?.url().ok()?);
    // (A page can cause these lines again and again, through its `choose`: limited like its other lines.)
    let Some(export) = PageExport::parse(&crate::eval_json(app, EXPORT_JS), &origin) else {
        bridge::log_limited(app, "export", &format!("export: no export from the page of {origin} (no __easyStudyExport, or no answer)"));
        return None;
    };
    let remote_url = config::load(app).remote_url;
    let key = server_key(&origin, bridge::is_local(app, &origin), proxy::target_of(app, &origin).as_deref(), remote_url.as_deref());
    let Some(key) = key else {
        bridge::log_limited(app, "export", &format!("export: not saved: which server the page of {origin} belongs to is not known"));
        return Some(export);
    };
    let (count, version) = (export.items.len(), app.package_info().version.to_string());
    let entry = entry(&origin, &update::now_rfc3339().unwrap_or_default(), &version, export.items.clone());
    let line = match save(&config::config_dir(app), &key, entry) {
        Ok(()) => format!("export: {count} settings of {key} (page {origin}) saved in {FILE}"),
        Err(e) => format!("export: could not save {FILE}: {e}"),
    };
    bridge::log_limited(app, "export", &line);
    Some(export)
}

/// The text an install waits with (the page's audio, or a page that cannot tell); None: go on, also without an export.
pub fn refusal(export: Option<&PageExport>) -> Option<&'static str> {
    export.filter(|e| e.holds_audio()).map(|_| i18n::msg().update.unsent_recordings)
}

/// The install's gate (update.rs, before and after the download): bridge::busy_gate first (what could lose audio
/// right now has its own text), then the page's export — saved, and recordings whose audio only the page has block
/// the install (the next app cannot read the page's IndexedDB). Worker threads only.
pub fn install_gate(app: &AppHandle, page_asked: bool) -> Gate {
    let gate = bridge::busy_gate(app, page_asked);
    if matches!(gate, Gate::Block(_)) {
        return gate;
    }
    let export = export_page(app);
    let Some(text) = refusal(export.as_ref()) else { return gate };
    let held = export.and_then(|e| e.unsent).map_or("an unknown number of".to_string(), |n| n.to_string());
    config::log(app, &format!("updates: not installing: {held} recordings of the page hold audio its server does not have"));
    Gate::Block(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ORIGIN: &str = "http://127.0.0.1:5350";

    fn answer(page: Value) -> Value {
        json!({ "origin": ORIGIN, "page": page })
    }

    #[test]
    fn the_pages_answer_is_checked() {
        let items = json!({ "theme": "\"dark\"", "recentDocs": "[\"d1\",\"d2\"]", "slide:d1": "12" });
        let export = PageExport::parse(&answer(json!({ "v": 1, "items": items, "unsentRecordings": 0 })), ORIGIN).unwrap();
        assert_eq!(Value::Object(export.items.clone()), items);
        assert_eq!(export.unsent, Some(0));
        assert!(!export.holds_audio());
        assert_eq!(refusal(Some(&export)), None);

        // No hook, another page, another version, no object: nothing (the install goes on).
        assert_eq!(PageExport::parse(&Value::Null, ORIGIN), None);
        assert_eq!(PageExport::parse(&json!({ "origin": "http://127.0.0.1:5351", "page": { "v": 1, "items": {} } }), ORIGIN), None);
        assert_eq!(PageExport::parse(&json!({ "page": { "v": 1, "items": {} } }), ORIGIN), None);
        assert_eq!(PageExport::parse(&answer(json!({ "v": 2, "items": {}, "unsentRecordings": 0 })), ORIGIN), None);
        assert_eq!(PageExport::parse(&answer(json!(null)), ORIGIN), None);
        assert_eq!(PageExport::parse(&answer(json!("export")), ORIGIN), None);
        assert_eq!(PageExport::parse(&json!("{}"), ORIGIN), None);

        // Unsent recordings, or a count the page cannot give: the install waits, with the fixed text.
        for (unsent, expected) in [(json!(2), Some(2)), (json!(-1), None), (json!(1.5), None), (json!("0"), None), (Value::Null, None)] {
            let export = PageExport::parse(&answer(json!({ "v": 1, "items": {}, "unsentRecordings": unsent })), ORIGIN).unwrap();
            assert_eq!(export.unsent, expected, "{unsent}");
            assert!(export.holds_audio(), "{unsent}");
            assert_eq!(refusal(Some(&export)), Some(i18n::msg().update.unsent_recordings));
        }
        let missing = PageExport::parse(&answer(json!({ "v": 1 })), ORIGIN).unwrap();
        assert_eq!((missing.items.len(), missing.unsent), (0, None));
        assert_eq!(refusal(None), None);
        assert_eq!(i18n::msg().update.unsent_recordings, "보내지 못한 녹음이 있어 업데이트를 미뤘어요. 녹음을 보낸 뒤 다시 시도해 주세요.");
        assert!(i18n::with_lang(i18n::Lang::En, || i18n::msg().update.unsent_recordings).starts_with("Some recordings haven't been sent"));
    }

    #[test]
    fn items_that_are_not_strings_bad_names_and_what_is_past_the_caps_are_left_out() {
        let long = "n".repeat(MAX_NAME_BYTES);
        let mut items = json!({
            "ok": "1", "number": 1, "object": { "a": 1 }, "null": null, "": "empty name", "tab\there": "x", "line\nbreak": "x",
            "c1\u{85}": "x", "del\u{7f}": "x", "한글": "\"값\"",
        });
        items[long.as_str()] = json!("longest");
        items[format!("{long}n").as_str()] = json!("too long");
        let export = PageExport::parse(&answer(json!({ "v": 1, "items": items, "unsentRecordings": 0 })), ORIGIN).unwrap();
        let mut names: Vec<&str> = export.items.keys().map(String::as_str).collect();
        names.sort();
        let mut expected = vec!["ok", "한글", long.as_str()];
        expected.sort();
        assert_eq!(names, expected);
        assert_eq!(export.items["한글"], "\"값\"");

        // At most MAX_ITEMS, the first in name order.
        let many: Map<String, Value> = (0..MAX_ITEMS + 50).map(|i| (format!("k{i:05}"), json!("1"))).collect();
        let export = PageExport::parse(&answer(json!({ "v": 1, "items": many, "unsentRecordings": 0 })), ORIGIN).unwrap();
        assert_eq!(export.items.len(), MAX_ITEMS);
        assert!(export.items.contains_key("k00000") && export.items.contains_key(&format!("k{:05}", MAX_ITEMS - 1)));
        assert!(!export.items.contains_key(&format!("k{MAX_ITEMS:05}")));

        // At most MAX_BYTES (UTF-8, names and values): what does not fit is skipped, smaller ones still go.
        let items = json!({
            "a": "x".repeat(MAX_BYTES - 201), "b": "y".repeat(300), "c": "가".repeat(40), "d": "가".repeat(40), "e": "z",
        });
        let export = PageExport::parse(&answer(json!({ "v": 1, "items": items, "unsentRecordings": 0 })), ORIGIN).unwrap();
        assert_eq!(export.items.len(), 3);
        for name in ["a", "c", "e"] {
            assert!(export.items.contains_key(name), "{name}");
        }
        let bytes: usize = export.items.iter().map(|(k, v)| k.len() + v.as_str().unwrap().len()).sum();
        assert!(bytes <= MAX_BYTES, "{bytes}");
    }

    #[test]
    fn pages_are_filed_under_their_server() {
        // This computer's server.
        assert_eq!(server_key(ORIGIN, true, None, Some("https://study.example/")), Some("local".into()));
        // A relayed plain-http remote: the relay's target, in desktop.json's form.
        assert_eq!(
            server_key("http://127.0.0.1:5360", false, Some("http://192.168.0.10:5180"), Some("http://192.168.0.10:5180/")),
            Some("http://192.168.0.10:5180/".into())
        );
        assert_eq!(server_key("http://127.0.0.1:5360", false, Some("http://study.example:5180"), None), Some("http://study.example:5180/".into()));
        // An https remote shown directly (and a loopback one): the remembered remote server, when it is this page's.
        assert_eq!(server_key("https://study.example", false, None, Some("https://study.example/")), Some("https://study.example/".into()));
        assert_eq!(server_key("https://study.example:8443", false, None, Some("https://Study.Example:8443/")), Some("https://study.example:8443/".into()));
        assert_eq!(server_key("http://127.0.0.1:5180", false, None, Some("http://127.0.0.1:5180/")), Some("http://127.0.0.1:5180/".into()));
        // Not known: a relay origin without a relay, another remembered server, nothing remembered.
        assert_eq!(server_key("http://127.0.0.1:5360", false, None, Some("http://192.168.0.10:5180/")), None);
        assert_eq!(server_key("https://study.example", false, None, Some("https://other.example/")), None);
        assert_eq!(server_key("https://study.example", false, None, None), None);
        assert_eq!(server_key("https://study.example", false, None, Some("not a url")), None);
        assert_eq!(server_key("http://127.0.0.1:5360", false, Some("file:///etc"), None), None);
    }

    #[test]
    fn the_file_keeps_the_other_servers() {
        let local = entry(ORIGIN, "2026-12-11T09:00:00Z", "0.6.19", Map::from_iter([("theme".to_string(), json!("\"dark\""))]));
        assert_eq!(
            merged(None, LOCAL, local.clone()),
            json!({ "v": 1, "exports": { "local": {
                "origin": ORIGIN, "exportedAt": "2026-12-11T09:00:00Z", "appVersion": "0.6.19", "items": { "theme": "\"dark\"" } } } })
        );
        let remote = entry("http://127.0.0.1:5360", "2026-12-11T10:00:00Z", "0.6.19", Map::new());
        let before = serde_json::to_vec(&merged(None, LOCAL, local.clone())).unwrap();
        let both = merged(Some(&before), "http://192.168.0.10:5180/", remote.clone());
        assert_eq!(both["exports"]["local"], local);
        assert_eq!(both["exports"]["http://192.168.0.10:5180/"], remote);
        // The same server again: replaced.
        let newer = entry(ORIGIN, "2026-12-11T11:00:00Z", "0.6.19", Map::new());
        let again = merged(Some(&serde_json::to_vec(&both).unwrap()), LOCAL, newer.clone());
        assert_eq!(again["exports"]["local"], newer);
        assert_eq!(again["exports"]["http://192.168.0.10:5180/"], remote);
        assert_eq!(again["exports"].as_object().unwrap().len(), 2);
        // A file that is not ours (or not v 1, or broken): started over.
        let bad: [&[u8]; 5] = [b"not json", br#"{"v":2,"exports":{"x":{}}}"#, br#"{"v":1,"exports":[]}"#, b"[1,2]", b""];
        for bad in bad {
            assert_eq!(merged(Some(bad), LOCAL, newer.clone()), json!({ "v": 1, "exports": { "local": newer } }));
        }
    }

    #[test]
    fn saving_merges_atomically_in_a_folder() {
        let dir = std::env::temp_dir().join(format!("easy-study-export-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let read = || serde_json::from_slice::<Value>(&fs::read(dir.join(FILE)).unwrap()).unwrap();
        let local = entry(ORIGIN, "2026-12-11T09:00:00Z", "0.6.19", Map::from_iter([("lang".to_string(), json!("\"en\""))]));
        save(&dir, LOCAL, local.clone()).unwrap();
        let remote = entry("https://study.example", "2026-12-11T10:00:00Z", "0.6.19", Map::new());
        save(&dir, "https://study.example/", remote.clone()).unwrap();
        let file = read();
        assert_eq!(file["v"], 1);
        assert_eq!(file["exports"]["local"], local);
        assert_eq!(file["exports"]["https://study.example/"], remote);
        // No temp file is left behind.
        let names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, [FILE]);
        // A broken file is replaced, not a reason to fail.
        fs::write(dir.join(FILE), b"{ broken").unwrap();
        save(&dir, LOCAL, local.clone()).unwrap();
        assert_eq!(read(), json!({ "v": 1, "exports": { "local": local } }));
        // A folder that is gone: an error (logged by export_page), never a panic.
        fs::remove_dir_all(&dir).unwrap();
        assert!(save(&dir, LOCAL, local).is_err());
    }

    #[test]
    fn the_hook_is_called_with_the_pages_origin() {
        assert_eq!(
            EXPORT_JS,
            "JSON.stringify(typeof window.__easyStudyExport === 'function' ? { origin: location.origin, page: window.__easyStudyExport() } : null)"
        );
    }
}
