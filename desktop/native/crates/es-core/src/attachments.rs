//! Attachments of a question (DESIGN §21; web/src/lib/attachments.ts and the pure parts of Attachments.tsx): a region
//! selected on a slide, or an image pasted, dropped or picked. Selection geometry (normalised to the slide image, the
//! same at every zoom level), what a drop / paste / pick contains, what an attachment is called, why one was refused,
//! and the composer's chips (a reducer). The texts are the app's (es_i18n): here only which one.

use crate::annotations::{clamp01, round_rect};
use crate::ink::{js_hypot, js_round};
use crate::memo_list::js_space;
use crate::menu::{MenuSide, PxSize};
use crate::types::{AnnotationItem, Attachment, AttachmentKind, CreateRegionRequest, ImagePoint, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS, RegionRect};

/// MAX_ATTACHMENT_BYTES in MB, as the refusals name it.
pub const MAX_ATTACHMENT_MB: usize = MAX_ATTACHMENT_BYTES / (1024 * 1024);
/// The formats named in refusals (format names, the same in every language).
pub const SUPPORTED_IMAGE_FORMATS: &str = "PNG, JPEG, WebP, GIF";

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

// ---------------------------------------------------------------------------
// Selection geometry
// ---------------------------------------------------------------------------

/// A mouse press becomes a selection once the pointer moved this far (a plain click keeps its meaning).
pub const DRAG_THRESHOLD_PX: f64 = 6.;
/// Touch: holding still this long starts a selection (moving before that scrolls).
pub const LONG_PRESS_MS: u64 = 350;
/// Touch: moving farther than this before the long press fires is a scroll, not a selection.
pub const LONG_PRESS_SLOP_PX: f64 = 8.;
/// A finished selection is at least this big on screen (a drag along one line of text still gets that line).
pub const MIN_REGION_PX: f64 = 12.;
/// A release that moved less than this both ways (a long press without dragging) selects nothing.
pub const MIN_DRAG_PX: f64 = 5.;
/// The region menu's height, for menu_placement.
pub const REGION_MENU_HEIGHT_PX: f64 = 40.;

/// A box in window px (a slide box at the current zoom and scroll).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClientBox {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// The whole box: where an image of the box's own shape is drawn.
pub const FULL_FRAME: RegionRect = RegionRect { x: 0., y: 0., w: 1., h: 1. };

/// Where an image of aspect `image_aspect` is drawn inside a box of aspect `box_aspect`, letterboxed (every slide box has
/// page 1's aspect; a page of another shape gets bands), as fractions of the box: the same at every zoom level.
/// Unknown, or within half a percent of the box's shape: the whole box.
pub fn image_frame(box_aspect: f64, image_aspect: Option<f64>) -> RegionRect {
    let Some(image_aspect) = image_aspect else { return FULL_FRAME };
    if image_aspect == 0. || box_aspect == 0. || !image_aspect.is_finite() || !box_aspect.is_finite() {
        return FULL_FRAME;
    }
    let ratio = image_aspect / box_aspect;
    if (ratio - 1.).abs() < 0.005 {
        return FULL_FRAME;
    }
    if ratio > 1. {
        let h = 1. / ratio;
        return RegionRect { x: 0., y: (1. - h) / 2., w: 1., h };
    }
    RegionRect { x: (1. - ratio) / 2., y: 0., w: ratio, h: 1. }
}

/// A pointer position (window px) as a point of the slide image drawn at `frame` in `b` (0..1 each way, clamped).
pub fn to_image_point(client_x: f64, client_y: f64, b: &ClientBox, frame: &RegionRect) -> ImagePoint {
    let fw = b.width * frame.w;
    let fh = b.height * frame.h;
    let positive = |n: f64| n > 0.;
    if !positive(fw) || !positive(fh) {
        return ImagePoint { x: 0., y: 0. };
    }
    ImagePoint { x: clamp01((client_x - (b.left + frame.x * b.width)) / fw), y: clamp01((client_y - (b.top + frame.y * b.height)) / fh) }
}

/// The on-screen size (px) of the image drawn at `frame` in `b`.
pub fn frame_pixels(b: &ClientBox, frame: &RegionRect) -> PxSize {
    PxSize { width: b.width * frame.w, height: b.height * frame.h }
}

/// The pointer moved at least `threshold` px from `a` (window px).
pub fn moved_beyond(a: (f64, f64), b: (f64, f64), threshold: f64) -> bool {
    js_hypot(&[b.0 - a.0, b.1 - a.1]) >= threshold
}

/// A release at `end` after a press at `start` (image points) is a drag: it moved MIN_DRAG_PX either way on screen
/// (`size` = the image's on-screen size). SlideViewer.tsx's releaseGesture.
pub fn drag_moved(start: ImagePoint, end: ImagePoint, size: PxSize) -> bool {
    (end.x - start.x).abs() * size.width >= MIN_DRAG_PX || (end.y - start.y).abs() * size.height >= MIN_DRAG_PX
}

/// The rectangle between two image points (any drag direction). With `min_px`, each side grows around its center to at
/// least that many screen px (`size` = the image's on-screen size), staying inside the image. Rounded (round_rect).
pub fn region_from_points(a: ImagePoint, b: ImagePoint, size: PxSize, min_px: f64) -> RegionRect {
    let grow = |lo: f64, hi: f64, px: f64| {
        let (lo, hi) = (clamp01(lo), clamp01(hi));
        let min = if px > 0. && min_px > 0. { (min_px / px).min(1.) } else { 0. };
        if hi - lo >= min {
            return (lo, hi - lo);
        }
        let start = (lo + hi) / 2. - min / 2.;
        (start.max(0.).min(1. - min), min)
    };
    let (x, w) = grow(a.x.min(b.x), a.x.max(b.x), size.width);
    let (y, h) = grow(a.y.min(b.y), a.y.max(b.y), size.height);
    round_rect(RegionRect { x, y, w, h })
}

/// A rectangle of the image drawn at `frame` as fractions of the whole box (where to draw it in the slide box).
pub fn rect_in_box(rect: &RegionRect, frame: &RegionRect) -> RegionRect {
    RegionRect { x: frame.x + rect.x * frame.w, y: frame.y + rect.y * frame.h, w: rect.w * frame.w, h: rect.h * frame.h }
}

/// A vertical extent in window px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Span {
    pub top: f64,
    pub bottom: f64,
}

/// Where a selection's floating menu goes: under it when the visible part of the viewer has room there, else over it,
/// else inside its bottom edge. The menu may hang over the slide's edge into the gap or the next slide.
pub fn menu_placement(selection: Span, visible: Span, menu_height_px: f64) -> MenuSide {
    let need = menu_height_px + 8.;
    if visible.bottom - selection.bottom >= need {
        MenuSide::Below
    } else if selection.top - visible.top >= need {
        MenuSide::Above
    } else {
        MenuSide::Inside
    }
}

// ---------------------------------------------------------------------------
// Files: what a drop / paste / pick contains
// ---------------------------------------------------------------------------

/// A file dropped, pasted or picked: its name and MIME type ('' when the system gives none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileLike<'a> {
    pub name: &'a str,
    pub mime: &'a str,
}

/// The images the server takes (its magic-byte check: PNG, JPEG, WebP, GIF; HEIC/HEIF/AVIF when it can decode them),
/// by extension. Anything else (BMP, TIFF, SVG, …) is refused here, before an upload that would only be refused there.
const IMAGE_TYPES_BY_EXT: [(&str, &str); 9] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("jfif", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("avif", "image/avif"),
];

const OTHER_IMAGE_TYPES: [&str; 3] = ["image/pjpeg", "image/heic-sequence", "image/heif-sequence"];

fn extension(name: &str) -> String {
    name.rfind('.').map_or_else(String::new, |dot| name[dot + 1..].to_lowercase())
}

fn type_by_extension(name: &str) -> Option<&'static str> {
    let ext = extension(name);
    IMAGE_TYPES_BY_EXT.iter().find(|(e, _)| *e == ext).map(|(_, t)| *t)
}

fn is_supported_image_type(mime: &str) -> bool {
    let mime = mime.to_lowercase();
    IMAGE_TYPES_BY_EXT.iter().any(|(_, t)| *t == mime) || OTHER_IMAGE_TYPES.contains(&mime.as_str())
}

pub fn is_pdf_like(f: &FileLike) -> bool {
    f.mime == "application/pdf" || extension(f.name) == "pdf"
}

/// An image the server can take: by its MIME type, or by its extension when it has none.
pub fn is_image_like(f: &FileLike) -> bool {
    if f.mime.starts_with("image/") {
        return is_supported_image_type(f.mime);
    }
    (f.mime.is_empty() || f.mime == "application/octet-stream") && type_by_extension(f.name).is_some()
}

/// The Content-Type to upload an image with (some systems give none, e.g. for HEIC).
pub fn image_content_type<'a>(f: &FileLike<'a>) -> &'a str {
    if f.mime.starts_with("image/") {
        return f.mime;
    }
    type_by_extension(f.name).unwrap_or("application/octet-stream")
}

/// Dropped / picked files split (their indices): PDFs become lectures, images attachments, the rest is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileClasses {
    pub pdfs: Vec<usize>,
    pub images: Vec<usize>,
    pub others: Vec<usize>,
}

pub fn classify_files(files: &[FileLike]) -> FileClasses {
    let mut out = FileClasses::default();
    for (i, f) in files.iter().enumerate() {
        if is_pdf_like(f) {
            out.pdfs.push(i);
        } else if is_image_like(f) {
            out.images.push(i);
        } else {
            out.others.push(i);
        }
    }
    out
}

/// What a drag carries, from the MIME types of its file items (names are known only on drop).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DragKinds {
    pub pdf: bool,
    pub image: bool,
    /// Items without a type during the drag, or of one that will be refused on drop.
    pub unknown: bool,
}

pub fn classify_drag_types(types: &[&str]) -> DragKinds {
    let mut kinds = DragKinds::default();
    for t in types {
        if *t == "application/pdf" {
            kinds.pdf = true;
        } else if is_supported_image_type(t) {
            kinds.image = true;
        } else {
            kinds.unknown = true;
        }
    }
    kinds
}

/// What a drop does (the files as indices).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropPlan {
    /// PDFs to upload as new lectures.
    pub pdfs: Vec<usize>,
    /// Images to attach to the next question of the open lecture.
    pub images: Vec<usize>,
    pub notices: Vec<DropNotice>,
}

/// What a drop tells the student.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropNotice {
    /// (info) 이미지는 강의를 연 뒤 놓으면 질문에 첨부돼요: images dropped where no lecture is open.
    ImageNeedsLecture,
    /// (error) The files that are neither, their names joined with ", ": chat.attachments.dropRefused(
    /// SUPPORTED_IMAGE_FORMATS, names) while a lecture is open, else pdfOnly(names).
    Refused { files: Vec<usize>, attach_open: bool },
}

impl DropNotice {
    /// Shown as an error (else as information).
    pub fn is_error(&self) -> bool {
        matches!(self, DropNotice::Refused { .. })
    }
}

/// What a drop does wherever it lands: PDFs become lectures; images are attached to the next question while a lecture
/// is open (`attach_open`) and explained otherwise; other files are refused with the formats that are taken.
pub fn plan_drop(files: &[FileLike], attach_open: bool) -> DropPlan {
    let FileClasses { pdfs, images, others } = classify_files(files);
    let mut notices = Vec::new();
    if !images.is_empty() && !attach_open {
        notices.push(DropNotice::ImageNeedsLecture);
    }
    if !others.is_empty() {
        notices.push(DropNotice::Refused { files: others, attach_open });
    }
    DropPlan { pdfs, images: if attach_open { images } else { Vec::new() }, notices }
}

/// The drop overlay's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayTitle {
    /// The caller's line about PDFs.
    Pdf,
    /// 이미지를 놓으면 질문에 첨부해요 (after the image icon).
    DropImage,
    /// 이미지는 강의를 연 뒤 놓으면 질문에 첨부돼요 (after the image icon).
    ImageNeedsLecture,
}

/// The drop overlay's second line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlaySub {
    /// 이미지를 놓으면 질문에 첨부해요 (PDF는 강의 목록에 추가만 해요) (after the image icon).
    DropImageWithPdf,
    /// 이미지는 질문에 첨부돼요.
    DropMaybeImage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropOverlay {
    pub title: OverlayTitle,
    pub sub: Option<OverlaySub>,
}

impl DropOverlay {
    /// The title starts with the image icon.
    pub fn title_icon(&self) -> bool {
        self.title != OverlayTitle::Pdf
    }

    /// The second line starts with the image icon.
    pub fn sub_icon(&self) -> bool {
        self.sub == Some(OverlaySub::DropImageWithPdf)
    }
}

/// The window-wide drop overlay; `attach_open` = a lecture is open, so images can be attached to a question.
pub fn drop_overlay(kinds: DragKinds, attach_open: bool) -> DropOverlay {
    if kinds.image && !kinds.pdf && !kinds.unknown {
        return DropOverlay { title: if attach_open { OverlayTitle::DropImage } else { OverlayTitle::ImageNeedsLecture }, sub: None };
    }
    // PDFs and images together: the images go with this lecture's question, so the new lecture is not opened.
    if kinds.image && attach_open {
        return DropOverlay { title: OverlayTitle::Pdf, sub: Some(OverlaySub::DropImageWithPdf) };
    }
    DropOverlay { title: OverlayTitle::Pdf, sub: (attach_open && kinds.unknown).then_some(OverlaySub::DropMaybeImage) }
}

/// A name systems give a pasted screenshot ('image.png', …): not worth showing.
pub fn is_generic_pasted_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let Some(ext) = name.get(..6).filter(|head| head.eq_ignore_ascii_case("image.")).map(|_| &name[6..]) else { return false };
    ["png", "jpg", "jpeg", "gif", "webp", "tif", "tiff", "bmp", "heic"].iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// The images (indices) a paste attaches. A paste that carries text (a slide program also puts a picture of the text
/// on the clipboard) stays a text paste.
pub fn clipboard_images(text: &str, files: &[FileLike]) -> Vec<usize> {
    if !js_trim(text).is_empty() {
        return Vec::new();
    }
    files.iter().enumerate().filter(|(_, f)| is_image_like(f)).map(|(i, _)| i).collect()
}

// ---------------------------------------------------------------------------
// Labels and messages
// ---------------------------------------------------------------------------

/// What a region is: a plain region, or a 필기's (its type on the wire, chat.attachments.kinds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionWhat<'a> {
    Region,
    Annotation(&'a str),
}

/// What an attachment is called on its chip and thumbnail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentLabel<'a> {
    /// "p.12 영역 (빠진 장 p.15)": a region whose slide a new version dropped (it now names the nearest kept slide).
    OnRemovedPage { slide: u32, what: RegionWhat<'a>, removed: u32 },
    /// "p.12 영역" / "p.12 메모".
    OnPage { slide: u32, what: RegionWhat<'a> },
    /// A 필기's region without a slide: its kind's name.
    Annotation(&'a str),
    /// 선택한 영역.
    SelectedRegion,
    /// The file name (trimmed).
    Name(&'a str),
    /// 붙여넣은 이미지 (a pasted screenshot's chip).
    PastedImage,
    /// 이미지.
    Image,
}

/// The longer description (tooltips, alt text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentTitle<'a> {
    /// regionTitle(where) or, made from a 필기, kindTitles[type](where); where = 슬라이드 N, or someSlide without one.
    Region { slide: Option<u32>, annotation: Option<&'a str> },
    /// 첨부한 이미지: name.
    ImageNamed(&'a str),
    /// 첨부한 이미지.
    Image,
}

fn region_label<'a>(slide: Option<u32>, annotation: Option<&'a str>, removed: Option<u32>) -> AttachmentLabel<'a> {
    let what = annotation.map_or(RegionWhat::Region, RegionWhat::Annotation);
    match (slide.filter(|&s| s > 0), removed, annotation) {
        (Some(slide), Some(removed), _) => AttachmentLabel::OnRemovedPage { slide, what, removed },
        (Some(slide), None, _) => AttachmentLabel::OnPage { slide, what },
        (None, _, Some(kind)) => AttachmentLabel::Annotation(kind),
        (None, _, None) => AttachmentLabel::SelectedRegion,
    }
}

fn image_label(name: Option<&str>) -> AttachmentLabel<'_> {
    match name.map(js_trim).filter(|n| !n.is_empty()) {
        Some(n) => AttachmentLabel::Name(n),
        None => AttachmentLabel::Image,
    }
}

fn image_title(name: Option<&str>) -> AttachmentTitle<'_> {
    match name.map(js_trim).filter(|n| !n.is_empty()) {
        Some(n) => AttachmentTitle::ImageNamed(n),
        None => AttachmentTitle::Image,
    }
}

pub fn attachment_label(a: &Attachment) -> AttachmentLabel<'_> {
    match a.kind {
        AttachmentKind::Region => region_label(a.slide, a.annotation.as_ref().map(|x| x.kind.as_str()), a.removed_from.map(|r| r.slide)),
        AttachmentKind::Image => image_label(a.name.as_deref()),
    }
}

pub fn attachment_title(a: &Attachment) -> AttachmentTitle<'_> {
    match a.kind {
        AttachmentKind::Region => {
            AttachmentTitle::Region { slide: a.slide.filter(|&s| s > 0), annotation: a.annotation.as_ref().map(|x| x.kind.as_str()) }
        }
        AttachmentKind::Image => image_title(a.name.as_deref()),
    }
}

/// Where a region can be shown on the slides (보기 › 슬라이드에서 보기, the flash when it is opened): its slide and
/// rect. None for an image, and for a region whose slide a new version dropped (its rect means nothing on the slide it
/// now names).
pub fn region_on_slide(a: &Attachment) -> Option<(u32, RegionRect)> {
    if a.kind != AttachmentKind::Region || a.removed_from.is_some() {
        return None;
    }
    Some((a.slide.filter(|&s| s > 0)?, a.rect?))
}

/// The question asked when only attachments were given (Enter on an empty composer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultQuestion {
    /// 이 부분 설명해줘 (also the region menu's prompt).
    ExplainRegion,
    /// 첨부한 이미지 설명해줘.
    ExplainImage,
}

pub fn default_question(kinds: &[AttachmentKind]) -> DefaultQuestion {
    if !kinds.is_empty() && kinds.iter().all(|k| *k == AttachmentKind::Region) { DefaultQuestion::ExplainRegion } else { DefaultQuestion::ExplainImage }
}

/// Why an upload or a region was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachError<'a> {
    /// The server's own message (in any language).
    Server(&'a str),
    /// 서버에 연결할 수 없어요.
    CannotConnect,
    /// 이미지가 너무 커요 (최대 MAX_ATTACHMENT_MB MB): a proxy's 413 says nothing better.
    TooLarge,
    /// 지원하지 않는 이미지 형식이에요 (SUPPORTED_IMAGE_FORMATS).
    Unsupported,
    /// 문서가 아직 준비되지 않았어요.
    DocNotReady,
    /// 문서를 찾을 수 없어요.
    DocNotFound,
    /// "HTTP 500".
    Http(u16),
}

/// A message the server wrote, not a fallback: "첨부 실패 (HTTP 413)", "HTTP 413 Payload Too Large", a proxy's status
/// text ("Request Entity Too Large") or its HTML error page are not.
fn from_server(message: &str) -> bool {
    let text = js_trim(message);
    if text.is_empty() || text.starts_with('<') || ends_with_http_status(text) || starts_with_http_status(text) {
        return false;
    }
    text.chars().any(|c| ('\u{ac00}'..='\u{d7a3}').contains(&c)) || !is_too_large_status_text(text)
}

fn three_digits(s: &str) -> bool {
    s.len() >= 3 && s.as_bytes()[..3].iter().all(u8::is_ascii_digit)
}

/// /\(HTTP \d{3}\)$/
fn ends_with_http_status(text: &str) -> bool {
    text.strip_suffix(')').and_then(|t| t.len().checked_sub(3).and_then(|i| t.get(i..).zip(t.get(..i)))).is_some_and(|(digits, head)| three_digits(digits) && head.ends_with("(HTTP "))
}

/// /^HTTP \d{3}\b/
fn starts_with_http_status(text: &str) -> bool {
    text.strip_prefix("HTTP ").is_some_and(|rest| three_digits(rest) && !rest.as_bytes().get(3).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_'))
}

/// /^(\d{3}\s+)?(payload|request entity|content) too large\.?$/i
fn is_too_large_status_text(text: &str) -> bool {
    let mut rest = text;
    if three_digits(rest) && rest[3..].starts_with(js_space) {
        rest = rest[3..].trim_start_matches(js_space);
    }
    fn strip<'a>(s: &'a str, word: &str) -> Option<&'a str> {
        s.get(..word.len()).filter(|head| head.eq_ignore_ascii_case(word)).map(|_| &s[word.len()..])
    }
    let Some(rest) = ["payload", "request entity", "content"].iter().find_map(|w| strip(rest, w)) else { return false };
    let Some(rest) = strip(rest, " too large") else { return false };
    rest.is_empty() || rest == "."
}

/// Why an upload or a region was refused, from the HTTP status (0: no connection) and the server's message.
pub fn attach_error(status: u16, server_message: &str) -> AttachError<'_> {
    let or = |fallback| if server_message.is_empty() { fallback } else { AttachError::Server(server_message) };
    match status {
        0 => or(AttachError::CannotConnect),
        // The server says why (the file's size, or its resolution); a proxy's own 413 page does not.
        413 if from_server(server_message) => AttachError::Server(server_message),
        413 => AttachError::TooLarge,
        415 => or(AttachError::Unsupported),
        409 => or(AttachError::DocNotReady),
        404 => or(AttachError::DocNotFound),
        _ => or(AttachError::Http(status)),
    }
}

// ---------------------------------------------------------------------------
// Composer chips
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipStatus {
    Uploading,
    Ready,
}

/// An attachment waiting in the composer for the next question. Its label and title come from chip_label / chip_title;
/// a picked image's preview until the server's copy exists is the app's, by key.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    /// Client-side key (the attachment's id is known only once the server made it).
    pub key: String,
    pub kind: AttachmentKind,
    /// An image's file name (None: it has none, or a pasted screenshot's generic one).
    pub name: Option<String>,
    /// Pasted rather than picked or dropped (without a name it is 붙여넣은 이미지).
    pub pasted: bool,
    pub slide: Option<u32>,
    pub rect: Option<RegionRect>,
    /// A region made from a 필기: the item's type (ItemKind::name).
    pub annotation: Option<String>,
    pub status: ChipStatus,
    /// 0..1 while an image uploads (a region has none).
    pub progress: f64,
    /// The server's copy, once it is there.
    pub attachment: Option<Attachment>,
    /// The 필기 items this chip stands for, so each counts as attached already (a region of several 펜 strokes stands
    /// for all of them).
    pub items: Vec<String>,
}

impl Chip {
    /// The chip of an image being uploaded (the `seq`-th chip of the app): a pasted screenshot's generic name is dropped.
    pub fn image(seq: u64, file_name: &str, pasted: bool) -> Self {
        let name = (!file_name.is_empty() && !(pasted && is_generic_pasted_name(file_name))).then(|| file_name.to_string());
        Chip {
            key: format!("img-{seq}"),
            kind: AttachmentKind::Image,
            name,
            pasted,
            slide: None,
            rect: None,
            annotation: None,
            status: ChipStatus::Uploading,
            progress: 0.,
            attachment: None,
            items: Vec::new(),
        }
    }

    /// The chip of a region being cropped: a plain one, or one made from `item` standing for `members` (its id alone
    /// when empty; several 펜 strokes share one region).
    pub fn region(seq: u64, slide: u32, rect: RegionRect, item: Option<&AnnotationItem>, members: Vec<String>) -> Self {
        let key = match item {
            Some(item) => format!("region-{seq}:{}", item.id),
            None => format!("region-{seq}"),
        };
        let items = match item {
            Some(item) if members.is_empty() => vec![item.id.clone()],
            Some(_) => members,
            None => Vec::new(),
        };
        Chip {
            key,
            kind: AttachmentKind::Region,
            name: None,
            pasted: false,
            slide: Some(slide),
            rect: Some(rect),
            annotation: item.map(|i| i.kind.name().to_string()),
            status: ChipStatus::Uploading,
            progress: 0.,
            attachment: None,
            items,
        }
    }

    /// Its attachment is there (it can be opened and sent).
    pub fn ready(&self) -> bool {
        self.status == ChipStatus::Ready && self.attachment.is_some()
    }
}

/// The chip's label: the server's copy's, except that an image the server keeps no name of keeps the chip's own.
pub fn chip_label(chip: &Chip) -> AttachmentLabel<'_> {
    let local = || match chip.name.as_deref() {
        Some(name) => AttachmentLabel::Name(name),
        None if chip.pasted => AttachmentLabel::PastedImage,
        None => AttachmentLabel::Image,
    };
    match &chip.attachment {
        Some(a) if a.kind == AttachmentKind::Image && a.name.as_deref().is_none_or(str::is_empty) => match local() {
            AttachmentLabel::Name(name) => image_label(Some(name)),
            other => other,
        },
        Some(a) => attachment_label(a),
        None if chip.kind == AttachmentKind::Image => local(),
        None => region_label(chip.slide, chip.annotation.as_deref(), None),
    }
}

pub fn chip_title(chip: &Chip) -> AttachmentTitle<'_> {
    match (&chip.attachment, chip.kind) {
        (Some(a), _) => attachment_title(a),
        (None, AttachmentKind::Image) => image_title(chip.name.as_deref()),
        (None, AttachmentKind::Region) => AttachmentTitle::Region { slide: chip.slide.filter(|&s| s > 0), annotation: chip.annotation.as_deref() },
    }
}

/// The chip button's tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipHint<'a> {
    /// openRegionTitle(title): a click shows it and where it is on its slide.
    OpenRegion(AttachmentTitle<'a>),
    /// openImageTitle(title).
    OpenImage(AttachmentTitle<'a>),
    /// 자르는 중.
    Cropping,
    /// "업로드 중 40%".
    Uploading { percent: i64 },
}

pub fn chip_hint(chip: &Chip) -> ChipHint<'_> {
    match (chip.ready(), chip.kind) {
        (true, AttachmentKind::Region) => ChipHint::OpenRegion(chip_title(chip)),
        (true, AttachmentKind::Image) => ChipHint::OpenImage(chip_title(chip)),
        (false, AttachmentKind::Region) => ChipHint::Cropping,
        (false, AttachmentKind::Image) => ChipHint::Uploading { percent: js_round(chip.progress * 100.) as i64 },
    }
}

/// The ring on a chip that is not ready: an image's upload fraction; None for a region (it has no progress: an
/// indeterminate ring).
pub fn chip_progress(chip: &Chip) -> Option<f64> {
    (chip.kind == AttachmentKind::Image).then_some(chip.progress)
}

/// The chips of the open document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChipState {
    /// The document the chips belong to (attachment ids are per document).
    pub doc_id: Option<String>,
    pub items: Vec<Chip>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChipAction {
    /// Another document: its chips go.
    Reset { doc_id: Option<String> },
    /// A chip, unless the composer is full or has its key.
    Add(Chip),
    Progress { key: String, fraction: f64 },
    /// The server's copy is there.
    Ready { key: String, attachment: Attachment },
    Remove { keys: Vec<String> },
    /// The chips of a question that was not accepted, back in front of those added meanwhile.
    Restore { doc_id: Option<String>, items: Vec<Chip> },
}

impl ChipState {
    /// Applies `action`; false when it changed nothing.
    pub fn apply(&mut self, action: ChipAction) -> bool {
        match action {
            ChipAction::Reset { doc_id } => {
                if self.doc_id == doc_id && self.items.is_empty() {
                    return false;
                }
                *self = ChipState { doc_id, items: Vec::new() };
            }
            ChipAction::Add(chip) => {
                if self.items.len() >= MAX_ATTACHMENTS || self.items.iter().any(|c| c.key == chip.key) {
                    return false;
                }
                self.items.push(chip);
            }
            ChipAction::Progress { key, fraction } => {
                let fraction = clamp01(fraction);
                let Some(chip) = self.items.iter_mut().find(|c| c.key == key) else { return false };
                if chip.status != ChipStatus::Uploading || chip.progress == fraction {
                    return false;
                }
                chip.progress = fraction;
            }
            ChipAction::Ready { key, attachment } => {
                let Some(chip) = self.items.iter_mut().find(|c| c.key == key) else { return false };
                chip.status = ChipStatus::Ready;
                chip.progress = 1.;
                chip.slide = attachment.slide.or(chip.slide);
                chip.rect = attachment.rect.or(chip.rect);
                chip.attachment = Some(attachment);
            }
            ChipAction::Remove { keys } => {
                let before = self.items.len();
                self.items.retain(|c| !keys.contains(&c.key));
                return self.items.len() != before;
            }
            ChipAction::Restore { doc_id, items } => {
                if doc_id != self.doc_id {
                    return false;
                }
                let mut back: Vec<Chip> = items.into_iter().filter(|c| !self.items.iter().any(|x| x.key == c.key)).collect();
                if back.is_empty() {
                    return false;
                }
                back.append(&mut self.items);
                back.truncate(MAX_ATTACHMENTS);
                self.items = back;
            }
        }
        true
    }
}

pub fn free_slots(items: &[Chip]) -> usize {
    MAX_ATTACHMENTS.saturating_sub(items.len())
}

/// The chip is the 📎 첨부 of this annotation item: it stands for the item, its region carries the item, or its key does
/// while it is cropped.
pub fn chip_of_item(chip: &Chip, item_id: &str) -> bool {
    chip.items.iter().any(|i| i == item_id)
        || chip.attachment.as_ref().and_then(|a| a.annotation.as_ref()).is_some_and(|x| x.id == item_id)
        || chip.key.strip_suffix(item_id).is_some_and(|head| head.ends_with(':'))
}

/// One chip of a 📎 of 필기: a region made from `item`, standing for `members` (`item` first).
#[derive(Clone, Debug, PartialEq)]
pub struct AttachUnit<'a> {
    pub item: &'a AnnotationItem,
    pub members: Vec<&'a AnnotationItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttachPlan<'a> {
    /// The chips to make, as many as there are free slots.
    pub take: Vec<AttachUnit<'a>>,
    /// Items left out for lack of room (one toast).
    pub refused: usize,
    /// Items skipped as attached already (one toast).
    pub attached: usize,
}

/// 📎 첨부 of several selected items at once (DESIGN §25, §29): the items not in the composer already, every 펜 stroke
/// among them together as one region (made from the first stroke: one slot), the other items one each, in z-order, as
/// many as there are free slots.
pub fn annotation_attach_plan<'a>(chips: &[Chip], items: &[&'a AnnotationItem]) -> AttachPlan<'a> {
    let fresh: Vec<&AnnotationItem> = items.iter().copied().filter(|item| !chips.iter().any(|c| chip_of_item(c, &item.id))).collect();
    let mut units: Vec<AttachUnit> = Vec::new();
    let mut strokes: Option<usize> = None;
    for item in &fresh {
        if item.kind.name() != "ink" {
            units.push(AttachUnit { item, members: vec![item] });
        } else if let Some(i) = strokes {
            units[i].members.push(item);
        } else {
            strokes = Some(units.len());
            units.push(AttachUnit { item, members: vec![item] });
        }
    }
    units.truncate(free_slots(chips));
    let taken: usize = units.iter().map(|u| u.members.len()).sum();
    AttachPlan { refused: fresh.len() - taken, attached: items.len() - fresh.len(), take: units }
}

/// The body of POST …/regions: the slide and rect, the 필기 it is made from, and `ink: false` when the student's 펜
/// strokes are not to be drawn into the crop (the 필기 layer hidden, a replay running). A region made from a stroke
/// always has them.
pub fn region_request(slide: u32, rect: RegionRect, item: Option<&AnnotationItem>, ink: bool) -> CreateRegionRequest {
    let stroke = item.is_some_and(|i| i.kind.name() == "ink");
    CreateRegionRequest { slide, rect, annotation_id: item.map(|i| i.id.clone()), ink: (!ink && !stroke).then_some(false) }
}

pub fn is_uploading(items: &[Chip]) -> bool {
    items.iter().any(|c| c.status == ChipStatus::Uploading)
}

/// The chips of a question that was not accepted, without those whose attachment the server no longer has.
pub fn without_attachments(chips: &[Chip], ids: &[String]) -> Vec<Chip> {
    chips.iter().filter(|c| !c.attachment.as_ref().is_some_and(|a| ids.contains(&a.id))).cloned().collect()
}

/// Why a question was not sent when some of its attachments are gone from the server (swept, deleted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MissingAttachments<'a> {
    /// 첨부(labels, joined with ", ")를 서버에서 찾을 수 없어서 …
    Labels(Vec<AttachmentLabel<'a>>),
    /// 첨부(N개)를 …: none of them is known here.
    Count(usize),
}

pub fn missing_attachments<'a>(attachments: &'a [Attachment], missing: &[String]) -> MissingAttachments<'a> {
    let labels: Vec<AttachmentLabel> = attachments.iter().filter(|a| missing.contains(&a.id)).map(attachment_label).collect();
    if labels.is_empty() { MissingAttachments::Count(missing.len()) } else { MissingAttachments::Labels(labels) }
}

/// The attachments sent with the next question.
pub fn ready_attachments(items: &[Chip]) -> Vec<&Attachment> {
    items.iter().filter(|c| c.status == ChipStatus::Ready).filter_map(|c| c.attachment.as_ref()).collect()
}
