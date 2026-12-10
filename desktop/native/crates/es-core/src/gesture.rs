//! What a press on a slide does (DESIGN §25, §29; web/src/lib/annotations/gesture.ts), the pure part: hit-testing the
//! items under the pointer (the smallest wins, so a small highlight inside a big rectangle stays reachable; a few
//! pixels of slack for thin bands and outlines; an unselected outline shape counts on its ring only, so its inside
//! passes through to what is under it; a 펜 stroke near its centre line only), the items a marquee crosses, the
//! strokes an eraser move touches, and the plan of a press. A finger is imprecise and scrolls; a pen is a mouse with a
//! tip; a press, a move and the gesture they belong to say which (PointerKind), and a press or a move shows when a
//! gesture's release never arrived.
//!
//! Not here: the web client's touch-event plumbing (matching a gesture to its touch on the glass, which touches it
//! keeps from the browser, which DOM nodes are controls a stylus taps), which has no counterpart without touch events.

use std::collections::HashSet;
use std::f64::consts::FRAC_PI_4;

use crate::annotations::{Handle, Tool, item_bounds};
use crate::ink::{decode_ink_points, ink_distance, ink_max_radius, ink_touches};
use crate::types::{AnnotationItem, ImagePoint, ItemKind, RegionRect};

/// A press this close to an item (px of the rendered slide) counts as on it: thin bands and 3 px outlines.
pub const HIT_SLOP_PX: f64 = 4.;
/// A finger is less precise.
pub const TOUCH_HIT_SLOP_PX: f64 = 10.;
/// The stroke of a rect / ellipse outline (px, whatever the zoom).
pub const SHAPE_STROKE_PX: f64 = 3.;

/// Slack per axis, as fractions of the image.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub x: f64,
    pub y: f64,
}

/// The slack around an item, as fractions of the image (a slide is not square, so one value per axis).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slop {
    pub x: f64,
    pub y: f64,
    /// Half the width of an outline's ring: the slack plus half the stroke, either side of the shape's edge.
    pub ring: Pad,
    /// The slack in px, and the rendered image in px: a 펜 stroke is hit by its distance in px (ink_distance).
    pub px: f64,
    pub box_w: f64,
    pub box_h: f64,
}

/// The slack for a slide image rendered `width` × `height` px; `touch` = a finger.
pub fn slop_for(width: f64, height: f64, touch: bool) -> Slop {
    let px = if touch { TOUCH_HIT_SLOP_PX } else { HIT_SLOP_PX };
    let ring = px + SHAPE_STROKE_PX / 2.;
    let frac = |v: f64, extent: f64| if extent > 0. { v / extent } else { 0. };
    Slop { x: frac(px, width), y: frac(px, height), ring: Pad { x: frac(ring, width), y: frac(ring, height) }, px, box_w: width, box_h: height }
}

fn in_rect(r: &RegionRect, p: ImagePoint, s: Pad) -> bool {
    p.x >= r.x - s.x && p.x <= r.x + r.w + s.x && p.y >= r.y - s.y && p.y <= r.y + r.h + s.y
}

fn in_ellipse(r: &RegionRect, p: ImagePoint, s: Pad) -> bool {
    let rx = r.w / 2. + s.x;
    let ry = r.h / 2. + s.y;
    if rx <= 0. || ry <= 0. {
        return false;
    }
    let dx = (p.x - (r.x + r.w / 2.)) / rx;
    let dy = (p.y - (r.y + r.h / 2.)) / ry;
    dx * dx + dy * dy <= 1.
}

/// On the ring around the edge: inside the padded shape but not inside the shrunk one (a shape thinner than the ring
/// is all ring).
fn on_ring(inside: fn(&RegionRect, ImagePoint, Pad) -> bool, r: &RegionRect, p: ImagePoint, ring: Pad) -> bool {
    inside(r, p, ring) && !inside(r, p, Pad { x: -ring.x, y: -ring.y })
}

/// Whether `p` is on the item. A memo is a card with its own pointer handling and is never hit here. With `outline` a
/// rect / ellipse counts on its ring only: the inside of a box drawn around a paragraph is empty slide for the tool
/// in hand (outline_only). A 펜 stroke counts near its centre line only, never in its bounding box: handwriting does
/// not block what is under it.
pub fn item_hit(item: &AnnotationItem, p: ImagePoint, slop: &Slop, outline: bool) -> bool {
    let pad = Pad { x: slop.x, y: slop.y };
    match &item.kind {
        ItemKind::Memo { .. } => false,
        // The rect is padded by the widest half width already: a cheap first test before the points are decoded.
        ItemKind::Ink { rect, width, pts } => {
            in_rect(rect, p, pad)
                && ink_distance(&decode_ink_points(pts, rect), p.x, p.y, slop.box_w, slop.box_h) <= slop.px + ink_max_radius(*width, slop.box_h)
        }
        ItemKind::TextHighlight { rects, .. } => rects.iter().any(|r| in_rect(r, p, pad)),
        ItemKind::Ellipse { rect } => {
            if outline {
                on_ring(in_ellipse, rect, p, slop.ring)
            } else {
                in_ellipse(rect, p, pad)
            }
        }
        ItemKind::Rect { rect } => {
            if outline {
                on_ring(in_rect, rect, p, slop.ring)
            } else {
                in_rect(rect, p, pad)
            }
        }
        ItemKind::Highlight { rect } | ItemKind::Text { rect, .. } => in_rect(rect, p, pad),
    }
}

/// How much of the image an item covers: the ranking of overlapping hits (a 펜 stroke covers almost nothing).
pub fn item_area(item: &AnnotationItem) -> f64 {
    match &item.kind {
        ItemKind::Memo { .. } | ItemKind::Ink { .. } => 0.,
        ItemKind::TextHighlight { rects, .. } => rects.iter().fold(0., |sum, r| sum + r.w * r.h),
        ItemKind::Ellipse { rect } => FRAC_PI_4 * rect.w * rect.h,
        ItemKind::Highlight { rect } | ItemKind::Rect { rect } | ItemKind::Text { rect, .. } => rect.w * rect.h,
    }
}

/// The rule of outline shapes, in every state: an unselected rect / ellipse is hit on its ring only (its transparent
/// inside is empty slide, so a stroke, a click, another shape or the region drag go through a box drawn around a
/// paragraph); a selected one also by its inside, which moves it.
pub fn outline_only<S: AsRef<str>>(selected_ids: &[S]) -> impl Fn(&AnnotationItem) -> bool {
    move |item: &AnnotationItem| !selected_ids.iter().any(|id| id.as_ref() == item.id)
}

/// A filter on items: a predicate the viewer owns.
pub type ItemFilter<'a> = &'a dyn Fn(&AnnotationItem) -> bool;

#[derive(Clone, Copy, Default)]
pub struct HitOptions<'a> {
    /// Leaves out what is not drawn right now (그때 필기 재생).
    pub visible: Option<ItemFilter<'a>>,
    /// Hit-tests a rect / ellipse on its ring only (outline_only).
    pub outline: Option<ItemFilter<'a>>,
}

/// The item under `p`: of every item hit, the one covering the least of the image, among equals the topmost (later in
/// z-order). None when nothing is there.
pub fn hit_test_items<'i>(items: &'i [AnnotationItem], p: ImagePoint, slop: &Slop, opts: HitOptions) -> Option<&'i AnnotationItem> {
    let mut best = None;
    let mut best_area = f64::INFINITY;
    for item in items {
        if opts.visible.is_some_and(|visible| !visible(item)) {
            continue;
        }
        if !item_hit(item, p, slop, opts.outline.is_some_and(|outline| outline(item))) {
            continue;
        }
        let area = item_area(item);
        if area <= best_area {
            best = Some(item);
            best_area = area;
        }
    }
    best
}

// ---------------------------------------------------------------------------
// Marquee (범위 선택): the items a dragged rectangle crosses
// ---------------------------------------------------------------------------

/// Whether two rects overlap (touching edges do not count).
pub fn rects_intersect(a: &RegionRect, b: &RegionRect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Whether the marquee `rect` crosses the item: a text highlight by any of its line rects, the rest by `drawn` when
/// given (a memo card as laid out: clamped inside the slide and far bigger than its anchor box), else by item_bounds
/// (an ellipse by its bounding box: close enough for a drag).
pub fn item_intersects(item: &AnnotationItem, rect: &RegionRect, drawn: Option<RegionRect>) -> bool {
    if let ItemKind::TextHighlight { rects, .. } = &item.kind {
        return rects.iter().any(|r| rects_intersect(r, rect));
    }
    rects_intersect(&drawn.unwrap_or_else(|| item_bounds(item)), rect)
}

/// The box an item is drawn at, when the viewer measured one.
pub type ItemBox<'a> = &'a dyn Fn(&AnnotationItem) -> Option<RegionRect>;

#[derive(Clone, Copy, Default)]
pub struct MarqueeOptions<'a> {
    /// Leaves out what is not drawn right now (그때 필기 재생).
    pub visible: Option<ItemFilter<'a>>,
    /// The box an item is drawn at when it differs from its geometry: a memo card as laid out (the viewer measures it).
    pub box_of: Option<ItemBox<'a>>,
}

/// The ids of the items a marquee crosses, in z-order.
pub fn marquee_select(items: &[AnnotationItem], rect: &RegionRect, opts: MarqueeOptions) -> Vec<String> {
    items
        .iter()
        .filter(|item| opts.visible.is_none_or(|visible| visible(item)))
        .filter(|item| item_intersects(item, rect, opts.box_of.and_then(|box_of| box_of(item))))
        .map(|item| item.id.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// 지우개 (DESIGN §29): the strokes an eraser move touches
// ---------------------------------------------------------------------------

/// How far from its path the eraser reaches, in px of the rendered slide.
pub const ERASER_RADIUS_PX: f64 = 8.;

#[derive(Clone, Copy)]
pub struct EraseOptions<'a> {
    /// In px of the rendered slide.
    pub radius: f64,
    /// Strokes erased already in this drag.
    pub skip: Option<&'a HashSet<String>>,
    /// Leaves out what is not drawn right now (그때 필기 재생).
    pub visible: Option<ItemFilter<'a>>,
}

impl Default for EraseOptions<'_> {
    fn default() -> Self {
        EraseOptions { radius: ERASER_RADIUS_PX, skip: None, visible: None }
    }
}

/// The ids of the 펜 strokes (only strokes are erased) that the eraser's move from `a` to `b` (image coordinates;
/// a == b for a tap) comes within `radius` px of, in z-order, for a slide rendered `box_w` × `box_h` px. A stroke whose
/// rect is out of reach is not decoded.
pub fn eraser_hits(items: &[AnnotationItem], a: ImagePoint, b: ImagePoint, box_w: f64, box_h: f64, opts: EraseOptions) -> Vec<String> {
    let positive = |v: f64| v > 0.;
    if !positive(box_w) || !positive(box_h) {
        return Vec::new();
    }
    let rx = opts.radius / box_w;
    let ry = opts.radius / box_h;
    let (x0, x1) = (a.x.min(b.x) - rx, a.x.max(b.x) + rx);
    let (y0, y1) = (a.y.min(b.y) - ry, a.y.max(b.y) + ry);
    let mut out = Vec::new();
    for item in items {
        let ItemKind::Ink { rect: r, width, pts } = &item.kind else { continue };
        if opts.skip.is_some_and(|skip| skip.contains(&item.id)) || opts.visible.is_some_and(|visible| !visible(item)) {
            continue;
        }
        if r.x > x1 || r.x + r.w < x0 || r.y > y1 || r.y + r.h < y0 {
            continue;
        }
        if ink_touches(&decode_ink_points(pts, r), *width, (a.x, a.y), (b.x, b.y), box_w, box_h, opts.radius) {
            out.push(item.id.clone());
        }
    }
    out
}

/// `ids` with `id` added (absent) or removed (present): Shift+click.
pub fn toggle_id(ids: &[String], id: &str) -> Vec<String> {
    if ids.iter().any(|x| x == id) {
        return ids.iter().filter(|x| *x != id).cloned().collect();
    }
    let mut out = ids.to_vec();
    out.push(id.to_string());
    out
}

/// `base` plus `more` (Shift+drag adds to the selection), without duplicates, in the order first seen. A set keeps it
/// linear: a marquee over thousands of 펜 strokes runs this every frame.
pub fn union_ids(base: &[String], more: &[String]) -> Vec<String> {
    let mut out = base.to_vec();
    let mut seen: HashSet<&str> = base.iter().map(String::as_str).collect();
    for id in more {
        if seen.insert(id.as_str()) {
            out.push(id.clone());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The pointer of a gesture (DESIGN §29)
// ---------------------------------------------------------------------------

/// What pressed (PointerEvent.pointerType). A pen tablet that arrives as mouse events is a Mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerKind {
    Mouse,
    Pen,
    Touch,
}

/// A finger: imprecise (TOUCH_HIT_SLOP_PX), it scrolls the slides by dragging, so a region needs a long press and an
/// unselected item is selected before it is moved. A pen is a mouse with a tip: precise, its drags start right away.
pub fn finger_pointer(kind: PointerKind) -> bool {
    kind == PointerKind::Touch
}

/// A pointer going down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerPress {
    pub pointer_id: i32,
    pub kind: PointerKind,
    /// The primary pointer of its kind (PointerEvent.isPrimary): a second finger is not.
    pub primary: bool,
    /// PointerEvent.button: 0 = the main button.
    pub button: i16,
}

/// Whether a press may start a gesture on the slides: the primary pointer, or any pen (put down after a palm it is
/// not the primary pointer), and of a mouse only the main button.
pub fn accepts_press(e: &PointerPress) -> bool {
    if !e.primary && e.kind != PointerKind::Pen {
        return false;
    }
    e.kind != PointerKind::Mouse || e.button == 0
}

/// What the viewer knows of the gesture a press or a move finds registered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldGesture {
    pub pointer_id: i32,
    pub kind: PointerKind,
    /// A 펜 stroke or an eraser drag (what it drew is kept when it ends unseen).
    pub stroke: bool,
    /// Live (a drag past its threshold, a long press that fired); a stroke always is.
    pub active: bool,
    /// The time stamp of its press: a move sent before it says nothing about its release.
    pub down_at: Option<f64>,
}

/// What a press does about the gesture already registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressOver {
    /// There is none.
    Start,
    /// A stroke whose release never arrived keeps what it drew; the press goes on.
    Finish,
    /// A gesture that is over, or that the hand started before the pen, goes with what it drew; the press goes on.
    Drop,
    /// A second finger on a finger's press that is not live yet (two fingers pinch): it goes, the press too.
    Cancel,
    /// The press is not for the slides (a palm or a second finger during a gesture); the gesture stays.
    Ignore,
}

/// A pointer that goes down is not down already, and there is one pen and one mouse: a press of the gesture's own
/// pointer, of a pen or of a mouse means the old gesture's contact has ended, so one lost release cannot make the
/// slides ignore the next press. A finger is the exception: a palm lands during a stroke, a second finger during a
/// drag; only the first finger of a new sequence (primary) says the old finger is gone.
pub fn press_over(current: Option<&HeldGesture>, e: &PointerPress) -> PressOver {
    let Some(current) = current else { return PressOver::Start };
    let over = if current.stroke { PressOver::Finish } else { PressOver::Drop };
    if e.pointer_id == current.pointer_id {
        return over;
    }
    if !finger_pointer(e.kind) {
        // What a finger or a palm began before the pen (a stroke under 손가락으로도 쓰기 too) is not the student's.
        return if e.kind == PointerKind::Pen && finger_pointer(current.kind) { PressOver::Drop } else { over };
    }
    if !finger_pointer(current.kind) {
        return PressOver::Ignore;
    }
    if e.primary {
        return over;
    }
    if current.active { PressOver::Ignore } else { PressOver::Cancel }
}

/// A pointer moving.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerMove {
    pub pointer_id: i32,
    pub kind: PointerKind,
    /// PointerEvent.buttons: 0 = none held.
    pub buttons: u16,
    pub pressure: f64,
    pub time_stamp: Option<f64>,
}

/// Whether a move shows that a gesture's contact ended without its release: the mouse that made it moves with no
/// button held, or the pen hovers (no button, no pressure; one pen, whatever its pointer id). A finger does not hover.
/// Not while the gesture's own contact is known to be down (`down`), nor by a move sent before the press: a hover can
/// arrive after the press of the stroke it preceded, which would end the stroke as a dot.
pub fn released_unseen(g: &HeldGesture, e: &PointerMove, down: bool) -> bool {
    if down || e.kind != g.kind || e.buttons != 0 {
        return false;
    }
    if let (Some(down_at), Some(t)) = (g.down_at, e.time_stamp)
        && t <= down_at
    {
        return false;
    }
    match e.kind {
        PointerKind::Mouse => e.pointer_id == g.pointer_id,
        PointerKind::Pen => e.pressure.is_nan() || e.pressure <= 0.,
        PointerKind::Touch => false,
    }
}

// ---------------------------------------------------------------------------
// The plan of a press
// ---------------------------------------------------------------------------

/// What was pressed: a selection handle, a question marker, or anything else (the items are hit-tested).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PressTarget {
    Handle(Handle),
    Marker,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressInput<'a> {
    /// The active tool (Select = the default 선택·첨부 state; the layer hidden counts as Select).
    pub tool: Tool,
    pub target: PressTarget,
    /// The item under the press (hit_test_items), or the handle's item.
    pub item: Option<&'a AnnotationItem>,
    /// The item is part of the selection already.
    pub selected: bool,
    /// A finger; a pen is a mouse here. Overridden by `pointer` when that is given.
    pub touch: bool,
    /// Shift held: an item is added to / taken out of the selection, a marquee adds to it.
    pub shift: bool,
    /// None: a finger when `touch`, else the mouse.
    pub pointer: Option<PointerKind>,
    /// PointerEvent.buttons: on a pen, the eraser end (32) or the barrel button (2) erases under 펜.
    pub buttons: u16,
    /// 손가락으로도 쓰기: under 펜 / 지우개 a finger writes / erases too (else it scrolls and zooms).
    pub finger_ink: bool,
}

impl Default for PressInput<'_> {
    fn default() -> Self {
        PressInput {
            tool: Tool::Select,
            target: PressTarget::Other,
            item: None,
            selected: false,
            touch: false,
            shift: false,
            pointer: None,
            buttons: 0,
            finger_ink: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PressPlan<'a> {
    Ignore,
    Resize { item: &'a AnnotationItem, handle: Handle },
    /// Select the item (part of the selection already, the selection stays: a drag then moves all of it); `moves` = a
    /// drag from here moves it (a text highlight is never moved; a finger first selects).
    Select { item: &'a AnnotationItem, moves: bool },
    /// Shift+click: add the item to the selection, or take it out. Nothing is moved.
    Toggle { item: &'a AnnotationItem },
    /// Draw with the tool (never Select, Marquee, Pen or Eraser) on empty area; `immediate` = live from the press (a
    /// click tool, or a finger).
    Draw { tool: Tool, immediate: bool },
    /// 범위 선택 on empty area: a drag selects what it crosses (`add`: on top of the selection); `immediate` on touch.
    Marquee { add: bool, immediate: bool },
    /// 텍스트 형광 pressed on a text highlight: a drag re-fits that item's words (a click selects it); `immediate` on touch.
    Redraw { item: &'a AnnotationItem, immediate: bool },
    /// No tool, empty area: the region gesture (mouse or pen: a drag; a finger: a long press then a drag).
    Region,
    /// 펜: a stroke is written from the press (over existing items too).
    Ink,
    /// 지우개 (or a pen's eraser end / barrel button under 펜): a drag removes the strokes it touches.
    Erase,
}

/// PointerEvent.buttons of a pen's eraser end (32) and barrel button (2).
const PEN_ERASE_BUTTONS: u16 = 32 | 2;

/// A memo is a card and a text highlight follows its words: neither has handles.
pub fn can_resize(item: &AnnotationItem) -> bool {
    !matches!(item.kind, ItemKind::Memo { .. } | ItemKind::TextHighlight { .. })
}

/// The plan of a press. Existing items come first whatever the tool (a highlight just drawn is moved or resized at
/// once, without picking a selection tool), a handle before its item, markers are buttons of their own; the one
/// exception is a text highlight under its own tool, which is re-dragged (dragging over words is how its extent
/// changes); drawing happens only on empty area; without a tool the empty area is the region (첨부) gesture. Under
/// 펜 / 지우개 the kind of pointer decides, over items too: a pen or the mouse writes / erases, a finger does nothing
/// (it scrolls, and a palm resting on the slide writes nothing) unless 손가락으로도 쓰기 is on.
pub fn press_plan<'a>(input: &PressInput<'a>) -> PressPlan<'a> {
    match input.target {
        PressTarget::Marker => return PressPlan::Ignore,
        PressTarget::Handle(handle) => {
            return match input.item {
                Some(item) if can_resize(item) => PressPlan::Resize { item, handle },
                _ => PressPlan::Ignore,
            };
        }
        PressTarget::Other => {}
    }
    let finger = input.pointer.map_or(input.touch, finger_pointer);
    if input.tool.is_ink() {
        if finger && !input.finger_ink {
            return PressPlan::Ignore;
        }
        if input.tool == Tool::Eraser || (input.pointer == Some(PointerKind::Pen) && (input.buttons & PEN_ERASE_BUTTONS) != 0) {
            return PressPlan::Erase;
        }
        return PressPlan::Ink;
    }
    if let Some(item) = input.item {
        if input.shift {
            return PressPlan::Toggle { item };
        }
        let text_highlight = matches!(item.kind, ItemKind::TextHighlight { .. });
        if text_highlight && input.tool == Tool::TextHighlight {
            return PressPlan::Redraw { item, immediate: finger };
        }
        // A text highlight is never moved (re-drag it with 텍스트 형광); a finger selects an unselected item first, so
        // it can still scroll.
        return PressPlan::Select { item, moves: !text_highlight && (input.selected || !finger) };
    }
    match input.tool {
        Tool::Marquee => PressPlan::Marquee { add: input.shift, immediate: finger },
        Tool::Select => PressPlan::Region,
        tool => PressPlan::Draw { tool, immediate: finger || tool.places_with_click() },
    }
}
