//! The server's JSON, as shared/types.ts declares it. Fields the app does not know are ignored when reading (a newer
//! server); the contract test (tests/contract.rs) reads every fixture the server wrote (tests/contract/fixtures) and
//! writes it back, so a field the types miss — or name wrong — fails there. Optional fields are skipped when absent,
//! as the server leaves them out.

use serde::{Deserialize, Serialize};

/// GET /api/health `api` this app was written against (shared/types.ts API_VERSION): an older server cannot serve it.
pub const API_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub ok: bool,
    pub providers: Vec<ProviderInfo>,
    pub library_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<String>>,
}

impl HealthResponse {
    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.as_ref().is_some_and(|f| f.iter().any(|x| x == feature))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    /// 'claude-code' | 'codex' | 'anthropic-api' | 'openai-api'.
    pub id: String,
    pub label: String,
    /// 'cli' (a logged-in CLI, subscription) or 'api' (an API key).
    pub kind: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub models: Vec<ModelOption>,
    pub default_model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<EffortOption>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffortOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// GET /api/auth/status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatusResponse {
    pub auth_required: bool,
    pub authenticated: bool,
}

/// The body of an error answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// A lecture (GET /api/docs).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocMeta {
    pub id: String,
    pub title: String,
    pub file_name: String,
    pub page_count: u32,
    pub aspect_ratio: f64,
    /// 'processing' | 'ready' | 'error'.
    pub status: String,
    pub progress: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: String,
    pub course_id: Option<String>,
    /// 'none' | 'running' | 'ready' | 'error' | 'aborted'.
    pub digest_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck_rev: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_change: Option<DeckChange>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeckChange {
    pub rev: u32,
    pub at: String,
    /// 'apply' | 'undo'.
    pub kind: String,
    pub from_file_name: String,
    pub changed: Vec<u32>,
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
    pub undoable: bool,
}

/// POST /api/docs/:docId/versions/undo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoVersionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_rev: Option<u32>,
}

/// A slide of the new deck: the same as its old slide, changed, or new (no old counterpart).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SlideChangeKind {
    Same,
    Changed,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionPlanSlide {
    /// 1-based slide of the new deck.
    pub slide: u32,
    /// The 1-based old slide it continues; None for a new slide.
    pub from: Option<u32>,
    pub change: SlideChangeKind,
    /// The old slide was elsewhere in the order.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
}

/// What the student has on the removed slides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnRemoved {
    pub items: u32,
    pub memos: u32,
    pub questions: u32,
}

/// How the new deck's slides continue the old ones (NextVersionInfo.plan).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionPlan {
    /// DocMeta.deckRev the plan was made against; apply refuses (409) when the deck changed since.
    pub from_rev: u32,
    pub old_page_count: u32,
    pub new_page_count: u32,
    pub slides: Vec<VersionPlanSlide>,
    /// Old slides without a counterpart, ascending.
    pub removed: Vec<u32>,
    /// Fewer than half of the old slides found a counterpart: probably another lecture's PDF.
    pub unrelated: bool,
    pub on_removed: OnRemoved,
}

/// GET /api/docs/:docId/versions/next: the uploaded new version, while it is converted and until applied or dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextVersionInfo {
    /// 'processing' | 'ready' | 'error'.
    pub status: String,
    pub file_name: String,
    /// Slides rendered so far while 'processing'.
    pub progress: u32,
    /// 0 until the PDF is open.
    pub page_count: u32,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<VersionPlan>,
}

/// Tokens a provider reported (DESIGN §23).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    /// Every input token, the cached ones included.
    pub input: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    /// Every output token, reasoning included.
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
}

impl TokenUsage {
    pub fn total(&self) -> u64 {
        self.input + self.output
    }
}

/// A slide of the 정리본 (DESIGN §11).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DigestSlide {
    pub slide: u32,
    /// The slide's title as read from the image ('' when none).
    pub title: String,
    /// Markdown: the transcription (LaTeX math, tables, code), figure descriptions, then a "핵심:" takeaway.
    pub markdown: String,
    /// The model's answer for this slide could not be used (`markdown` holds a placeholder).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

/// GET /api/docs/:docId/digest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DigestInfo {
    pub doc_id: String,
    /// 'none' | 'running' | 'ready' | 'error' | 'aborted'.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Slides digested so far (well or not).
    pub done: u32,
    pub total: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Ascending by slide; partial while running.
    pub slides: Vec<DigestSlide>,
    /// The whole lecture's summary (written after every slide).
    pub summary: Option<String>,
    /// Absolute path of DIGEST.md (on the server's computer).
    pub markdown_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
}

/// POST /api/docs/:docId/digest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartDigestRequest {
    pub provider: String,
    /// None or '' = the provider's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Every slide again (otherwise only the missing and failed ones).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

/// POST /api/math (DESIGN §30).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MathRequest {
    pub items: Vec<MathRequestItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MathRequestItem {
    pub tex: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub display: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MathResponse {
    pub results: Vec<MathResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MathResult {
    Rendered(MathRendered),
    Error(ErrorBody),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MathRendered {
    pub svg: String,
    pub width_ex: f64,
    pub height_ex: f64,
    pub valign_ex: f64,
}

/// shared/types.ts MATH_MAX_ITEMS / MATH_MAX_TEX_CHARS.
pub const MATH_MAX_ITEMS: usize = 200;
pub const MATH_MAX_TEX_CHARS: usize = 10_000;

// --- the library's organisation (DESIGN §18) ----------------------------------------------------------------------

/// A course ("과목"): an ordered folder of lectures (GET /api/courses).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    pub id: String,
    pub title: String,
    pub created_at: String,
    /// Lecture order: the lectures in no unit first, then each unit's lectures in unit order.
    pub doc_ids: Vec<String>,
    /// Its units (섹션), in display order; empty = a plain list.
    pub units: Vec<CourseUnit>,
}

/// A unit (섹션) of a course: a named, collapsible section of its lecture list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CourseUnit {
    pub id: String,
    pub title: String,
    pub doc_ids: Vec<String>,
}

/// A group of courses (and of groups), e.g. a semester.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CourseGroup {
    pub id: String,
    pub title: String,
    pub created_at: String,
    /// Courses and groups in this group, in display order.
    pub items: Vec<LayoutItem>,
}

/// One entry of the library order (the top level or a group's items).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "camelCase")]
pub enum LayoutItem {
    Group(String),
    Course(String),
}

impl LayoutItem {
    pub fn id(&self) -> &str {
        match self {
            LayoutItem::Group(id) | LayoutItem::Course(id) => id,
        }
    }
}

/// GET /api/layout — normalised: every existing course and every group appears exactly once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryLayout {
    /// Every group, nested ones too, in display order (a group before what it holds).
    pub groups: Vec<CourseGroup>,
    /// Top-level order of groups and ungrouped courses.
    pub order: Vec<LayoutItem>,
}

/// PUT /api/layout — the full arrangement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PutLayoutRequest {
    pub groups: Vec<PutLayoutGroup>,
    pub order: Vec<LayoutItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutLayoutGroup {
    pub id: String,
    pub items: Vec<LayoutItem>,
}

/// POST /api/courses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCourseRequest {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
}

/// POST /api/groups.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGroupRequest {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub course_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

/// PATCH /api/docs/:id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameDocRequest {
    pub title: String,
}

/// PATCH /api/groups/:id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateGroupRequest {
    pub title: String,
}

/// PATCH /api/courses/:id — every field optional; `base*` make the server refuse (409) a change made from stale data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCourseRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_doc_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Vec<CourseUnit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_units: Option<Vec<CourseUnit>>,
}
