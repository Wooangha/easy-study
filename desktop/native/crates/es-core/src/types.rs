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
    /// 'claude-code' | 'codex' | 'agy' | 'anthropic-api' | 'openai-api'.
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

// ---------------------------------------------------------------------------
// Slide annotations (DESIGN §25, §29): items drawn on slides, stored per slide, shared live over SSE. Every geometry is
// normalised 0..1 to the rendered slide image (origin top-left), 4 decimals.
// ---------------------------------------------------------------------------

/// A box on the slide image, normalised 0..1 (shared/types.ts RegionRect).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RegionRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A point on the slide image, normalised 0..1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImagePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationColor {
    Yellow,
    Green,
    Pink,
    Blue,
    Black,
    Red,
}

/// The colors of 형광펜, 텍스트 형광, shapes, text boxes and memos.
pub const ANNOTATION_COLORS: [AnnotationColor; 4] = [AnnotationColor::Yellow, AnnotationColor::Green, AnnotationColor::Pink, AnnotationColor::Blue];
/// The colors of 펜 ink.
pub const INK_COLORS: [AnnotationColor; 4] = [AnnotationColor::Black, AnnotationColor::Blue, AnnotationColor::Red, AnnotationColor::Green];

/// When an item was made on the recording clock (seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordedAt {
    pub rid: String,
    pub t: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextFont {
    Sans,
    Serif,
    Mono,
}

/// Where a memo links to (never a URL).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MemoLink {
    Slide {
        slide: u32,
    },
    Doc {
        #[serde(rename = "docId")]
        doc_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slide: Option<u32>,
    },
    Recording {
        rid: String,
        t: f64,
    },
}

/// One annotation of a slide (AnnotationItem): what every item has, and its kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationItem {
    /// `an-` + 12 hex, minted by the client.
    pub id: String,
    pub color: AnnotationColor,
    pub created_at: String,
    /// Always the server's clock.
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<RecordedAt>,
    #[serde(flatten)]
    pub kind: ItemKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ItemKind {
    /// 형광펜: one straight translucent band.
    Highlight { rect: RegionRect },
    /// 텍스트 형광: one rect per line fitted to the words, anchored to PDFium char indices [start, end).
    TextHighlight { rects: Vec<RegionRect>, chars: (u32, u32), engine: String, text: String },
    /// 사각형
    Rect { rect: RegionRect },
    /// 동그라미: the ellipse inscribed in `rect`.
    Ellipse { rect: RegionRect },
    /// 텍스트 상자: `rect.h` is the last laid-out height.
    Text {
        rect: RegionRect,
        text: String,
        /// Font size as a fraction of the slide height (SLIDE_PT_HEIGHT); None = DEFAULT_TEXT_SIZE_PT.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<TextFont>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bold: Option<bool>,
        /// Made with a click: as wide as its longest line.
        #[serde(default, rename = "autoWidth", skip_serializing_if = "Option::is_none")]
        auto_width: Option<bool>,
    },
    /// 스티커 메모
    Memo {
        at: ImagePoint,
        text: String,
        tags: Vec<String>,
        collapsed: bool,
        tutor: bool,
        links: Vec<MemoLink>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f64>,
    },
    /// 펜: one handwritten stroke; its points (es_core::ink) are relative to `rect`.
    Ink { rect: RegionRect, width: f64, pts: String },
}

impl ItemKind {
    /// The type's name on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            ItemKind::Highlight { .. } => "highlight",
            ItemKind::TextHighlight { .. } => "textHighlight",
            ItemKind::Rect { .. } => "rect",
            ItemKind::Ellipse { .. } => "ellipse",
            ItemKind::Text { .. } => "text",
            ItemKind::Memo { .. } => "memo",
            ItemKind::Ink { .. } => "ink",
        }
    }
}

/// Pen widths offered in the UI (가늘게 · 보통 · 굵게), fractions of the image height.
pub const INK_WIDTHS: [f64; 3] = [0.002, 0.0032, 0.0055];
pub const MIN_INK_WIDTH: f64 = 0.001;
pub const MAX_INK_WIDTH: f64 = 0.05;
pub const MAX_INK_STROKES: usize = 3000;
pub const SLIDE_PT_HEIGHT: f64 = 540.;
pub const MIN_TEXT_SIZE_PT: f64 = 4.;
pub const MAX_TEXT_SIZE_PT: f64 = 72.;
pub const DEFAULT_TEXT_SIZE_PT: f64 = 16.;
pub const DEFAULT_MEMO_TEXT_SIZE_PT: f64 = 12.;
pub const MAX_ANNOTATION_ITEMS: usize = 200;
pub const MAX_ANNOTATION_TEXT_CHARS: usize = 2000;
pub const MAX_SLIDE_ANNOTATION_BYTES: usize = 1024 * 1024;
pub const MAX_MEMO_TAGS: usize = 10;
pub const MAX_TAG_CHARS: usize = 30;
pub const MAX_MEMO_LINKS: usize = 8;
pub const MAX_TEXT_HIGHLIGHT_RECTS: usize = 200;
pub const MAX_ANNOTATION_OPS: usize = 100;
pub const MAX_HIDDEN_MARKERS: usize = 500;
/// 형광펜 band height (of the image) when no text line is under the drag's start.
pub const HIGHLIGHT_BAND_H: f64 = 0.028;
pub const ANNOTATION_CLIENT_HEADER: &str = "X-Annotation-Client";

/// Which question a 질문 표시 belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkerKey {
    pub session_id: String,
    pub message_id: String,
    pub attachment_id: String,
}

/// annotations/NNN.json and GET/PUT/PATCH …/annotations/:slide. An item of a kind this client does not know is
/// skipped when read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlideAnnotations {
    pub version: u32,
    pub slide: u32,
    /// 0 = no file yet; +1 per accepted write.
    pub rev: u32,
    pub updated_at: String,
    /// z-order = array order.
    #[serde(deserialize_with = "known_items")]
    pub items: Vec<AnnotationItem>,
    #[serde(default)]
    pub hidden_markers: Vec<MarkerKey>,
}

fn known_items<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<AnnotationItem>, D::Error> {
    let values = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(values.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// The fields an `update` changes (Patchable): a JSON object; `null` removes an optional field.
pub type ItemPatch = serde_json::Map<String, serde_json::Value>;

/// PATCH …/annotations/:slide ops, applied in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum AnnotationOp {
    Add { item: AnnotationItem },
    Update { id: String, patch: ItemPatch },
    Remove { id: String },
    HideMarker { key: MarkerKey },
    UnhideMarker { key: MarkerKey },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchSlideAnnotationsRequest {
    pub base_rev: u32,
    pub ops: Vec<AnnotationOp>,
}

/// 409 body of PUT/PATCH …/annotations/:slide: the document as stored now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlideAnnotationsConflict {
    pub error: String,
    pub current: SlideAnnotations,
}

/// A slide a new version dropped, with its 필기 (GET …/annotations/removed, the 빠진 슬라이드 archive).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedSlide {
    /// DocMeta.deck_rev of the deck the slide was in.
    pub rev: u32,
    /// Its 1-based number in that deck.
    pub slide: u32,
    pub removed_at: String,
    /// A thumbnail exists (removed_thumb_path).
    pub thumb: bool,
    pub items: Vec<AnnotationItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoSummary {
    pub id: String,
    pub slide: u32,
    pub color: AnnotationColor,
    pub text: String,
    pub tags: Vec<String>,
    pub tutor: bool,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<RecordedAt>,
    #[serde(default)]
    pub links: Vec<MemoLink>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SummarySlide {
    pub slide: u32,
    pub rev: u32,
    pub items: u32,
    pub memos: u32,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TagCount {
    pub tag: String,
    pub count: u32,
}

/// GET …/annotations: the per-lecture summary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnnotationSummary {
    pub version: u32,
    pub slides: Vec<SummarySlide>,
    pub memos: Vec<MemoSummary>,
    pub tags: Vec<TagCount>,
}

/// GET /api/annotations/tags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnnotationTagsResponse {
    pub tags: Vec<TagCount>,
}

/// A box on the slide image: [x, y, w, h].
pub type LayoutBox = [f64; 4];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutWord {
    pub r: LayoutBox,
    pub t: String,
    pub c: (u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineDir {
    H,
    V,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutLine {
    pub r: LayoutBox,
    pub dir: LineDir,
    pub words: Vec<LayoutWord>,
}

/// GET …/text-layout/:slide: word boxes of the page's text layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlideTextLayout {
    pub version: u32,
    pub engine: String,
    pub lines: Vec<LayoutLine>,
}

/// 404 body of GET …/text-layout/:slide.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextLayoutMissingResponse {
    pub error: String,
    pub pending: bool,
}

/// Events on GET …/annotations/events (SSE, `event: <type>`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AnnotationEvent {
    Slide {
        slide: u32,
        rev: u32,
        #[serde(rename = "updatedAt")]
        updated_at: String,
        ops: Vec<AnnotationOp>,
    },
    SlideReset {
        annotations: SlideAnnotations,
    },
    Summary,
    Qa {
        #[serde(rename = "sessionId")]
        session_id: String,
        #[serde(rename = "updatedAt")]
        updated_at: Option<String>,
    },
    Deck {
        rev: u32,
        kind: String,
        #[serde(rename = "oldToNew")]
        old_to_new: Vec<Option<u32>>,
    },
    Ping,
}

// ---------------------------------------------------------------------------
// Chat (DESIGN §5, §21, §23): sessions and their messages, the SSE turns, the notes, the attachments of a question.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    User,
    Assistant,
}

/// An answer is `Streaming` while its turn runs; one stopped there by a server that went away is stored `Aborted`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Complete,
    Streaming,
    Error,
    Aborted,
}

/// A question of the student, or the automatic turn that feeds the whole deck (`Prime`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    Question,
    Prime,
}

/// Why a turn was retried in a new provider conversation (ContextInfo.recovered_from).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    /// The provider lost the conversation (an expired CLI session, an unknown thread).
    ResumeInvalid,
    /// The conversation became too large.
    ContextOverflow,
}

/// What was fed to the LLM for a turn (on user messages), shown so the student knows what the model saw.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextInfo {
    /// This turn (re)started the provider conversation and fed the whole deck.
    pub primed: bool,
    /// Primed because the previous conversation hit its image budget.
    pub rollover: bool,
    /// Slides whose full-resolution image was attached.
    pub attached_slides: Vec<u32>,
    /// Slides whose image was not sent again (sent recently).
    pub reused_slides: Vec<u32>,
    /// Overview contact sheets attached (only when primed).
    pub overview_images: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovered_from: Option<Recovery>,
    /// A new conversation because the session's LLM was changed (PATCH …/sessions/:sid).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switched: bool,
    /// A new conversation because a new version of the deck replaced it (DESIGN §28).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deck_updated: bool,
    /// Attachments sent with the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<u32>,
    /// The student's memos given to the tutor (DESIGN §25 "학생의 메모").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memos: Option<u32>,
}

/// Where a message or a region attachment was when a new version of the deck dropped its slide (DESIGN §28).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedFrom {
    /// DocMeta.deck_rev of the deck the slide was in.
    pub rev: u32,
    /// Its 1-based number in that deck.
    pub slide: u32,
}

/// One message of a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub role: MessageRole,
    /// Markdown; the user's is the question ('' for a prime turn).
    pub text: String,
    /// The 1-based slide the question was about (the focused one when sent).
    pub slide: u32,
    /// A new version of the deck dropped the slide: `slide` is then the nearest kept one, and this where it really was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_from: Option<RemovedFrom>,
    pub kind: MessageKind,
    pub created_at: String,
    pub status: MessageStatus,
    /// Why an answer failed or stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// User messages: what the model was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextInfo>,
    /// User messages: the attachments of the question, as they were sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// Assistant messages: the LLM that answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// None = the CLI's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Assistant messages whose provider reported tokens: every model call of the turn, a retry included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
}

/// The LLM a session runs on: the provider, its model ('' = the provider's default) and the reasoning effort.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LlmChoice {
    pub provider: String,
    pub model: String,
    /// None = the CLI's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// A change of a session's LLM: the answers up to `after_message_id` (None = none yet) were `from`'s; from `at` on,
/// `to` answers, in a new provider conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmSwitch {
    pub at: String,
    pub after_message_id: Option<String>,
    pub from: LlmChoice,
    pub to: LlmChoice,
}

/// A chat session of a lecture without its messages (GET …/sessions).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub id: String,
    pub doc_id: String,
    pub title: String,
    /// The LLM it runs on now (see `switches`).
    pub provider: String,
    pub model: String,
    /// None = the CLI's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: u32,
    /// The provider conversation has been fed the deck.
    pub primed: bool,
    /// None until a turn reported tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<SessionUsage>,
    /// The subscription's limits as last reported in this session (subscription CLIs; dropped when the provider changes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<UsageLimits>,
    /// The changes of its LLM, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub switches: Vec<LlmSwitch>,
}

/// A session with its messages: GET/POST/PATCH …/sessions(/:sid), and the session of a turn's `done`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(flatten)]
    pub summary: SessionSummary,
    pub messages: Vec<ChatMessage>,
}

/// POST /api/docs/:docId/sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSessionRequest {
    pub provider: String,
    /// None or '' = the provider's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// One of ProviderInfo.efforts the model supports; None or '' = the CLI's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// None = "세션 09/30 11:36" in the request's language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// PATCH …/sessions/:sid: another LLM, checked like CreateSessionRequest. The next turn starts a new provider
/// conversation on it (the deck fed again, the latest Q&A recapped). 409 while the session answers; the unchanged
/// session when nothing differs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSessionRequest {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// POST …/sessions/:sid/messages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendMessageRequest {
    pub text: String,
    /// The focused slide (1-based).
    pub slide: u32,
    /// Also feed the N slides before and after it (0–3); None = the server's default (1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbors: Option<u32>,
    /// Ids of attachments of this lecture made beforehand (at most MAX_ATTACHMENTS).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// The student's memos on the focus window go to the tutor (설정 › 공부); None = true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memos: Option<bool>,
}

/// POST …/sessions/:sid/prime.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimeRequest {
    /// The slide the student is looking at (the first focus).
    pub slide: u32,
    /// As SendMessageRequest.neighbors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbors: Option<u32>,
}

/// Running token totals of a session (DESIGN §23).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUsage {
    /// Every turn: priming, questions, failed and aborted ones, automatic retries.
    pub total: TokenUsage,
    /// The priming turns alone (feeding the deck).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priming: Option<TokenUsage>,
}

/// One usage-limit window of a subscription (Claude's 5-hour and weekly limits, Codex's weekly one).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    /// The window's length: 300 = 5 hours, 10080 = a week.
    pub minutes: u32,
    /// How much of its allowance is used, in percent (can exceed 100).
    pub used_percent: f64,
    /// When it starts over (ISO), when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    /// A limit of one model family (e.g. 'Opus'), not the plan's general one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The window the report's `Warning` / `Reached` is about, when the provider names it (Claude).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub binding: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LimitStatus {
    Ok,
    /// Close to a limit.
    Warning,
    /// A limit is reached: requests are refused until it resets.
    Reached,
}

/// The subscription's usage limits as the provider reported them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageLimits {
    /// When they were reported (ISO).
    pub at: String,
    pub status: LimitStatus,
    /// Shortest window first.
    pub windows: Vec<LimitWindow>,
}

/// An event of a turn's stream (POST …/messages and …/prime, SSE `event: <type>`): `start`, then `delta` / `status` /
/// `usage` in any order, then `done` — or `error` when the turn broke after it started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StreamEvent {
    /// The stored user message and the answer's placeholder (`Streaming`).
    Start { user_message: Box<ChatMessage>, assistant_message: Box<ChatMessage> },
    /// Answer text to append.
    Delta { text: String },
    /// A passing progress line ("슬라이드 12 이미지를 읽는 중"); '' clears it (keep only the latest).
    Status { text: String },
    /// The turn's tokens so far (a running total over its model calls) and the subscription's limits, as far as the
    /// provider reported them; sent again whenever either changes.
    Usage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<UsageLimits>,
    },
    /// Last: the answer as stored (`Complete`, `Error` or `Aborted`, with its `error`), and the session with every
    /// message (a retry may have replaced the question's context).
    Done { assistant_message: Box<ChatMessage>, session: Box<Session> },
    /// Last, instead of `done`: the turn broke after it started; the answer may stay `Streaming` until the next turn.
    Error { message: String },
}

impl StreamEvent {
    /// The turn's last event: nothing follows it.
    pub fn is_last(&self) -> bool {
        matches!(self, StreamEvent::Done { .. } | StreamEvent::Error { .. })
    }
}

/// A question and its answer, in the notes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteEntry {
    pub session_id: String,
    pub session_title: String,
    /// The provider that answered (without an answer, the session's).
    pub provider: String,
    pub question: ChatMessage,
    pub answer: Option<ChatMessage>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlideNotes {
    pub slide: u32,
    /// Oldest session first, each in order.
    pub entries: Vec<NoteEntry>,
}

/// GET /api/docs/:docId/notes: every Q&A of a lecture, by slide (prime turns left out).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesResponse {
    pub doc_id: String,
    /// Only slides with an entry, ascending.
    pub slides: Vec<SlideNotes>,
    /// Absolute path of STUDY_NOTES.md (on the server's computer).
    pub markdown_path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentKind {
    /// A rectangle the student selected on a slide (POST …/regions).
    Region,
    /// An image the student pasted, dropped or picked (POST …/attachments).
    Image,
}

/// An attachment of a question (DESIGN §21): made first (the composer shows it), then named by id in
/// SendMessageRequest.attachments; the user message keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// `att-` + 16 hex.
    pub id: String,
    pub kind: AttachmentKind,
    /// Region: the slide and the selected rectangle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slide: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<RegionRect>,
    /// Image: the original file name, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Pixel size of the stored image.
    pub width: u32,
    pub height: u32,
    /// Region: the PDF's text inside the rectangle ('' when none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Region made from a 필기 (📎 첨부, DESIGN §25): a snapshot of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<AttachmentAnnotation>,
    /// Region whose slide a new version of the deck dropped (`slide` is then the nearest kept one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_from: Option<RemovedFrom>,
    /// Region: the student's 펜 strokes are drawn into the crop (DESIGN §29).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inked: bool,
    pub created_at: String,
}

/// Attachment.annotation: the 필기 a region was made from, as it was then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentAnnotation {
    /// `an-` + 12 hex; the item may be gone since.
    pub id: String,
    /// Its type on the wire (ItemKind::name): "memo", "text", "ink", …
    #[serde(rename = "type")]
    pub kind: String,
    /// A memo's or text box's text, or the highlighted words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// POST /api/docs/:docId/regions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRegionRequest {
    pub slide: u32,
    pub rect: RegionRect,
    /// Made from this 필기 of `slide` (400 when the slide has no such item).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_id: Option<String>,
    /// Draw the slide's 펜 strokes into the crop; None = true (false while the 필기 layer is hidden).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ink: Option<bool>,
}

/// 409 of a slide-numbered request (a turn, a region, an annotation write) made for another deck than the lecture's
/// (DECK_REV_HEADER): the lecture's deck now. Reload it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeckChangedResponse {
    pub error: String,
    pub deck_rev: u32,
}

/// The most attachments of one question.
pub const MAX_ATTACHMENTS: usize = 6;
/// The largest image upload (bytes).
pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Lecture recordings (DESIGN §22): recorded inside the app (live, transcribed a few seconds behind) or uploaded,
// transcribed locally with whisper.cpp, aligned to slides, used as tutor context and replayed in sync with slides
// (shared/types.ts, as server/recordings writes them).
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingSource {
    Live,
    Upload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingStatus {
    Recording,
    Paused,
    /// An upload whose audio is being extracted (ffmpeg).
    Converting,
    Ready,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TranscriptStatus {
    None,
    Queued,
    Running,
    Ready,
    Error,
}

/// The lecture language of a recording ('auto': whisper detects it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingLanguage {
    Ko,
    En,
    Auto,
}

impl RecordingLanguage {
    /// Its id on the wire: "ko", "en", "auto".
    pub fn id(self) -> &'static str {
        match self {
            RecordingLanguage::Ko => "ko",
            RecordingLanguage::En => "en",
            RecordingLanguage::Auto => "auto",
        }
    }
}

/// How the current slide assignment was produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlignmentKind {
    None,
    Timeline,
    Lexical,
    Llm,
}

/// RecordingInfo.playback: a same-origin URL of the audio once it can be played.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingPlayback {
    pub url: String,
    pub mime: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingInfo {
    /// is_recording_id.
    pub id: String,
    pub doc_id: String,
    pub title: String,
    pub source: RecordingSource,
    pub status: RecordingStatus,
    pub language: RecordingLanguage,
    /// Language 'auto': the language whisper detected once it did (e.g. "ko", "en").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_language: Option<String>,
    /// Whisper model id used (or to be used) for this recording.
    pub model: String,
    /// Live recordings: transcribe while recording (false = only after stop).
    pub live_transcribe: bool,
    pub created_at: String,
    /// Seconds of audio stored so far (live) or total (upload).
    pub duration_sec: f64,
    pub transcript_status: TranscriptStatus,
    /// Seconds of audio transcribed so far.
    pub transcribed_sec: f64,
    pub alignment: AlignmentKind,
    /// Segments with a manually set slide (markers) exist.
    pub has_manual_markers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Written as null until the audio can be played.
    pub playback: Option<RecordingPlayback>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    /// Stable, increasing within a recording.
    pub id: u64,
    /// Seconds from the start of the recording.
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// The slide this segment was said on (None: not about a slide, e.g. an announcement).
    pub slide: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingTranscript {
    pub recording_id: String,
    pub segments: Vec<TranscriptSegment>,
    /// The recording's manual markers (markers.json), so every device shows the stored list (DESIGN §28).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markers: Option<Vec<AlignmentMarker>>,
}

/// The student viewed `slide` from recording time `t` (seconds, recording clock) on (POST …/slides).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlideViewEvent {
    pub t: f64,
    pub slide: u32,
}

/// A manual correction: from recording time `t` on, the lecture is on `slide` (None: off-slide). A hard constraint for
/// the alignment (PUT …/markers).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AlignmentMarker {
    pub t: f64,
    pub slide: Option<u32>,
}

/// POST /api/docs/:docId/recordings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateLiveRecordingRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<RecordingLanguage>,
    /// Whisper model id; None = the recommended installed model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// None = true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_transcribe: Option<bool>,
}

/// AsrModelInfo.downloading: a download running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsrDownload {
    pub received_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsrModelInfo {
    pub id: String,
    pub label: String,
    pub size_bytes: u64,
    pub installed: bool,
    /// Present while a download runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloading: Option<AsrDownload>,
    /// Why the last download failed (absent while downloading, once installed, or before any failure).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The recommended default for this machine.
    pub recommended: bool,
}

/// What transcription runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AsrAcceleration {
    /// Apple Silicon builds.
    Metal,
    /// A GPU found through Vulkan (Windows x64 / Linux x64 builds, see AsrStatus.gpu).
    Vulkan,
    /// Otherwise, and after the GPU failed (see AsrStatus.gpu_error).
    Cpu,
}

/// AsrStatus.gpu: `integrated` = built-in graphics sharing the system memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsrGpu {
    pub name: String,
    pub integrated: bool,
}

/// GET /api/asr.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AsrStatus {
    /// whisper-cli found and runnable.
    pub engine_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_version: Option<String>,
    /// Why the engine is unavailable (in the server's language, actionable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub acceleration: AsrAcceleration,
    /// The GPU (present when acceleration is Vulkan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<AsrGpu>,
    /// A GPU was found but a run on it failed, so everything runs on the CPU until the server restarts: why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_error: Option<String>,
    /// ffmpeg found (needed for uploads only).
    pub ffmpeg_available: bool,
    pub models: Vec<AsrModelInfo>,
}

/// RecordingEvent::Realigned: the new slide of an existing segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideUpdate {
    pub id: u64,
    pub slide: Option<u32>,
}

/// Events on GET …/recordings/:rid/events (SSE, `event: <type>`, JSON data; `id:` = the segment id of a `segment`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum RecordingEvent {
    Status { recording: Box<RecordingInfo> },
    Segment { segment: TranscriptSegment },
    /// Slides of existing segments changed (re-alignment).
    Realigned { segments: Vec<SlideUpdate> },
    Ping,
}

/// shared/types.ts RECORDING_ID_RE (`^[a-z0-9][a-z0-9-]{0,80}$`).
pub fn is_recording_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=81).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// Live audio: PCM signed 16-bit little-endian, mono, at this rate (Hz).
pub const LIVE_SAMPLE_RATE: u32 = 16_000;
/// A live recording's speech is "the last minutes of the lecture" for the tutor only while its device sends audio (or a
/// pause / resume) at least this often (ms): a recording whose device is gone stops being injected.
pub const LIVE_SPEECH_IDLE_MS: u64 = 10 * 60 * 1000;
/// The largest uploaded recording (bytes).
pub const MAX_RECORDING_UPLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;
