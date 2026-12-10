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
