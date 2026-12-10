//! Attachments of a question (es_core::attachments): the cases of web/tests/attachments.test.ts (selection geometry,
//! what a drop / paste / pick contains, labels and messages, the composer's chips) and of the 📎 첨부 of 필기
//! (web/src/lib/attachments.ts annotationAttachPlan, regionRequest). The attachment API is es_api's.

use es_core::attachments::{
    AttachError, AttachmentLabel, AttachmentTitle, Chip, ChipAction, ChipHint, ChipState, ChipStatus, ClientBox, DefaultQuestion, DragKinds, DropNotice,
    DropOverlay, FULL_FRAME, FileLike, MAX_ATTACHMENT_MB, MIN_REGION_PX, MissingAttachments, OverlaySub, OverlayTitle, RegionWhat, Span,
    annotation_attach_plan, attach_error, attachment_label, attachment_title, chip_hint, chip_label, chip_of_item, chip_progress, chip_title,
    classify_drag_types, classify_files, clipboard_images, default_question, drag_moved, drop_overlay, frame_pixels, free_slots, image_content_type,
    image_frame, is_generic_pasted_name, is_uploading, menu_placement, missing_attachments, moved_beyond, plan_drop, ready_attachments, rect_in_box,
    region_from_points, region_on_slide, region_request, to_image_point, without_attachments,
};
use es_core::chat::{ContextChip, describe_context};
use es_core::ink::js_round;
use es_core::menu::{MenuSide, PxSize};
use es_core::types::{
    AnnotationColor, AnnotationItem, Attachment, AttachmentAnnotation, AttachmentKind, ContextInfo, CreateRegionRequest, ImagePoint, ItemKind, MAX_ATTACHMENTS,
    RegionRect, RemovedFrom,
};

fn rect(x: f64, y: f64, w: f64, h: f64) -> RegionRect {
    RegionRect { x, y, w, h }
}

/// Drag on a slide box from `from` to `to` (fractions of the image), as the viewer does.
fn drag(b: &ClientBox, frame: &RegionRect, from: (f64, f64), to: (f64, f64), min_px: f64) -> RegionRect {
    let client = |(fx, fy): (f64, f64)| (b.left + (frame.x + fx * frame.w) * b.width, b.top + (frame.y + fy * frame.h) * b.height);
    let (x0, y0) = client(from);
    let (x1, y1) = client(to);
    region_from_points(to_image_point(x0, y0, b, frame), to_image_point(x1, y1, b, frame), frame_pixels(b, frame), min_px)
}

/// The same 16:9 slide at "맞춤" in a narrow pane, zoomed out to 50 %, and zoomed in to 300 % (scrolled far).
const BOXES: [ClientBox; 3] = [
    ClientBox { left: 100., top: 50., width: 800., height: 450. },
    ClientBox { left: 300., top: 120., width: 400., height: 225. },
    ClientBox { left: -900., top: -2600., width: 2400., height: 1350. },
];

// ---------------------------------------------------------------------------
// Selection geometry
// ---------------------------------------------------------------------------

#[test]
fn the_rectangle_is_normalised_the_same_selection_at_every_zoom_level_gives_the_same_rect() {
    let rects: Vec<RegionRect> = BOXES.iter().map(|b| drag(b, &FULL_FRAME, (0.25, 0.3), (0.6, 0.72), MIN_REGION_PX)).collect();
    assert_eq!(rects[0], rect(0.25, 0.3, 0.35, 0.42));
    for r in &rects {
        assert_eq!(*r, rects[0]);
    }
}

#[test]
fn any_drag_direction_gives_the_same_rectangle() {
    let b = &BOXES[0];
    let down = drag(b, &FULL_FRAME, (0.1, 0.2), (0.5, 0.6), MIN_REGION_PX);
    assert_eq!(drag(b, &FULL_FRAME, (0.5, 0.6), (0.1, 0.2), MIN_REGION_PX), down);
    assert_eq!(drag(b, &FULL_FRAME, (0.1, 0.6), (0.5, 0.2), MIN_REGION_PX), down);
}

#[test]
fn a_drag_past_the_edge_of_the_slide_stops_at_the_edge() {
    let b = &BOXES[0];
    let a = to_image_point(b.left + 400., b.top + 200., b, &FULL_FRAME);
    let c = to_image_point(b.left + b.width + 300., b.top - 80., b, &FULL_FRAME);
    assert_eq!(c, ImagePoint { x: 1., y: 0. });
    let r = region_from_points(a, c, frame_pixels(b, &FULL_FRAME), 0.);
    assert_eq!(r.x + r.w, 1.);
    assert_eq!(r.y, 0.);
}

#[test]
fn a_page_shaped_unlike_page_1_is_letterboxed_the_rect_is_relative_to_the_image_not_the_box() {
    // A 4:3 page in a 16:9 box: bands left and right.
    let frame = image_frame(16. / 9., Some(4. / 3.));
    assert_eq!((frame.y, frame.h), (0., 1.));
    assert!((frame.w - 0.75).abs() < 1e-9);
    assert!((frame.x - 0.125).abs() < 1e-9);
    for b in &BOXES {
        assert_eq!(drag(b, &frame, (0., 0.), (1., 1.), 0.), rect(0., 0., 1., 1.));
    }
    // A press on the band left of the image lands on the image's left edge.
    assert_eq!(to_image_point(BOXES[0].left + 10., BOXES[0].top + 100., &BOXES[0], &frame).x, 0.);
    // A wide page in a 4:3 box: bands above and below.
    let wide = image_frame(4. / 3., Some(16. / 9.));
    assert_eq!(wide.x, 0.);
    assert!((wide.h - 0.75).abs() < 1e-9);
    // Where to draw a rect inside the box.
    assert_eq!(rect_in_box(&rect(0., 0., 1., 1.), &frame), frame);
}

#[test]
fn the_image_frame_ignores_tiny_differences_and_unknown_sizes() {
    assert_eq!(image_frame(16. / 9., None), FULL_FRAME);
    assert_eq!(image_frame(16. / 9., Some(1600. / 901.)), FULL_FRAME, "rounding of the rendered PNG");
    assert_eq!(image_frame(0., Some(1.5)), FULL_FRAME);
    assert_eq!(image_frame(1.5, Some(f64::NAN)), FULL_FRAME);
}

#[test]
fn a_thin_drag_grows_to_a_minimum_size_on_screen_centered_inside_the_image() {
    let b = &BOXES[0]; // 800 × 450
    let r = drag(b, &FULL_FRAME, (0.2, 0.5), (0.7, 0.5), MIN_REGION_PX);
    assert_eq!(r.w, 0.5);
    assert!((r.h * 450. - MIN_REGION_PX).abs() < 0.1, "height {}px", r.h * 450.);
    assert!((r.y + r.h / 2. - 0.5).abs() < 1e-3);
    // At the bottom edge it grows upwards instead of leaving the image.
    let edge = drag(b, &FULL_FRAME, (0.2, 1.), (0.7, 1.), MIN_REGION_PX);
    assert!(edge.y + edge.h <= 1.);
    assert!(edge.h * 450. >= MIN_REGION_PX - 0.1);
    // Zoomed in, the same minimum is fewer percent of the slide.
    let zoomed = drag(&BOXES[2], &FULL_FRAME, (0.2, 0.5), (0.7, 0.5), MIN_REGION_PX);
    assert!(zoomed.h < r.h);
}

#[test]
fn rounded_rects_never_leave_the_image_and_never_collapse() {
    // The web test's generator, in doubles as JavaScript computes it.
    let mut seed = 7.0_f64;
    let mut rand = || {
        seed = (seed * 1_103_515_245. + 12_345.) % 2_147_483_648.;
        seed / 2_147_483_648.
    };
    for _ in 0..2000 {
        let x = rand();
        let y = rand();
        let w = rand() * (1. - x);
        let h = rand() * (1. - y);
        let r = es_core::annotations::round_rect(rect(x, y, w, h));
        assert!(r.x >= 0. && r.y >= 0., "{r:?}");
        assert!(r.w > 0. && r.h > 0., "{r:?}");
        assert!(r.x + r.w <= 1. && r.y + r.h <= 1., "{r:?}");
        for v in [r.x, r.y, r.w, r.h] {
            assert_eq!(js_round(v * 1e4) / 1e4, v);
        }
    }
    assert_eq!(es_core::annotations::round_rect(rect(1., 1., 0., 0.)), rect(0.9999, 0.9999, 0.0001, 0.0001));
    assert_eq!(es_core::annotations::round_rect(rect(0.7, 0., 0.30000001, 1.)), rect(0.7, 0., 0.3, 1.));
}

#[test]
fn drag_threshold_and_the_menu_placement() {
    assert!(!moved_beyond((10., 10.), (14., 13.), 6.), "5 px: still a click");
    assert!(moved_beyond((10., 10.), (16., 10.), 6.));
    // The viewer shows 100..900 (window px); the selection's top and bottom.
    let view = Span { top: 100., bottom: 900. };
    let place = |top: f64, bottom: f64| menu_placement(Span { top, bottom }, view, 40.);
    assert_eq!(place(200., 400.), MenuSide::Below);
    assert_eq!(place(300., 880.), MenuSide::Above);
    assert_eq!(place(120., 880.), MenuSide::Inside, "only when the viewer has no room at all");
    // Zoomed out to 50 %: a selection filling most of a small slide gets its menu below the slide.
    assert_eq!(place(445., 580.), MenuSide::Below);
    // Zoomed in: the selection reaches the bottom of the viewer, the room is above it.
    assert_eq!(place(500., 1400.), MenuSide::Above);
    assert_eq!(place(852., 860.), MenuSide::Above, "needs the menu height + 8 px");
    assert_eq!(place(200., 852.), MenuSide::Below);
    // A long press released without dragging selects nothing (MIN_DRAG_PX either way on screen).
    let size = PxSize { width: 800., height: 450. };
    let p = |x: f64, y: f64| ImagePoint { x, y };
    assert!(!drag_moved(p(0.5, 0.5), p(0.505, 0.505), size));
    assert!(drag_moved(p(0.5, 0.5), p(0.5, 0.52), size));
}

// ---------------------------------------------------------------------------
// What a drop, a paste or a pick contains
// ---------------------------------------------------------------------------

fn f<'a>(name: &'a str, mime: &'a str) -> FileLike<'a> {
    FileLike { name, mime }
}

fn names<'a>(files: &[FileLike<'a>], indices: &[usize]) -> Vec<&'a str> {
    indices.iter().map(|&i| files[i].name).collect()
}

#[test]
fn pdfs_become_documents_images_attachments_the_rest_is_refused() {
    let files = [
        f("lec3.pdf", "application/pdf"),
        f("Lec4.PDF", ""),
        f("shot.png", "image/png"),
        f("photo.HEIC", ""), // Chrome on macOS leaves the type empty
        f("scan.jpeg", "application/octet-stream"),
        f("logo.svg", "image/svg+xml"),
        f("notes.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        f("README", ""),
        // The server takes PNG, JPEG, WebP, GIF (and HEIC/AVIF when it can): these would only be refused there.
        f("scan.bmp", "image/bmp"),
        f("fax.tiff", "image/tiff"),
        f("old.TIF", ""),
        f("icon.ico", "image/vnd.microsoft.icon"),
        f("anim.gif", "image/gif"),
        f("pic.webp", "image/webp"),
        f("pic.avif", "image/avif"),
    ];
    let c = classify_files(&files);
    assert_eq!(names(&files, &c.pdfs), ["lec3.pdf", "Lec4.PDF"]);
    assert_eq!(names(&files, &c.images), ["shot.png", "photo.HEIC", "scan.jpeg", "anim.gif", "pic.webp", "pic.avif"]);
    assert_eq!(names(&files, &c.others), ["logo.svg", "notes.docx", "README", "scan.bmp", "fax.tiff", "old.TIF", "icon.ico"]);
}

#[test]
fn a_drop_pdfs_become_lectures_images_go_to_the_open_lectures_question_the_rest_is_explained() {
    let files = [f("lec5.pdf", "application/pdf"), f("board.jpg", "image/jpeg"), f("scan.bmp", "image/bmp")];
    let open = plan_drop(&files, true);
    assert_eq!(names(&files, &open.pdfs), ["lec5.pdf"]);
    assert_eq!(names(&files, &open.images), ["board.jpg"]);
    assert_eq!(open.notices, [DropNotice::Refused { files: vec![2], attach_open: true }]);
    assert!(open.notices[0].is_error());
    // In the library (no lecture open, e.g. onto its drop zone): the image is explained, not called "not a PDF".
    let library = plan_drop(&files, false);
    assert_eq!(names(&files, &library.pdfs), ["lec5.pdf"]);
    assert!(library.images.is_empty());
    assert_eq!(library.notices, [DropNotice::ImageNeedsLecture, DropNotice::Refused { files: vec![2], attach_open: false }]);
    assert!(!library.notices[0].is_error());
    assert!(plan_drop(&[f("a.pdf", "application/pdf")], true).notices.is_empty());
}

#[test]
fn the_upload_content_type_comes_from_the_file_or_its_extension() {
    assert_eq!(image_content_type(&f("a.png", "image/png")), "image/png");
    assert_eq!(image_content_type(&f("a.HEIC", "")), "image/heic");
    assert_eq!(image_content_type(&f("a.jpg", "application/octet-stream")), "image/jpeg");
    assert_eq!(image_content_type(&f("blob", "")), "application/octet-stream");
}

#[test]
fn during_a_drag_only_the_mime_types_are_known() {
    let kinds = |pdf, image, unknown| DragKinds { pdf, image, unknown };
    assert_eq!(classify_drag_types(&["application/pdf"]), kinds(true, false, false));
    assert_eq!(classify_drag_types(&["image/png", "image/jpeg"]), kinds(false, true, false));
    assert_eq!(classify_drag_types(&["image/png", ""]), kinds(false, true, true));
    assert_eq!(classify_drag_types(&[]), kinds(false, false, false));
    // Types the server refuses are not announced as attachable.
    assert_eq!(classify_drag_types(&["image/bmp"]), kinds(false, false, true));
    assert_eq!(classify_drag_types(&["image/tiff", "image/svg+xml"]), kinds(false, false, true));
}

#[test]
fn the_drop_overlay_says_what_happens_to_pdfs_and_to_images() {
    let overlay = |types: &[&str], open: bool| drop_overlay(classify_drag_types(types), open);
    let pdf = DropOverlay { title: OverlayTitle::Pdf, sub: None };
    assert_eq!(overlay(&["application/pdf"], true), pdf);
    // The image line is marked for the image icon (the text itself has no emoji).
    let image = overlay(&["image/png"], true);
    assert_eq!(image, DropOverlay { title: OverlayTitle::DropImage, sub: None });
    assert!(image.title_icon() && !image.sub_icon());
    assert_eq!(overlay(&["image/png"], false), DropOverlay { title: OverlayTitle::ImageNeedsLecture, sub: None });
    let both = overlay(&["application/pdf", "image/png"], true);
    assert_eq!(both, DropOverlay { title: OverlayTitle::Pdf, sub: Some(OverlaySub::DropImageWithPdf) });
    assert!(!both.title_icon() && both.sub_icon());
    assert_eq!(overlay(&[""], true), DropOverlay { title: OverlayTitle::Pdf, sub: Some(OverlaySub::DropMaybeImage) });
    assert_eq!(overlay(&[""], false), pdf);
}

#[test]
fn a_paste_with_text_stays_a_text_paste_a_screenshot_is_attached() {
    let shot = f("image.png", "image/png");
    assert_eq!(clipboard_images("", &[shot]), [0]);
    assert_eq!(clipboard_images("  ", &[shot, f("x.pdf", "application/pdf")]), [0]);
    // Slide programs and word processors put a picture of the copied text next to the text.
    assert!(clipboard_images("Lemma 3.2", &[shot]).is_empty());
    assert!(clipboard_images("", &[]).is_empty());
    assert!(is_generic_pasted_name("image.png"));
    assert!(is_generic_pasted_name("Image.JPEG"));
    assert!(is_generic_pasted_name(""));
    assert!(!is_generic_pasted_name("graph.png"));
}

// ---------------------------------------------------------------------------
// Labels and messages
// ---------------------------------------------------------------------------

fn att(id: &str) -> Attachment {
    Attachment {
        id: id.into(),
        kind: AttachmentKind::Image,
        slide: None,
        rect: None,
        name: None,
        width: 800,
        height: 600,
        text: None,
        annotation: None,
        removed_from: None,
        inked: false,
        created_at: "2026-09-26T00:00:00.000Z".into(),
    }
}

fn region_att(id: &str, slide: u32) -> Attachment {
    Attachment { kind: AttachmentKind::Region, slide: Some(slide), rect: Some(rect(0.1, 0.2, 0.3, 0.4)), ..att(id) }
}

fn named(id: &str, name: &str) -> Attachment {
    Attachment { name: Some(name.into()), ..att(id) }
}

#[test]
fn chip_thumbnail_labels() {
    assert_eq!(attachment_label(&region_att("a", 12)), AttachmentLabel::OnPage { slide: 12, what: RegionWhat::Region });
    assert_eq!(attachment_label(&named("a", "graph.png")), AttachmentLabel::Name("graph.png"));
    assert_eq!(attachment_label(&att("a")), AttachmentLabel::Image);
    assert_eq!(attachment_label(&named("a", "  ")), AttachmentLabel::Image);
    assert_eq!(attachment_title(&region_att("a", 12)), AttachmentTitle::Region { slide: Some(12), annotation: None });
    assert_eq!(attachment_title(&named("a", " a.png ")), AttachmentTitle::ImageNamed("a.png"));
    // A 필기's region, one without a slide, one whose slide a new version dropped.
    let memo = Attachment { annotation: Some(AttachmentAnnotation { id: "an-1".into(), kind: "memo".into(), text: None }), ..region_att("m", 3) };
    assert_eq!(attachment_label(&memo), AttachmentLabel::OnPage { slide: 3, what: RegionWhat::Annotation("memo") });
    assert_eq!(attachment_title(&memo), AttachmentTitle::Region { slide: Some(3), annotation: Some("memo") });
    assert_eq!(attachment_label(&Attachment { slide: None, ..memo.clone() }), AttachmentLabel::Annotation("memo"));
    assert_eq!(attachment_label(&Attachment { slide: None, ..region_att("r", 1) }), AttachmentLabel::SelectedRegion);
    let moved = Attachment { removed_from: Some(RemovedFrom { rev: 1, slide: 15 }), ..region_att("x", 12) };
    assert_eq!(attachment_label(&moved), AttachmentLabel::OnRemovedPage { slide: 12, what: RegionWhat::Region, removed: 15 });
    assert_eq!(region_on_slide(&moved), None, "its rect means nothing on the slide it now names");
    assert_eq!(region_on_slide(&region_att("r", 3)), Some((3, rect(0.1, 0.2, 0.3, 0.4))));
    assert_eq!(region_on_slide(&att("i")), None);
}

#[test]
fn enter_with_only_attachments_asks_about_them() {
    use AttachmentKind::*;
    assert_eq!(default_question(&[Region, Region]), DefaultQuestion::ExplainRegion);
    assert_eq!(default_question(&[Region, Image]), DefaultQuestion::ExplainImage);
    assert_eq!(default_question(&[Image]), DefaultQuestion::ExplainImage);
}

#[test]
fn refusals_are_explained() {
    assert_eq!(attach_error(413, "Payload Too Large"), AttachError::TooLarge);
    assert_eq!(attach_error(413, "첨부 실패 (HTTP 413)"), AttachError::TooLarge, "a proxy's 413");
    // The server says why: too many pixels is not "damaged", nor "over 10 MB".
    let pixels = "이미지 해상도가 너무 커서 처리할 수 없습니다. 스크린샷이나 더 작은 이미지로 올려 주세요";
    assert_eq!(attach_error(413, pixels), AttachError::Server(pixels));
    assert_eq!(attach_error(413, "이미지가 너무 큽니다 (최대 10 MB)"), AttachError::Server("이미지가 너무 큽니다 (최대 10 MB)"));
    assert_eq!(attach_error(415, "HEIC 이미지는 이 컴퓨터에서 읽을 수 없어요"), AttachError::Server("HEIC 이미지는 이 컴퓨터에서 읽을 수 없어요"));
    assert_eq!(attach_error(415, ""), AttachError::Unsupported);
    assert_eq!(attach_error(409, "문서를 아직 처리하는 중입니다"), AttachError::Server("문서를 아직 처리하는 중입니다"));
    assert_eq!(attach_error(409, ""), AttachError::DocNotReady);
    assert_eq!(attach_error(404, ""), AttachError::DocNotFound);
    assert_eq!(attach_error(0, ""), AttachError::CannotConnect);
    assert_eq!(attach_error(400, "영역이 올바르지 않습니다"), AttachError::Server("영역이 올바르지 않습니다"));
    assert_eq!(attach_error(502, ""), AttachError::Http(502));
    assert_eq!(MAX_ATTACHMENT_MB, 10);
}

#[test]
fn the_context_line_counts_the_attachments_sent_with_a_question() {
    let ctx = ContextInfo { attached_slides: vec![7], ..ContextInfo::default() };
    assert_eq!(describe_context(Some(&ContextInfo { attachments: Some(2), ..ctx.clone() })), [ContextChip::Attached(vec![7]), ContextChip::Attachments(2)]);
    assert_eq!(describe_context(Some(&ContextInfo { attachments: Some(0), ..ctx })), [ContextChip::Attached(vec![7])]);
}

// ---------------------------------------------------------------------------
// Composer chips
// ---------------------------------------------------------------------------

fn chip(key: &str) -> Chip {
    let mut c = Chip::image(0, &format!("{key}.png"), false);
    c.key = key.into();
    c
}

fn empty() -> ChipState {
    ChipState { doc_id: Some("lec".into()), items: Vec::new() }
}

fn run(state: &ChipState, actions: impl IntoIterator<Item = ChipAction>) -> ChipState {
    let mut s = state.clone();
    for a in actions {
        s.apply(a);
    }
    s
}

fn keys(s: &ChipState) -> Vec<&str> {
    s.items.iter().map(|c| c.key.as_str()).collect()
}

fn ready(key: &str, attachment: Attachment) -> ChipAction {
    ChipAction::Ready { key: key.into(), attachment }
}

#[test]
fn upload_progress_then_the_server_copy() {
    let mut s = run(&empty(), [ChipAction::Add(chip("a"))]);
    assert!(is_uploading(&s.items));
    assert_eq!(chip_hint(&s.items[0]), ChipHint::Uploading { percent: 0 });
    assert!(s.apply(ChipAction::Progress { key: "a".into(), fraction: 0.4 }));
    assert_eq!(s.items[0].progress, 0.4);
    assert_eq!(chip_hint(&s.items[0]), ChipHint::Uploading { percent: 40 });
    assert_eq!(chip_progress(&s.items[0]), Some(0.4));
    assert!(!s.apply(ChipAction::Progress { key: "a".into(), fraction: 0.4 }), "no change");
    assert!(!s.apply(ChipAction::Progress { key: "nope".into(), fraction: 0.9 }));
    assert!(s.apply(ready("a", named("att-1", "graph.png"))));
    assert!(!is_uploading(&s.items));
    assert_eq!(s.items[0].status, ChipStatus::Ready);
    assert_eq!(chip_label(&s.items[0]), AttachmentLabel::Name("graph.png"));
    assert_eq!(chip_hint(&s.items[0]), ChipHint::OpenImage(AttachmentTitle::ImageNamed("graph.png")));
    assert_eq!(ready_attachments(&s.items).iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["att-1"]);
    assert!(!s.apply(ChipAction::Progress { key: "a".into(), fraction: 0.5 }), "a ready chip has no progress");
    // A pasted screenshot has no name: the chip keeps its label.
    let pasted = run(&empty(), [ChipAction::Add(Chip::image(9, "image.png", true)), ready("img-9", att("att-2"))]);
    assert_eq!(pasted.items[0].name, None, "the generic name is dropped");
    assert_eq!(chip_label(&pasted.items[0]), AttachmentLabel::PastedImage);
    // A picked file the server keeps no name of keeps the file's.
    let picked = run(&empty(), [ChipAction::Add(chip("p")), ready("p", att("att-4"))]);
    assert_eq!(chip_label(&picked.items[0]), AttachmentLabel::Name("p.png"));
    assert_eq!(chip_title(&picked.items[0]), AttachmentTitle::Image, "the title is the server copy's");
    // A region gets the server's slide and rect.
    let mut r = Chip::region(1, 3, rect(0., 0., 1., 1.), None, Vec::new());
    r.key = "r".into();
    r.slide = None;
    assert_eq!(chip_label(&r), AttachmentLabel::SelectedRegion);
    assert_eq!(chip_hint(&r), ChipHint::Cropping);
    assert_eq!(chip_progress(&r), None, "an indeterminate ring");
    let region = run(&empty(), [ChipAction::Add(r), ready("r", Attachment { text: Some("f(x)".into()), ..region_att("att-3", 3) })]);
    assert_eq!(chip_label(&region.items[0]), AttachmentLabel::OnPage { slide: 3, what: RegionWhat::Region });
    assert_eq!(region.items[0].slide, Some(3));
    assert_eq!(region.items[0].rect, Some(rect(0.1, 0.2, 0.3, 0.4)));
    assert_eq!(chip_hint(&region.items[0]), ChipHint::OpenRegion(AttachmentTitle::Region { slide: Some(3), annotation: None }));
}

#[test]
fn at_most_max_attachments_chips() {
    let mut s = empty();
    for i in 0..MAX_ATTACHMENTS + 2 {
        s.apply(ChipAction::Add(chip(&format!("c{i}"))));
    }
    assert_eq!(s.items.len(), MAX_ATTACHMENTS);
    assert_eq!(free_slots(&s.items), 0);
    let mut one = run(&empty(), [ChipAction::Add(chip("c0"))]);
    assert!(!one.apply(ChipAction::Add(chip("c0"))), "the same key is not added twice");
    assert_eq!(free_slots(&one.items), MAX_ATTACHMENTS - 1);
}

#[test]
fn sent_chips_leave_a_question_that_was_not_accepted_puts_them_back_in_front() {
    let mut s = run(&empty(), [ChipAction::Add(chip("a")), ready("a", att("att-a")), ChipAction::Add(chip("b")), ready("b", att("att-b"))]);
    let taken: Vec<Chip> = s.items[..1].to_vec();
    s.apply(ChipAction::Remove { keys: vec!["a".into()] });
    assert_eq!(keys(&s), ["b"]);
    s.apply(ChipAction::Add(chip("c"))); // added while the question was being sent
    s.apply(ChipAction::Restore { doc_id: Some("lec".into()), items: taken.clone() });
    assert_eq!(keys(&s), ["a", "b", "c"]);
    assert!(!s.apply(ChipAction::Restore { doc_id: Some("lec".into()), items: taken.clone() }), "already back");
    // Chips of another document are not restored here.
    let other = run(&ChipState { doc_id: Some("other".into()), items: Vec::new() }, [ChipAction::Restore { doc_id: Some("lec".into()), items: taken }]);
    assert!(other.items.is_empty());
    // Restoring beyond the limit keeps the restored ones first.
    let full = run(&empty(), (0..MAX_ATTACHMENTS).map(|i| ChipAction::Add(chip(&format!("n{i}")))));
    let back = run(&full, [ChipAction::Restore { doc_id: Some("lec".into()), items: vec![chip("old")] }]);
    assert_eq!(back.items.len(), MAX_ATTACHMENTS);
    assert_eq!(back.items[0].key, "old");
}

#[test]
fn a_question_refused_for_attachments_the_server_no_longer_has_those_chips_do_not_come_back() {
    let ready_chip = |key: &str, a: Attachment| Chip { status: ChipStatus::Ready, attachment: Some(a), ..chip(key) };
    let chips = [ready_chip("a", region_att("att-a", 12)), ready_chip("b", att("att-b")), ready_chip("c", named("att-c", "board.png"))];
    let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(without_attachments(&chips, &ids(&["att-a", "att-c"])).iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["b"]);
    assert_eq!(without_attachments(&chips, &[]).len(), 3);
    let attachments: Vec<Attachment> = chips.iter().map(|c| c.attachment.clone().unwrap()).collect();
    assert_eq!(
        missing_attachments(&attachments, &ids(&["att-a", "att-c"])),
        MissingAttachments::Labels(vec![AttachmentLabel::OnPage { slide: 12, what: RegionWhat::Region }, AttachmentLabel::Name("board.png")])
    );
    assert_eq!(missing_attachments(&[], &ids(&["att-x"])), MissingAttachments::Count(1));
}

#[test]
fn switching_documents_drops_the_chips() {
    let s = run(&empty(), [ChipAction::Add(chip("a"))]);
    let mut next = run(&s, [ChipAction::Reset { doc_id: Some("lec-2".into()) }]);
    assert_eq!(next, ChipState { doc_id: Some("lec-2".into()), items: Vec::new() });
    assert!(!next.apply(ChipAction::Reset { doc_id: Some("lec-2".into()) }));
    assert!(!run(&s, []).apply(ChipAction::Remove { keys: vec!["zzz".into()] }));
}

// ---------------------------------------------------------------------------
// 📎 첨부 of 필기 (DESIGN §25, §29)
// ---------------------------------------------------------------------------

fn item(id: &str, kind: ItemKind) -> AnnotationItem {
    AnnotationItem { id: id.into(), color: AnnotationColor::Yellow, created_at: String::new(), updated_at: String::new(), recorded_at: None, kind }
}

fn stroke(id: &str) -> AnnotationItem {
    item(id, ItemKind::Ink { rect: rect(0.1, 0.1, 0.1, 0.1), width: 0.002, pts: String::new() })
}

/// Any 필기 but a stroke.
fn memo(id: &str) -> AnnotationItem {
    item(id, ItemKind::Rect { rect: rect(0.1, 0.1, 0.2, 0.2) })
}

#[test]
fn the_strokes_of_a_selection_are_one_region_the_rest_one_each_as_many_as_fit() {
    let (s1, m1, s2, m2) = (stroke("an-s1"), memo("an-m1"), stroke("an-s2"), memo("an-m2"));
    let plan = annotation_attach_plan(&[], &[&s1, &m1, &s2, &m2]);
    assert_eq!(plan.take.iter().map(|u| u.item.id.as_str()).collect::<Vec<_>>(), ["an-s1", "an-m1", "an-m2"]);
    assert_eq!(plan.take[0].members.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["an-s1", "an-s2"]);
    assert_eq!((plan.refused, plan.attached), (0, 0));
    // The chip of a stroke region stands for every stroke of it: they count as attached already.
    let c = Chip::region(1, 2, rect(0., 0., 0.5, 0.5), Some(&s1), vec!["an-s1".into(), "an-s2".into()]);
    assert_eq!(c.key, "region-1:an-s1");
    assert_eq!(c.annotation.as_deref(), Some("ink"));
    assert_eq!(Chip::region(3, 2, rect(0., 0., 1., 1.), Some(&m1), Vec::new()).annotation.as_deref(), Some("rect"));
    assert!(chip_of_item(&c, "an-s2"));
    assert!(!chip_of_item(&c, "an-m1"));
    let mut plan = annotation_attach_plan(std::slice::from_ref(&c), &[&s1, &m1, &s2]);
    assert_eq!((plan.take.len(), plan.attached), (1, 2));
    // No room: the items left out are counted (one toast).
    let full: Vec<Chip> = (0..MAX_ATTACHMENTS - 1).map(|i| chip(&format!("c{i}"))).collect();
    plan = annotation_attach_plan(&full, &[&m1, &s1, &s2, &m2]);
    assert_eq!(plan.take.len(), 1);
    assert_eq!((plan.refused, plan.attached), (3, 0));
    // A region uploading under its item's key counts too, as does a ready one carrying the item.
    let key_only = Chip { items: Vec::new(), ..Chip::region(2, 2, rect(0., 0., 1., 1.), Some(&m1), Vec::new()) };
    assert!(chip_of_item(&key_only, "an-m1"));
    assert!(!chip_of_item(&key_only, "m1"));
    let carried = Chip {
        attachment: Some(Attachment { annotation: Some(AttachmentAnnotation { id: "an-m2".into(), kind: "memo".into(), text: None }), ..region_att("att", 2) }),
        ..chip("x")
    };
    assert!(chip_of_item(&carried, "an-m2"));
}

#[test]
fn the_region_request() {
    let r = rect(0.1, 0.2, 0.3, 0.4);
    let m = memo("an-m");
    let s = stroke("an-s");
    assert_eq!(region_request(3, r, None, true), CreateRegionRequest { slide: 3, rect: r, annotation_id: None, ink: None });
    assert_eq!(region_request(3, r, None, false).ink, Some(false), "the 필기 layer hidden: the clean slide");
    assert_eq!(region_request(3, r, Some(&m), false), CreateRegionRequest { slide: 3, rect: r, annotation_id: Some("an-m".into()), ink: Some(false) });
    assert_eq!(region_request(3, r, Some(&s), false).ink, None, "a stroke's region always has the strokes");
    assert_eq!(
        serde_json::to_value(region_request(3, r, Some(&m), false)).unwrap(),
        serde_json::json!({ "slide": 3, "rect": { "x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4 }, "annotationId": "an-m", "ink": false })
    );
}
