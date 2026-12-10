//! What the app remembers on this device about each server it was connected to (the web client kept it in the
//! browser's localStorage, which was per server too): the chosen course, the folded groups and sections, the lecture
//! open last and the slide each lecture was left at. `<data>/ui-state.json`, written a moment after a change.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The key of this computer's own server (its port may change between launches).
pub const LOCAL: &str = "local";
/// Slides remembered per server: the oldest lectures are forgotten past this.
const MAX_SLIDES: usize = 500;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerState {
    /// The course chosen in the library (None: 미분류). Absent: the first course.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub course: Option<Option<String>>,
    /// Collapsed groups and sections (es_core::layout::collapse_key).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub collapsed: BTreeSet<String>,
    /// The lecture open last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_doc: Option<String>,
    /// The slides' zoom (es_core::zoom; absent: 맞춤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f32>,
    /// The lectures opened last, newest first (the lecture picker, es_core::picker).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<String>,
    /// Where each lecture was left: its slide (1-based) and the deck revision it belongs to.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slides: BTreeMap<String, (u32, u32)>,
    /// The deck swap (DeckChange.rev) whose banner was dismissed, per lecture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub deck_seen: BTreeMap<String, u32>,
    /// Order the slides were written in, oldest first (for forgetting).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slide_order: Vec<String>,
    /// The LLM new digests (later sessions) run on (es_core::providers; absent: the first available).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<es_core::providers::ProviderChoice>,
    /// The chat shown last in each lecture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chats: BTreeMap<String, String>,
}

impl ServerState {
    pub fn remember_slide(&mut self, doc_id: &str, slide: u32, deck_rev: u32) {
        self.slides.insert(doc_id.to_string(), (slide, deck_rev));
        self.slide_order.retain(|d| d != doc_id);
        self.slide_order.push(doc_id.to_string());
        while self.slide_order.len() > MAX_SLIDES {
            let old = self.slide_order.remove(0);
            self.slides.remove(&old);
        }
    }

    /// The slide a lecture was left at, if it belongs to its current deck.
    pub fn slide(&self, doc_id: &str, deck_rev: u32) -> Option<u32> {
        self.slides.get(doc_id).filter(|(_, rev)| *rev == deck_rev).map(|(slide, _)| *slide)
    }
}

/// What holds for every server: how the lecture screen is laid out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    /// The side panel is folded away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub side_hidden: bool,
    /// Its width (absent: SIDE_WIDTH).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_width: Option<f32>,
    /// 정리본 shows every slide (otherwise the current one).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub digest_all: bool,
    /// The 필기 tools' colors and pen width, and whether 필기 is shown (per device, as the web client kept them).
    #[serde(default)]
    pub pens: Pens,
    /// The side panel's tab.
    #[serde(default, skip_serializing_if = "SideTab::is_default")]
    pub side_tab: SideTab,
    /// The chat's ±N (None: chat::DEFAULT_NEIGHBORS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbors: Option<u32>,
    /// 학생의 메모를 튜터에게 보이기 (None: on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memos_to_tutor: Option<bool>,
    /// 슬라이드에 질문 표시 보기 (None: on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_markers: Option<bool>,
    /// The recording settings (es_core::recording::settings::StoredRecordingSettings, as the web client stored them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<serde_json::Value>,
    /// The one-time notice about recording rules was confirmed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recording_consent: bool,
    /// The 녹음 tab's transcript: "current" (the focused slide) or "all" (es_core::recording::panel::TranscriptMode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_mode: Option<String>,
    /// The 녹음 tab's player: its speed (0.5–3), and whether the slides follow what is playing (default on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_slides: Option<bool>,
    /// 그때 필기 재생: while a recording plays, the slides show only the 필기 made up to that moment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replay_ink: bool,
    /// The live transcript under the bar shows its last line only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live_strip_collapsed: bool,
}

/// The tabs of the side panel (the web's PanelTab).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideTab {
    #[default]
    Chat,
    Digest,
    Notes,
    Memos,
    Recordings,
}

impl SideTab {
    fn is_default(&self) -> bool {
        *self == SideTab::Chat
    }
}

/// The color of new 필기, the 펜's ink and width, and 필기 보기/숨기기 (shared/types.ts AnnotationDeviceSettings).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Pens {
    pub color: es_api::AnnotationColor,
    pub ink_color: es_api::AnnotationColor,
    pub ink_width: f64,
    pub hidden: bool,
}

impl Default for Pens {
    fn default() -> Self {
        Pens { color: es_api::AnnotationColor::Yellow, ink_color: es_api::AnnotationColor::Black, ink_width: es_api::INK_WIDTHS[1], hidden: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    servers: BTreeMap<String, ServerState>,
    #[serde(default)]
    layout: Layout,
    /// The web client's settings were taken over (import_webview), or there were none to take.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    webview_imported: bool,
}

/// webview-export.json, which the last Tauri release wrote just before it installed this app (desktop/src-tauri
/// update.rs): for each server ("local" or the remote server's URL), the page's localStorage items without their
/// "easy-study:" prefix, each the JSON text web/src/lib/storage.ts wrote.
#[derive(Deserialize)]
struct WebviewExport {
    v: u32,
    #[serde(default)]
    exports: BTreeMap<String, WebviewEntry>,
}

#[derive(Deserialize)]
struct WebviewEntry {
    #[serde(default)]
    items: BTreeMap<String, String>,
}

/// Takes over the web client's settings once, at the first launch after the update from the Tauri app (the file in
/// the config folder, `ui_file` this app's ui-state.json): per server where the lecture of each slide was left, the
/// recent and last lectures, folded courses, zoom, model and chats; the lecture screen's layout from this computer's
/// server (else the first). What this app already remembers wins; anything malformed is skipped. Returns how many
/// servers were taken over (None: nothing to do).
pub fn import_webview(ui_file: &Path, export_file: &Path) -> Option<usize> {
    let mut ui = UiState::load(ui_file.to_path_buf(), LOCAL);
    if ui.file.webview_imported {
        return None;
    }
    let bytes = std::fs::read(export_file).ok()?;
    let export = serde_json::from_slice::<WebviewExport>(&bytes).ok().filter(|e| e.v == 1);
    let mut servers = 0;
    let entries = export.map(|e| e.exports).unwrap_or_default();
    let layout_from = entries.keys().find(|k| *k == LOCAL).or(entries.keys().next()).cloned();
    for (server, entry) in &entries {
        let key = if server == LOCAL {
            LOCAL.to_string()
        } else {
            match es_api::remote::parse(server) {
                Ok(url) => url.as_str().to_string(),
                Err(_) => continue,
            }
        };
        let items = WebItems(&entry.items);
        items.apply_to_server(ui.file.servers.entry(key).or_default());
        if layout_from.as_deref() == Some(server.as_str()) {
            items.apply_to_layout(&mut ui.file.layout);
        }
        servers += 1;
    }
    ui.file.webview_imported = true;
    ui.save();
    Some(servers)
}

/// One server's items, read the way the web client read them (web/src/lib/storage.ts readStorage with its checks).
struct WebItems<'a>(&'a BTreeMap<String, String>);

impl WebItems<'_> {
    fn value<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_str(self.0.get(key)?).ok()
    }

    fn number(&self, key: &str) -> Option<f64> {
        self.value::<f64>(key).filter(|n| n.is_finite())
    }

    fn apply_to_server(&self, s: &mut ServerState) {
        let doc_id = |id: &str| !id.is_empty() && id.len() <= 200;
        if s.last_doc.is_none() {
            s.last_doc = self.value::<String>("lastDoc").filter(|d| doc_id(d));
        }
        if s.recent.is_empty() {
            s.recent = self.value::<Vec<String>>("recentDocs").unwrap_or_default().into_iter().filter(|d| doc_id(d)).take(50).collect();
        }
        if s.zoom.is_none() {
            s.zoom = self
                .number("zoom")
                .map(|z| z as f32)
                .filter(|z| (es_core::zoom::ZOOM_MIN..=es_core::zoom::ZOOM_MAX).contains(z))
                .map(es_core::zoom::clamp_zoom);
        }
        if s.choice.is_none() {
            s.choice = self.value::<es_core::providers::ProviderChoice>("providerChoice");
        }
        if s.collapsed.is_empty() {
            s.collapsed = self.value::<Vec<String>>("collapsed").unwrap_or_default().into_iter().collect();
        }
        for key in self.0.keys() {
            if let Some(doc) = key.strip_prefix("slide:").filter(|d| doc_id(d)) {
                let slide = self.number(key).filter(|n| *n >= 1.0 && n.fract() == 0.0 && *n <= 100_000.0);
                let rev = self.number(&format!("slideRev:{doc}")).filter(|n| *n >= 0.0 && n.fract() == 0.0).unwrap_or(0.0);
                if let Some(slide) = slide.filter(|_| !s.slides.contains_key(doc)) {
                    s.remember_slide(doc, slide as u32, rev as u32);
                }
            } else if let Some(doc) = key.strip_prefix("session:").filter(|d| doc_id(d))
                && let Some(id) = self.value::<String>(key).filter(|id| !id.is_empty() && id.len() <= 200)
            {
                s.chats.entry(doc.to_string()).or_insert(id);
            } else if let Some(doc) = key.strip_prefix("deckSeen:").filter(|d| doc_id(d))
                && let Some(rev) = self.number(key).filter(|n| *n >= 0.0 && n.fract() == 0.0)
            {
                s.deck_seen.entry(doc.to_string()).or_insert(rev as u32);
            }
        }
    }

    fn apply_to_layout(&self, l: &mut Layout) {
        let fresh = Layout::default();
        let flag = |key: &str| self.value::<bool>(key);
        if l.side_hidden == fresh.side_hidden {
            l.side_hidden = flag("chatCollapsed").unwrap_or(l.side_hidden);
        }
        if l.digest_all == fresh.digest_all {
            l.digest_all = self.value::<String>("digestMode").is_some_and(|m| m == "all");
        }
        if l.pens == fresh.pens {
            let pens = &mut l.pens;
            pens.color = self.value("annotColor").unwrap_or(pens.color);
            pens.ink_color = self.value("inkColor").filter(|c| es_api::INK_COLORS.contains(c)).unwrap_or(pens.ink_color);
            pens.ink_width = self.number("inkWidth").filter(|w| es_api::INK_WIDTHS.contains(w)).unwrap_or(pens.ink_width);
            pens.hidden = flag("annotLayer").map(|shown| !shown).unwrap_or(pens.hidden);
        }
        if l.neighbors.is_none() {
            l.neighbors = self.number("neighbors").filter(|n| *n >= 0.0 && *n <= 10.0 && n.fract() == 0.0).map(|n| n as u32);
        }
        l.memos_to_tutor = l.memos_to_tutor.or(flag("memosToTutor"));
        l.question_markers = l.question_markers.or(flag("questionMarkers"));
        if l.recording.is_none() {
            l.recording = self.value::<serde_json::Value>("recordingSettings").filter(|v| v.is_object());
        }
        l.recording_consent = l.recording_consent || flag("recordingConsent") == Some(true);
        if l.transcript_mode.is_none() {
            l.transcript_mode = self.value::<String>("transcriptMode").filter(|m| m == "current" || m == "all");
        }
        if l.playback_rate.is_none() {
            l.playback_rate = self.number("playbackRate").filter(|r| (0.5..=3.0).contains(r));
        }
        l.follow_slides = l.follow_slides.or(flag("followSlides"));
        l.replay_ink = l.replay_ink || flag("replayAnnotations") == Some(true);
        l.live_strip_collapsed = l.live_strip_collapsed || flag("liveStripCollapsed") == Some(true);
    }
}

/// The file, and the server whose state the app uses now.
pub struct UiState {
    path: PathBuf,
    file: File,
    key: String,
}

impl UiState {
    pub fn load(path: PathBuf, key: &str) -> UiState {
        let file = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        UiState { path, file, key: key.to_string() }
    }

    pub fn get(&self) -> ServerState {
        self.file.servers.get(&self.key).cloned().unwrap_or_default()
    }

    pub fn layout(&self) -> &Layout {
        &self.file.layout
    }

    pub fn layout_mut(&mut self) -> &mut Layout {
        &mut self.file.layout
    }

    pub fn server(&mut self) -> &mut ServerState {
        self.file.servers.entry(self.key.clone()).or_default()
    }

    /// Written whole: a temporary file, then a rename.
    pub fn save(&self) {
        let Ok(bytes) = serde_json::to_vec_pretty(&self.file) else { return };
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_server_state_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("es-ui-state-{}", std::process::id()));
        let path = dir.join("ui-state.json");
        let mut state = UiState::load(path.clone(), LOCAL);
        state.server().course = Some(Some("os".into()));
        state.server().remember_slide("lec-1", 12, 0);
        state.save();
        let other = UiState::load(path.clone(), "https://study.example/");
        assert_eq!(other.get(), ServerState::default());
        let again = UiState::load(path, LOCAL);
        assert_eq!(again.get().course, Some(Some("os".into())));
        assert_eq!(again.get().slide("lec-1", 0), Some(12));
        assert_eq!(again.get().slide("lec-1", 1), None, "a new deck starts at its first slide");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_web_clients_settings_are_taken_over_once() {
        let dir = std::env::temp_dir().join(format!("es-ui-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ui_file, export) = (dir.join("ui-state.json"), dir.join("webview-export.json"));
        assert_eq!(import_webview(&ui_file, &export), None, "no file: nothing to do (and nothing written)");
        assert!(!ui_file.exists());

        // This app already remembers a zoom for this computer's server: it wins.
        let mut before = UiState::load(ui_file.clone(), LOCAL);
        before.server().zoom = Some(1.5);
        before.save();
        let items = serde_json::json!({
            "lastDoc": "\"lec-2\"", "recentDocs": "[\"lec-2\",\"lec-1\"]", "zoom": "2", "collapsed": "[\"course:os\"]",
            "providerChoice": "{\"provider\":\"codex\",\"model\":\"\",\"effort\":\"high\"}",
            "slide:lec-1": "7", "slideRev:lec-1": "2", "slide:lec-2": "\"x\"", "session:lec-1": "\"s-1\"", "deckSeen:lec-1": "2",
            "chatCollapsed": "true", "digestMode": "\"all\"", "annotColor": "\"green\"", "inkColor": "\"red\"",
            "inkWidth": "0.0055", "annotLayer": "false", "neighbors": "3", "memosToTutor": "false",
            "recordingSettings": "{\"model\":\"small\"}", "recordingConsent": "true", "transcriptMode": "\"all\"",
            "playbackRate": "1.5", "followSlides": "false", "replayAnnotations": "true", "lang": "\"en\"", "zoom-bad": "{"
        });
        let file = serde_json::json!({ "v": 1, "exports": {
            "local": { "origin": "http://127.0.0.1:5350", "items": items },
            "https://study.example": { "items": { "lastDoc": "\"r-1\"", "neighbors": "9" } },
            "not a url ::": { "items": { "lastDoc": "\"x\"" } }
        }});
        std::fs::write(&export, file.to_string()).unwrap();
        assert_eq!(import_webview(&ui_file, &export), Some(2));

        let ui = UiState::load(ui_file.clone(), LOCAL);
        let local = ui.get();
        assert_eq!((local.last_doc.as_deref(), local.recent.clone(), local.zoom), (Some("lec-2"), vec!["lec-2".to_string(), "lec-1".into()], Some(1.5)));
        assert_eq!(local.collapsed.iter().collect::<Vec<_>>(), ["course:os"]);
        assert_eq!(local.choice.as_ref().map(|c| (c.provider.as_str(), c.effort.as_str())), Some(("codex", "high")));
        assert_eq!((local.slide("lec-1", 2), local.slides.get("lec-2")), (Some(7), None));
        assert_eq!((local.chats.get("lec-1").map(String::as_str), local.deck_seen.get("lec-1")), (Some("s-1"), Some(&2)));
        let l = ui.layout();
        assert!(l.side_hidden && l.digest_all && l.pens.hidden && l.recording_consent && l.replay_ink);
        assert_eq!((l.pens.color, l.pens.ink_color, l.pens.ink_width), (es_api::AnnotationColor::Green, es_api::AnnotationColor::Red, 0.0055));
        assert_eq!((l.neighbors, l.memos_to_tutor, l.follow_slides, l.playback_rate), (Some(3), Some(false), Some(false), Some(1.5)));
        assert_eq!((l.transcript_mode.as_deref(), l.recording.clone()), (Some("all"), Some(serde_json::json!({ "model": "small" }))));
        let remote = UiState::load(ui_file.clone(), "https://study.example/").get();
        assert_eq!(remote.last_doc.as_deref(), Some("r-1"), "a remote server's items go to its own state");

        // Once: a later file (or the same) is not read again.
        std::fs::write(&export, serde_json::json!({ "v": 1, "exports": { "local": { "items": { "lastDoc": "\"z\"" } } } }).to_string()).unwrap();
        assert_eq!(import_webview(&ui_file, &export), None);
        assert_eq!(UiState::load(ui_file, LOCAL).get().last_doc.as_deref(), Some("lec-2"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_malformed_export_is_taken_as_nothing() {
        let dir = std::env::temp_dir().join(format!("es-ui-import-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ui_file, export) = (dir.join("ui-state.json"), dir.join("webview-export.json"));
        std::fs::write(&export, "{ not json").unwrap();
        assert_eq!(import_webview(&ui_file, &export), Some(0));
        assert_eq!(UiState::load(ui_file.clone(), LOCAL).get(), ServerState::default());
        assert_eq!(import_webview(&ui_file, &export), None, "and not tried again");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_slides_are_forgotten() {
        let mut s = ServerState::default();
        for i in 0..MAX_SLIDES + 3 {
            s.remember_slide(&format!("d{i}"), 1, 0);
        }
        s.remember_slide("d3", 2, 0);
        assert_eq!(s.slides.len(), MAX_SLIDES);
        assert!(!s.slides.contains_key("d0") && s.slides.contains_key("d3"));
    }
}
