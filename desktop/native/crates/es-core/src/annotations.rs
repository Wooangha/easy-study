//! Slide annotations (DESIGN §25), the pure part (web/src/lib/annotations/geometry.ts): the ops reducer the server
//! applies too (apply_ops), what a drag becomes (a 형광펜 band snapped to a text line, a rectangle, a text box, a memo
//! anchor), an item's bounds, moving / resizing, the slide's caps and tags. Every geometry is normalised 0..1 to the
//! slide image, rounded to 4 decimals.

pub mod markers;

use std::collections::HashSet;

use serde_json::Value;

use crate::ink::js_round;
use crate::types::*;

/// What a tool does with a press (AnnotationTool). `Select` is the default state; `Marquee` is 범위 선택; `Pen`
/// writes and `Eraser` removes 펜 strokes; the rest draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Select,
    Marquee,
    Pen,
    Eraser,
    Highlight,
    TextHighlight,
    Rect,
    Ellipse,
    Text,
    Memo,
}

impl Tool {
    pub const ALL: [Tool; 10] =
        [Tool::Select, Tool::Marquee, Tool::Pen, Tool::Eraser, Tool::Highlight, Tool::TextHighlight, Tool::Rect, Tool::Ellipse, Tool::Text, Tool::Memo];

    pub fn is_ink(self) -> bool {
        matches!(self, Tool::Pen | Tool::Eraser)
    }

    /// Tools that place something with a click (no drag needed).
    pub fn places_with_click(self) -> bool {
        matches!(self, Tool::Text | Tool::Memo)
    }
}

/// The fields an `update` may change per type (never id / type / createdAt / recordedAt).
pub fn patchable_fields(kind: &ItemKind) -> &'static [&'static str] {
    match kind {
        ItemKind::Highlight { .. } | ItemKind::Rect { .. } | ItemKind::Ellipse { .. } => &["color", "rect", "updatedAt"],
        ItemKind::TextHighlight { .. } => &["color", "rects", "chars", "engine", "text", "updatedAt"],
        ItemKind::Text { .. } => &["color", "rect", "text", "size", "font", "bold", "autoWidth", "updatedAt"],
        ItemKind::Memo { .. } => &["color", "at", "text", "tags", "collapsed", "tutor", "links", "size", "updatedAt"],
        // A stroke's points are relative to its rect: moving / resizing it is a new rect, `pts` is never patched.
        ItemKind::Ink { .. } => &["color", "rect", "width", "updatedAt"],
    }
}

pub fn empty_slide_annotations(slide: u32) -> SlideAnnotations {
    SlideAnnotations { version: 1, slide, rev: 0, updated_at: "1970-01-01T00:00:00.000Z".into(), items: Vec::new(), hidden_markers: Vec::new() }
}

/// Two JSON values as JSON.stringify would compare them (numbers by value: `1` and `1.0` are the same).
fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_json(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same_json(v, w))),
        _ => a == b,
    }
}

/// `item` with `patch` applied (only its type's PATCHABLE fields; `null` removes an optional field), or None when
/// nothing changes (or the result is not an item: a required field patched away).
pub fn patched(item: &AnnotationItem, patch: &ItemPatch) -> Option<AnnotationItem> {
    let allowed = patchable_fields(&item.kind);
    let Ok(Value::Object(mut next)) = serde_json::to_value(item) else { return None };
    let mut changed = false;
    for (key, value) in patch {
        if !allowed.contains(&key.as_str()) {
            continue;
        }
        if value.is_null() {
            if next.remove(key).is_some() {
                changed = true;
            }
            continue;
        }
        if next.get(key).is_some_and(|old| same_json(old, value)) {
            continue;
        }
        next.insert(key.clone(), value.clone());
        changed = true;
    }
    if !changed {
        return None;
    }
    serde_json::from_value(Value::Object(next)).ok()
}

/// Applies ops in order on `doc`; whether anything changed. The rev is not touched (the server's answer or its event
/// carries the new one). An `add` of an existing id and an `update` / `remove` of a missing id change nothing.
pub fn apply_ops(doc: &mut SlideAnnotations, ops: &[AnnotationOp]) -> bool {
    let mut changed = false;
    for op in ops {
        match op {
            AnnotationOp::Add { item } => {
                if !doc.items.iter().any(|it| it.id == item.id) {
                    doc.items.push(item.clone());
                    changed = true;
                }
            }
            AnnotationOp::Update { id, patch } => {
                if let Some(i) = doc.items.iter().position(|it| &it.id == id)
                    && let Some(next) = patched(&doc.items[i], patch)
                {
                    doc.items[i] = next;
                    changed = true;
                }
            }
            AnnotationOp::Remove { id } => {
                let before = doc.items.len();
                doc.items.retain(|it| &it.id != id);
                changed |= doc.items.len() != before;
            }
            AnnotationOp::HideMarker { key } => {
                if !doc.hidden_markers.contains(key) {
                    doc.hidden_markers.push(key.clone());
                    changed = true;
                }
            }
            AnnotationOp::UnhideMarker { key } => {
                let before = doc.hidden_markers.len();
                doc.hidden_markers.retain(|k| k != key);
                changed |= doc.hidden_markers.len() != before;
            }
        }
    }
    changed
}

/// `doc` with `ops` applied.
pub fn applied(doc: &SlideAnnotations, ops: &[AnnotationOp]) -> SlideAnnotations {
    let mut next = doc.clone();
    apply_ops(&mut next, ops);
    next
}

/// The ops of a write that a 409 refused, made applicable to the document the server holds now: an `add` whose id
/// exists there and an `update` / `remove` whose id is gone are dropped.
pub fn rebase_ops(doc: &SlideAnnotations, ops: &[AnnotationOp]) -> Vec<AnnotationOp> {
    let mut ids: HashSet<&str> = doc.items.iter().map(|it| it.id.as_str()).collect();
    let mut out = Vec::new();
    for op in ops {
        match op {
            AnnotationOp::Add { item } => {
                if !ids.insert(item.id.as_str()) {
                    continue;
                }
            }
            AnnotationOp::Update { id, .. } if !ids.contains(id.as_str()) => continue,
            AnnotationOp::Remove { id } if !ids.remove(id.as_str()) => continue,
            _ => {}
        }
        out.push(op.clone());
    }
    out
}

/// How many items other than 펜 strokes `doc` holds once `ops` are applied (the MAX_ANNOTATION_ITEMS check).
pub fn items_after(doc: &SlideAnnotations, ops: &[AnnotationOp]) -> i64 {
    let mut strokes: HashSet<&str> = doc.items.iter().filter(|it| matches!(it.kind, ItemKind::Ink { .. })).map(|it| it.id.as_str()).collect();
    let mut n = (doc.items.len() - strokes.len()) as i64;
    for op in ops {
        match op {
            AnnotationOp::Add { item } if matches!(item.kind, ItemKind::Ink { .. }) => {
                strokes.insert(item.id.as_str());
            }
            AnnotationOp::Add { .. } => n += 1,
            AnnotationOp::Remove { id } if !strokes.contains(id.as_str()) => n -= 1,
            _ => {}
        }
    }
    n
}

pub fn can_add_items(doc: &SlideAnnotations, ops: &[AnnotationOp]) -> bool {
    items_after(doc, ops) <= MAX_ANNOTATION_ITEMS as i64
}

/// The 펜 strokes of a slide document.
pub fn ink_strokes(doc: &SlideAnnotations) -> usize {
    doc.items.iter().filter(|it| matches!(it.kind, ItemKind::Ink { .. })).count()
}

/// The bytes of a slide document as JSON (the server's MAX_SLIDE_ANNOTATION_BYTES cap; an estimate: whole numbers are
/// written "1.0" here and "1" by the server).
pub fn annotation_bytes(doc: &SlideAnnotations) -> usize {
    serde_json::to_vec(doc).map(|v| v.len()).unwrap_or(usize::MAX)
}

/// Whether a slide document stays within the caps 펜 strokes fill; `room`: bytes the server may still add.
pub fn fits_slide(doc: &SlideAnnotations, room: usize) -> bool {
    ink_strokes(doc) <= MAX_INK_STROKES && annotation_bytes(doc) + room <= MAX_SLIDE_ANNOTATION_BYTES
}

/// What the server adds to an `add` without `recordedAt` while a recording runs on another device, and to a memo its
/// recording link (upper bounds, bytes).
pub const RECORDING_STAMP_BYTES: usize = 64;
pub const MEMO_RECORDING_LINK_BYTES: usize = 70;

/// The bytes the server may add to `doc` by stamping the adds of `ops` that carry no `recordedAt` of their own (only
/// items still in `doc`, each counted once).
pub fn stamp_room(doc: &SlideAnnotations, ops: &[AnnotationOp]) -> usize {
    let mut ids: HashSet<&str> = doc.items.iter().map(|it| it.id.as_str()).collect();
    let mut room = 0;
    for op in ops {
        let AnnotationOp::Add { item } = op else { continue };
        if item.recorded_at.is_some() || !ids.remove(item.id.as_str()) {
            continue;
        }
        room += RECORDING_STAMP_BYTES;
        if let ItemKind::Memo { links, .. } = &item.kind
            && links.len() < MAX_MEMO_LINKS
        {
            room += MEMO_RECORDING_LINK_BYTES;
        }
    }
    room
}

/// How close to MAX_SLIDE_ANNOTATION_BYTES a slide counts as full when the server refuses an add.
pub const FULL_MARGIN_BYTES: usize = 16 * 1024;

/// Whether a server's 400 on a write that only adds items is the slide being full.
pub fn slide_full(doc: &SlideAnnotations, room: usize) -> bool {
    ink_strokes(doc) > MAX_INK_STROKES
        || items_after(doc, &[]) > MAX_ANNOTATION_ITEMS as i64
        || annotation_bytes(doc) + room > MAX_SLIDE_ANNOTATION_BYTES - FULL_MARGIN_BYTES
}

pub fn can_hide_marker(doc: &SlideAnnotations) -> bool {
    doc.hidden_markers.len() < MAX_HIDDEN_MARKERS
}

// ---------------------------------------------------------------------------
// Rounding
// ---------------------------------------------------------------------------

pub fn clamp01(n: f64) -> f64 {
    n.clamp(0., 1.)
}

pub fn round4(n: f64) -> f64 {
    js_round(n * 1e4) / 1e4
}

pub fn round_point(p: ImagePoint) -> ImagePoint {
    ImagePoint { x: round4(clamp01(p.x)), y: round4(clamp01(p.y)) }
}

/// Each side rounded to 4 decimals, kept inside the image with a positive size.
pub fn round4_rect(rect: RegionRect) -> RegionRect {
    let mut w = round4(rect.w.min(1.)).max(1e-4);
    let mut h = round4(rect.h.min(1.)).max(1e-4);
    let x = round4(rect.x.max(0.).min(1. - w));
    let y = round4(rect.y.max(0.).min(1. - h));
    w = round4(w.min(1. - x));
    h = round4(h.min(1. - y));
    RegionRect { x, y, w, h }
}

/// web/src/lib/attachments.ts roundRect: outward to the 4-decimal grid, at least one step, inside the image.
pub fn round_rect(rect: RegionRect) -> RegionRect {
    const P: f64 = 1e4;
    let axis = |start: f64, size: f64| {
        let mut a = (clamp01(start) * P).floor() / P;
        let mut b = (clamp01(start + size) * P).ceil() / P;
        if b <= a {
            if a >= 1. {
                a = 1. - 1. / P;
            }
            b = a + 1. / P;
        }
        let mut len = js_round((b - a) * P) / P;
        while a + len > 1. {
            len = js_round((len - 1. / P) * P) / P;
        }
        (a, len.max(1. / P))
    };
    let (x, w) = axis(rect.x, rect.w);
    let (y, h) = axis(rect.y, rect.h);
    RegionRect { x, y, w, h }
}

/// `an-` + 12 hex from 6 random bytes, minted here so an optimistic item keeps its id.
pub fn new_annotation_id(bytes: [u8; 6]) -> String {
    let mut id = String::from("an-");
    for b in bytes {
        id += &format!("{b:02x}");
    }
    id
}

/// A client id for the SSE / write pairing: 16 hex.
pub fn new_client_id(bytes: [u8; 8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Bounds, moving, resizing
// ---------------------------------------------------------------------------

/// The box a memo's 📎 첨부 crops (and its marker sits on): 12 % × 8 % around the anchor.
pub const MEMO_BOUNDS: (f64, f64) = (0.12, 0.08);

/// The union rect of a text highlight's line rects.
pub fn union_rects(rects: &[RegionRect]) -> RegionRect {
    if rects.is_empty() {
        return RegionRect { x: 0., y: 0., w: 0.0001, h: 0.0001 };
    }
    let (mut x0, mut y0, mut x1, mut y1) = (1f64, 1f64, 0f64, 0f64);
    for r in rects {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.w);
        y1 = y1.max(r.y + r.h);
    }
    round4_rect(RegionRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

/// Where an item is on the image: its rect, the union of its rects, or a small box around a memo's anchor.
pub fn item_bounds(item: &AnnotationItem) -> RegionRect {
    match &item.kind {
        ItemKind::Memo { at, .. } => {
            round4_rect(RegionRect { x: at.x.min(1. - MEMO_BOUNDS.0), y: at.y.min(1. - MEMO_BOUNDS.1), w: MEMO_BOUNDS.0, h: MEMO_BOUNDS.1 })
        }
        ItemKind::TextHighlight { rects, .. } => union_rects(rects),
        ItemKind::Highlight { rect } | ItemKind::Rect { rect } | ItemKind::Ellipse { rect } | ItemKind::Text { rect, .. } | ItemKind::Ink { rect, .. } => *rect,
    }
}

/// A rect moved by (dx, dy) on the image, kept inside it.
pub fn move_rect(rect: RegionRect, dx: f64, dy: f64) -> RegionRect {
    let x = (rect.x + dx).max(0.).min(1. - rect.w);
    let y = (rect.y + dy).max(0.).min(1. - rect.h);
    round4_rect(RegionRect { x, y, w: rect.w, h: rect.h })
}

/// How far a memo's anchor may go: a little inside the image so the card's corner stays visible.
pub const MEMO_ANCHOR_MAX: f64 = 0.98;

/// A memo anchor moved by (dx, dy), kept on the image.
pub fn move_point(at: ImagePoint, dx: f64, dy: f64) -> ImagePoint {
    round_point(ImagePoint { x: (at.x + dx).min(MEMO_ANCHOR_MAX), y: (at.y + dy).min(MEMO_ANCHOR_MAX) })
}

/// What a move of several items writes: a memo's anchor, or the rect of everything else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ItemMove {
    Rect(RegionRect),
    At(ImagePoint),
}

/// The move of (dx, dy) cut down so that every item stays inside the image: one common delta, so a group stops as a
/// whole at an edge. Text highlights (never moved) do not count.
pub fn group_delta<'a>(items: impl IntoIterator<Item = &'a AnnotationItem>, dx: f64, dy: f64) -> (f64, f64) {
    let (mut min_dx, mut max_dx, mut min_dy, mut max_dy) = (f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY);
    for item in items {
        match &item.kind {
            ItemKind::Memo { at, .. } => {
                min_dx = min_dx.max(-at.x);
                max_dx = max_dx.min(MEMO_ANCHOR_MAX - at.x);
                min_dy = min_dy.max(-at.y);
                max_dy = max_dy.min(MEMO_ANCHOR_MAX - at.y);
            }
            ItemKind::TextHighlight { .. } => {}
            _ => {
                let r = item_bounds(item);
                min_dx = min_dx.max(-r.x);
                max_dx = max_dx.min(1. - r.x - r.w);
                min_dy = min_dy.max(-r.y);
                max_dy = max_dy.min(1. - r.y - r.h);
            }
        }
    }
    let clamp_to = |v: f64, lo: f64, hi: f64| if lo > hi { 0. } else { round4(v.max(lo).min(hi)) };
    (clamp_to(dx, min_dx, max_dx), clamp_to(dy, min_dy, max_dy))
}

/// The items moved together by (dx, dy) of the image, by id.
pub fn move_items(items: &[&AnnotationItem], dx: f64, dy: f64) -> Vec<(String, ItemMove)> {
    let (dx, dy) = group_delta(items.iter().copied(), dx, dy);
    items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::Memo { at, .. } => Some((item.id.clone(), ItemMove::At(move_point(*at, dx, dy)))),
            ItemKind::TextHighlight { .. } => None,
            _ => Some((item.id.clone(), ItemMove::Rect(move_rect(item_bounds(item), dx, dy)))),
        })
        .collect()
}

/// A resize handle: the sides it moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    N,
    S,
    E,
    W,
    Ne,
    Nw,
    Se,
    Sw,
}

impl Handle {
    pub const CORNERS: [Handle; 4] = [Handle::Nw, Handle::Ne, Handle::Sw, Handle::Se];
    pub const ALL: [Handle; 8] = [Handle::N, Handle::S, Handle::E, Handle::W, Handle::Nw, Handle::Ne, Handle::Sw, Handle::Se];

    pub fn west(self) -> bool {
        matches!(self, Handle::W | Handle::Nw | Handle::Sw)
    }
    pub fn east(self) -> bool {
        matches!(self, Handle::E | Handle::Ne | Handle::Se)
    }
    pub fn north(self) -> bool {
        matches!(self, Handle::N | Handle::Ne | Handle::Nw)
    }
    pub fn south(self) -> bool {
        matches!(self, Handle::S | Handle::Se | Handle::Sw)
    }

    /// Where the handle sits on `rect` (0..1 of the image).
    pub fn at(self, rect: &RegionRect) -> (f64, f64) {
        let x = if self.west() { rect.x } else if self.east() { rect.x + rect.w } else { rect.x + rect.w / 2. };
        let y = if self.north() { rect.y } else if self.south() { rect.y + rect.h } else { rect.y + rect.h / 2. };
        (x, y)
    }
}

/// The handles of a highlight band: its two ends along the direction it runs.
pub fn band_handles(rect: &RegionRect) -> &'static [Handle] {
    if rect.w >= rect.h { &[Handle::W, Handle::E] } else { &[Handle::N, Handle::S] }
}

/// The rect after dragging `handle` by (dx, dy); each side stays at least `min` long and inside the image.
pub fn resize_rect(rect: RegionRect, handle: Handle, dx: f64, dy: f64, min: f64) -> RegionRect {
    let (mut x0, mut y0, mut x1, mut y1) = (rect.x, rect.y, rect.x + rect.w, rect.y + rect.h);
    if handle.west() {
        x0 = (x0 + dx).max(0.).min(x1 - min);
    }
    if handle.east() {
        x1 = (x1 + dx).min(1.).max(x0 + min);
    }
    if handle.north() {
        y0 = (y0 + dy).max(0.).min(y1 - min);
    }
    if handle.south() {
        y1 = (y1 + dy).min(1.).max(y0 + min);
    }
    round4_rect(RegionRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
}

// ---------------------------------------------------------------------------
// What a drag becomes
// ---------------------------------------------------------------------------

/// The rectangle between two points (any drag direction), each side at least `min` (grown around its center).
pub fn rect_from_points(a: ImagePoint, b: ImagePoint, min: f64) -> RegionRect {
    let axis = |p: f64, q: f64| {
        let (mut lo, mut hi) = (clamp01(p.min(q)), clamp01(p.max(q)));
        if hi - lo < min {
            let mid = (lo + hi) / 2.;
            lo = (mid - min / 2.).max(0.).min(1. - min);
            hi = lo + min;
        }
        (lo, hi - lo)
    };
    let (x, w) = axis(a.x, b.x);
    let (y, h) = axis(a.y, b.y);
    round_rect(RegionRect { x, y, w, h })
}

/// Default size of a text box placed with a click (of the image).
pub const TEXT_BOX_DEFAULT: (f64, f64) = (0.18, 0.06);
/// A drag shorter than this (either way) is a click for the text tool.
pub const TEXT_BOX_MIN_DRAG: f64 = 0.02;

/// The text tool's press and release were a click, not a drag: a box as wide as its text.
pub fn text_box_is_click(a: ImagePoint, b: ImagePoint) -> bool {
    (a.x - b.x).abs() < TEXT_BOX_MIN_DRAG && (a.y - b.y).abs() < TEXT_BOX_MIN_DRAG
}

/// A text box: the dragged rectangle, or the default box at the click.
pub fn text_box_from_drag(a: ImagePoint, b: ImagePoint) -> RegionRect {
    if !text_box_is_click(a, b) {
        return rect_from_points(a, b, 0.02);
    }
    round_rect(RegionRect { x: a.x.max(0.).min(1. - TEXT_BOX_DEFAULT.0), y: a.y.max(0.).min(1. - TEXT_BOX_DEFAULT.1), w: TEXT_BOX_DEFAULT.0, h: TEXT_BOX_DEFAULT.1 })
}

/// Where a memo placed with a click is anchored.
pub fn memo_at(p: ImagePoint) -> ImagePoint {
    round_point(ImagePoint { x: p.x.min(0.98), y: p.y.min(0.98) })
}

/// Half a line height of slack across a line's direction: a press just under a line still counts as on it.
const LINE_SLACK: f64 = 0.5;
/// The band of a snapped 형광펜 may run this far past the line's ends.
const LINE_PAD: f64 = 0.005;
/// Minimum length of a band along its direction.
pub const MIN_BAND_LENGTH: f64 = 0.01;

/// The extent of a box along (major) and across (minor) a line direction.
fn axes(r: &LayoutBox, dir: LineDir) -> ((f64, f64), (f64, f64)) {
    let [x, y, w, h] = *r;
    match dir {
        LineDir::H => ((x, x + w), (y, y + h)),
        LineDir::V => ((y, y + h), (x, x + w)),
    }
}

/// The layout line under `p`: the nearest line whose extent across its direction contains `p` (half a line of slack)
/// and whose extent along it contains `p` (padded).
pub fn line_at(layout: Option<&SlideTextLayout>, p: ImagePoint) -> Option<&LayoutLine> {
    let mut best = None;
    let mut best_distance = f64::INFINITY;
    for line in &layout?.lines {
        if line.words.is_empty() {
            continue;
        }
        let (major, minor) = axes(&line.r, line.dir);
        let (across, along) = match line.dir {
            LineDir::H => (p.y, p.x),
            LineDir::V => (p.x, p.y),
        };
        let size = minor.1 - minor.0;
        if across < minor.0 - size * LINE_SLACK || across > minor.1 + size * LINE_SLACK {
            continue;
        }
        if along < major.0 - LINE_PAD || along > major.1 + LINE_PAD {
            continue;
        }
        let distance = if across < minor.0 {
            minor.0 - across
        } else if across > minor.1 {
            across - minor.1
        } else {
            0.
        };
        if distance < best_distance {
            best = Some(line);
            best_distance = distance;
        }
    }
    best
}

/// [lo, hi] of a drag along an axis, at least MIN_BAND_LENGTH long, clamped to [min, max].
fn span(a: f64, b: f64, min: f64, max: f64) -> (f64, f64) {
    let (mut lo, mut hi) = (min.max(a.min(b)), max.min(a.max(b)));
    if hi - lo < MIN_BAND_LENGTH {
        let mid = (lo + hi) / 2.;
        lo = min.max(mid - MIN_BAND_LENGTH / 2.);
        hi = max.min(lo + MIN_BAND_LENGTH);
        lo = min.max(hi - MIN_BAND_LENGTH);
    }
    (lo, hi)
}

/// The band of a 형광펜 drag from `from` to `to`: snapped to the text line under `from` when the layout has one, else
/// a horizontal band of HIGHLIGHT_BAND_H centred on `from`.
pub fn snap_band(from: ImagePoint, to: ImagePoint, layout: Option<&SlideTextLayout>) -> RegionRect {
    if let Some(line) = line_at(layout, from) {
        let (major, minor) = axes(&line.r, line.dir);
        let horizontal = line.dir == LineDir::H;
        let (lo, hi) = span(
            if horizontal { from.x } else { from.y },
            if horizontal { to.x } else { to.y },
            (major.0 - LINE_PAD).max(0.),
            (major.1 + LINE_PAD).min(1.),
        );
        return if horizontal {
            round4_rect(RegionRect { x: lo, y: minor.0, w: hi - lo, h: minor.1 - minor.0 })
        } else {
            round4_rect(RegionRect { x: minor.0, y: lo, w: minor.1 - minor.0, h: hi - lo })
        };
    }
    let (x0, x1) = span(from.x, to.x, 0., 1.);
    // max().min(), not clamp(): a NaN press stays out of a panic (Math.min / Math.max).
    #[allow(clippy::manual_clamp)]
    let y = (from.y - HIGHLIGHT_BAND_H / 2.).max(0.).min(1. - HIGHLIGHT_BAND_H);
    round4_rect(RegionRect { x: x0, y, w: x1 - x0, h: HIGHLIGHT_BAND_H })
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

/// What every new item starts with.
#[derive(Clone, Debug)]
pub struct ItemSeed {
    pub id: String,
    pub color: AnnotationColor,
    pub created_at: String,
    pub recorded_at: Option<RecordedAt>,
}

pub fn new_item(seed: ItemSeed, kind: ItemKind) -> AnnotationItem {
    AnnotationItem { id: seed.id, color: seed.color, updated_at: seed.created_at.clone(), created_at: seed.created_at, recorded_at: seed.recorded_at, kind }
}

pub fn new_text_box(seed: ItemSeed, rect: RegionRect, text: String, auto_width: bool) -> AnnotationItem {
    new_item(seed, ItemKind::Text { rect, text, size: None, font: None, bold: None, auto_width: auto_width.then_some(true) })
}

/// A memo made during a live recording also links to that moment.
pub fn new_memo(seed: ItemSeed, at: ImagePoint) -> AnnotationItem {
    let links = seed.recorded_at.iter().map(|r| MemoLink::Recording { rid: r.rid.clone(), t: r.t }).collect();
    new_item(seed, ItemKind::Memo { at, text: String::new(), tags: Vec::new(), collapsed: false, tutor: true, links, size: None })
}

/// Text capped as the server caps it (MAX_ANNOTATION_TEXT_CHARS UTF-16 units).
pub fn cap_text(text: &str) -> String {
    slice_utf16(text, MAX_ANNOTATION_TEXT_CHARS).to_string()
}

/// The longest prefix of `s` of at most `n` UTF-16 units (JavaScript's slice(0, n), never splitting a character).
pub fn slice_utf16(s: &str, n: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > n {
            return &s[..i];
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Tags and links
// ---------------------------------------------------------------------------

fn is_tag_control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{B}'..='\u{1F}' | '\u{7F}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A tag as the server keeps it: no control characters, trimmed, inner whitespace squeezed, no leading '#',
/// ≤ MAX_TAG_CHARS; None when empty.
pub fn normalize_tag(raw: &str) -> Option<String> {
    let clean: String = raw.chars().filter(|&c| !is_tag_control(c)).collect();
    let rest = clean.trim_start().trim_start_matches('#');
    let squeezed = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    let tag = slice_utf16(&squeezed, MAX_TAG_CHARS).trim().to_string();
    (!tag.is_empty()).then_some(tag)
}

/// Unique (case-sensitive), normalised, at most MAX_MEMO_TAGS.
pub fn normalize_tags<S: AsRef<str>>(tags: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in tags {
        if let Some(tag) = normalize_tag(raw.as_ref())
            && !out.contains(&tag)
        {
            out.push(tag);
        }
        if out.len() >= MAX_MEMO_TAGS {
            break;
        }
    }
    out
}

/// `links` with `link` added (unless it is there already), at most MAX_MEMO_LINKS; None when it does not fit.
pub fn with_link(links: &[MemoLink], link: MemoLink) -> Option<Vec<MemoLink>> {
    if links.contains(&link) {
        return Some(links.to_vec());
    }
    if links.len() >= MAX_MEMO_LINKS {
        return None;
    }
    let mut out = links.to_vec();
    out.push(link);
    Some(out)
}

/// localeCompare for tags, near enough without ICU: case-insensitive, lower case first on a tie. Punctuation and
/// Hanja against Hangul still go by code point.
pub fn locale_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

/// Tag suggestions for what is being typed: tags that start with it, then those containing it (most used first);
/// tags already on the memo are left out.
pub fn suggest_tags(typed: &str, candidates: &[TagCount], taken: &[String], limit: usize) -> Vec<String> {
    let prefix = normalize_tag(typed).map(|t| t.to_lowercase()).unwrap_or_default();
    let mut counts: Vec<(String, u32)> = Vec::new();
    for c in candidates {
        if taken.contains(&c.tag) {
            continue;
        }
        match counts.iter_mut().find(|(t, _)| *t == c.tag) {
            Some((_, n)) => *n += c.count,
            None => counts.push((c.tag.clone(), c.count)),
        }
    }
    let rank = |tag: &str| {
        let lower = tag.to_lowercase();
        if prefix.is_empty() || lower.starts_with(&prefix) {
            0
        } else if lower.contains(&prefix) {
            1
        } else {
            2
        }
    };
    let mut ranked: Vec<(String, u32, u8)> = counts.into_iter().map(|(t, n)| (t.clone(), n, rank(&t))).filter(|c| c.2 < 2).collect();
    ranked.sort_by(|a, b| a.2.cmp(&b.2).then(b.1.cmp(&a.1)).then_with(|| locale_order(&a.0, &b.0)));
    ranked.into_iter().take(limit).map(|c| c.0).collect()
}

/// The first line of a memo for its collapsed pill / the memo list.
pub fn memo_preview(text: &str, max: usize) -> String {
    let line = text.trim().split('\n').next().unwrap_or("").trim();
    if line.chars().count() > max {
        let mut out: String = line.chars().take(max - 1).collect();
        out.push('…');
        out
    } else {
        line.to_string()
    }
}

/// While replaying a recording an item shows only once its moment has been reached.
pub const REPLAY_SLACK_S: f64 = 0.5;

pub fn replay_visible(item: &AnnotationItem, replay: Option<(&str, f64)>) -> bool {
    match replay {
        None => true,
        Some((rid, t)) => item.recorded_at.as_ref().is_some_and(|r| r.rid == rid && r.t <= t + REPLAY_SLACK_S),
    }
}
