//! What the app remembers on this device about each server it was connected to (the web client kept it in the
//! browser's localStorage, which was per server too): the chosen course, the folded groups and sections, the lecture
//! open last and the slide each lecture was left at. `<data>/ui-state.json`, written a moment after a change.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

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
