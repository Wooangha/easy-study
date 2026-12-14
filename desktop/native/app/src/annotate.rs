//! 필기 in the viewer (DESIGN §25, §29): the tools, what a press on a slide does (es_core::gesture::press_plan), the
//! selection and its colors and delete, typing in a text box or a memo. Existing items come first whatever the tool:
//! a press on one selects it and drags it (Shift adds it to the selection or takes it out); on empty area the tool
//! draws — 펜 writes, 지우개 removes the strokes it passes over, 형광펜 snaps to the text line, 텍스트 형광 fits the
//! words dragged over, 사각형 / 동그라미 / 텍스트 draw what is dragged (텍스트 and 메모 also with a click), 범위 선택
//! selects what its box crosses. A drag shows what it would write as it goes and writes it on release.

use std::collections::HashSet;
use std::sync::OnceLock;

use es_api::{AnnotationColor, AnnotationItem, AnnotationOp, ImagePoint, ItemKind, MarkerKey, MemoLink, RegionRect, SlideAnnotations};
use es_core::annotation_text::{
    FontFamily, MEMO_LINE_HEIGHT, MEMO_UI_FONT_PX, MemoShown, TEXT_FONTS, TEXT_LINE_HEIGHT, clamp_pt, font_family_of, memo_font_px, memo_size_pt, pt_to_size, size_to_pt,
    text_font_px, text_size_of,
};
use es_core::annotations::{
    Handle, ItemMove, ItemSeed, Tool, band_handles, cap_text, memo_at, memo_preview, move_items, new_annotation_id, new_item, new_memo, new_text_box,
    normalize_tag, rect_from_points, resize_rect, round_point, snap_band, suggest_tags, text_box_from_drag, text_box_is_click, with_link,
};
use es_core::gesture::{
    EraseOptions, HitOptions, MarqueeOptions, PressInput, PressPlan, PressTarget, eraser_hits, hit_test_items, marquee_select, outline_only, press_plan, slop_for,
    toggle_id, union_ids,
};
use es_core::ink::{InkPoint, NO_PRESSURE, ink_pieces};
use es_core::attachments::{MIN_REGION_PX, REGION_MENU_HEIGHT_PX, drag_moved, region_from_points};
use es_core::menu::{MenuPlaceInput, PxRect, PxSize, menu_max_width, place_item_menu, union_px};
use es_core::text_select::text_highlight_from_drag;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;

use crate::annotations::{now_iso, random_bytes};
use crate::layer::{self, Draft, Overlay, annot_color, ink_color, to_slide};
use crate::palette::{Tokens, tokens};
use crate::state::Pens;
use crate::viewer::{Viewer, ViewerEvent};

/// A drag shorter than this (px) is a click: no rectangle or circle is drawn.
const MIN_DRAG_PX: f32 = 4.;
/// A memo card's width: a quarter of the slide, within these bounds (the web's .memo-card).
const MEMO_MIN_W: f32 = 160.;
const MEMO_MAX_W: f32 = 320.;
/// A folded memo's pill: at most this wide.
const PILL_MAX_W: f32 = 200.;
/// The ink of text on a text box or a memo (the web's --annot-ink).
const TEXT_INK: u32 = 0x1c2230;

/// A gesture going on, on one slide.
pub enum Drag {
    Ink { slide: u32, points: Vec<InkPoint> },
    Erase { slide: u32, last: ImagePoint, hit: HashSet<String> },
    /// A band, a shape, a text box or a memo being placed; `redraw`: the text highlight re-fitted.
    Draw { slide: u32, tool: Tool, from: ImagePoint, to: ImagePoint, moved: bool, redraw: Option<String> },
    Move { slide: u32, from: ImagePoint, to: ImagePoint },
    Resize { slide: u32, id: String, handle: Handle, from: ImagePoint, to: ImagePoint },
    Marquee { slide: u32, from: ImagePoint, to: ImagePoint, keep: Vec<String> },
    /// 선택·첨부 on an empty part of a slide: a region for a question.
    Region { slide: u32, from: ImagePoint, to: ImagePoint },
}

impl Drag {
    fn slide(&self) -> u32 {
        match self {
            Drag::Ink { slide, .. }
            | Drag::Erase { slide, .. }
            | Drag::Draw { slide, .. }
            | Drag::Move { slide, .. }
            | Drag::Resize { slide, .. }
            | Drag::Marquee { slide, .. }
            | Drag::Region { slide, .. } => *slide,
        }
    }
}

/// Typing in a text box or a memo.
pub struct Editing {
    pub slide: u32,
    pub id: String,
    pub state: Entity<TextareaState>,
    /// The box or card being typed in: typing goes on while the focus stays inside it (its tag field, a button).
    pub card: FocusHandle,
    /// A memo's tag field and the slide number of its 연결 panel (a text box has neither), and whether that panel shows.
    pub tags: Option<Entity<InputState>>,
    pub link_slide: Option<Entity<InputState>>,
    pub linking: bool,
    _subscriptions: Vec<Subscription>,
}

/// The selected items, all on one slide.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub slide: u32,
    pub ids: Vec<String>,
}

fn image_point((x, y): (f64, f64)) -> ImagePoint {
    ImagePoint { x, y }
}

/// An update op.
fn update(id: &str, patch: serde_json::Value) -> AnnotationOp {
    let serde_json::Value::Object(patch) = patch else { unreachable!("a patch is an object") };
    AnnotationOp::Update { id: id.to_string(), patch }
}

/// The ops of moving the selected items by (dx, dy) as one group.
fn move_ops(doc: &SlideAnnotations, ids: &[String], dx: f64, dy: f64) -> Vec<AnnotationOp> {
    if dx == 0. && dy == 0. {
        return Vec::new();
    }
    let items: Vec<&AnnotationItem> = doc.items.iter().filter(|it| ids.contains(&it.id)).collect();
    move_items(&items, dx, dy)
        .into_iter()
        .map(|(id, m)| match m {
            ItemMove::Rect(rect) => update(&id, json!({ "rect": rect })),
            ItemMove::At(at) => update(&id, json!({ "at": at })),
        })
        .collect()
}

/// The item's rect, when it has one (not a text highlight or a memo).
fn rect_of(item: &AnnotationItem) -> Option<RegionRect> {
    match &item.kind {
        ItemKind::Highlight { rect } | ItemKind::Rect { rect } | ItemKind::Ellipse { rect } | ItemKind::Text { rect, .. } | ItemKind::Ink { rect, .. } => Some(*rect),
        ItemKind::TextHighlight { .. } | ItemKind::Memo { .. } => None,
    }
}

/// The handles of a selected item: a band's two ends, every side and corner of the rest that has a rect.
fn handles_of(item: &AnnotationItem) -> &'static [Handle] {
    match &item.kind {
        ItemKind::Highlight { rect } => band_handles(rect),
        _ if rect_of(item).is_some() => &Handle::ALL,
        _ => &[],
    }
}

/// The patch of dragging an item's `handle` by (dx, dy); a box as wide as its text no longer is once its width changes.
fn resize_patch(item: &AnnotationItem, handle: Handle, dx: f64, dy: f64) -> Option<serde_json::Value> {
    let rect = rect_of(item)?;
    let to = resize_rect(rect, handle, dx, dy, 0.005);
    if to == rect {
        return None;
    }
    Some(match &item.kind {
        ItemKind::Text { auto_width: Some(true), .. } if to.w != rect.w => json!({ "rect": to, "autoWidth": null }),
        _ => json!({ "rect": to }),
    })
}

/// A color's name (Texts.annot.colors).
fn color_name(c: AnnotationColor) -> &'static str {
    es_i18n::msg().annot.colors[match c {
        AnnotationColor::Yellow => 0,
        AnnotationColor::Green => 1,
        AnnotationColor::Pink => 2,
        AnnotationColor::Blue => 3,
        AnnotationColor::Black => 4,
        AnnotationColor::Red => 5,
    }]
}

/// The serif family a 명조 text box is set in: the first of the stack that is installed.
fn installed_family(stack: &'static [&'static str], cx: &App) -> Option<SharedString> {
    static FOUND: OnceLock<Option<SharedString>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let names = cx.text_system().all_font_names();
            stack.iter().find(|f| names.iter().any(|n| n == *f)).map(|f| SharedString::from(*f))
        })
        .clone()
}

impl Viewer {
    pub(crate) fn slide_doc(&self, slide: u32, cx: &App) -> Option<SlideAnnotations> {
        self.annotations.read(cx).slide(slide).cloned()
    }

    fn slide_bounds(&self, slide: u32) -> Option<Bounds<Pixels>> {
        self.bounds.borrow().get(&slide).copied()
    }

    pub(crate) fn aspect(&self) -> f64 {
        if self.doc.aspect_ratio > 0. { self.doc.aspect_ratio } else { 16. / 9. }
    }

    fn seed(&self, color: AnnotationColor, cx: &App) -> ItemSeed {
        let recorded_at = self.recorder.as_ref().and_then(|r| {
            let r = r.read(cx);
            es_core::recording::recorder::recorded_at_for(&r.snapshot, r.clock(), &self.doc.id)
        });
        ItemSeed { id: new_annotation_id(random_bytes()), color, created_at: now_iso(), recorded_at }
    }

    fn selected_on(&self, slide: u32) -> Vec<String> {
        self.selection.iter().filter(|s| s.slide == slide).flat_map(|s| s.ids.clone()).collect()
    }

    /// Chooses a tool; the active one again goes back to 선택.
    pub fn set_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        self.tool = if self.tool == tool { Tool::Select } else { tool };
        if self.tool.is_ink() {
            self.selection = None;
        }
        cx.notify();
    }

    pub fn set_pens(&mut self, pens: Pens, cx: &mut Context<Self>) {
        self.pens = pens;
        cx.emit(ViewerEvent::PensChanged(pens));
        cx.notify();
    }

    /// Writes ops to a slide (shown at once, undoable); false when nothing changed or a cap refused them.
    fn write(&mut self, slide: u32, ops: Vec<AnnotationOp>, cx: &mut Context<Self>) -> bool {
        !ops.is_empty() && self.annotations.update(cx, |a, cx| a.mutate(slide, ops, true, cx))
    }

    // ---- presses --------------------------------------------------------------------------------------------------

    /// A press on a slide (text boxes and memos take their own: press_item).
    pub(crate) fn annot_press(&mut self, slide: u32, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.region = None;
        let Some(bounds) = self.slide_bounds(slide) else { return };
        if self.pens.hidden {
            // 필기 hidden: 선택·첨부 still selects regions.
            if self.tool == Tool::Select {
                let raw = image_point(to_slide(bounds, event.position));
                let at = ImagePoint { x: raw.x.clamp(0., 1.), y: raw.y.clamp(0., 1.) };
                self.drag = Some(Drag::Region { slide, from: at, to: at });
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        self.end_editing(window, cx);
        let raw = image_point(to_slide(bounds, event.position));
        let p = round_point(raw);
        let doc = self.slide_doc(slide, cx).unwrap_or_else(|| es_core::annotation_store::empty(slide));
        let selected = self.selected_on(slide);
        // A handle of the one selected item, else the item under the press.
        let mut target = PressTarget::Other;
        let mut item = None;
        if let [id] = selected.as_slice()
            && let Some(it) = doc.items.iter().find(|it| &it.id == id)
            && let Some(rect) = rect_of(it)
            && let Some(&handle) = handles_of(it).iter().find(|&&h| layer::handle_bounds(bounds, &rect, h).contains(&event.position))
        {
            target = PressTarget::Handle(handle);
            item = Some(it);
        }
        if item.is_none() {
            let slop = slop_for(f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64, false);
            let outline = outline_only(&selected);
            item = hit_test_items(&doc.items, p, &slop, HitOptions { visible: None, outline: Some(&outline) });
        }
        let plan = press_plan(&PressInput {
            tool: self.tool,
            target,
            item,
            selected: item.is_some_and(|it| selected.contains(&it.id)),
            shift: event.modifiers.shift,
            ..Default::default()
        });
        match plan {
            PressPlan::Ignore => return,
            PressPlan::Resize { item, handle } => self.drag = Some(Drag::Resize { slide, id: item.id.clone(), handle, from: p, to: p }),
            PressPlan::Select { item, moves } => {
                if !selected.contains(&item.id) {
                    self.selection = Some(Selection { slide, ids: vec![item.id.clone()] });
                }
                if moves {
                    self.drag = Some(Drag::Move { slide, from: p, to: p });
                }
            }
            PressPlan::Toggle { item } => {
                let ids = toggle_id(&selected, &item.id);
                self.selection = (!ids.is_empty()).then_some(Selection { slide, ids });
            }
            PressPlan::Draw { tool, .. } => {
                self.selection = None;
                if matches!(tool, Tool::Highlight | Tool::TextHighlight) {
                    // The word boxes the band snaps to (asked for now: there by the release, mostly).
                    self.annotations.update(cx, |a, cx| a.text_layout(slide, cx));
                }
                self.drag = Some(Drag::Draw { slide, tool, from: p, to: p, moved: false, redraw: None });
            }
            PressPlan::Redraw { item, .. } => {
                self.annotations.update(cx, |a, cx| a.text_layout(slide, cx));
                self.drag = Some(Drag::Draw { slide, tool: Tool::TextHighlight, from: p, to: p, moved: false, redraw: Some(item.id.clone()) });
            }
            PressPlan::Marquee { add, .. } => {
                self.drag = Some(Drag::Marquee { slide, from: p, to: p, keep: if add { selected } else { Vec::new() } });
            }
            PressPlan::Region => {
                self.selection = None;
                let at = ImagePoint { x: raw.x.clamp(0., 1.), y: raw.y.clamp(0., 1.) };
                self.drag = Some(Drag::Region { slide, from: at, to: at });
            }
            PressPlan::Ink => {
                self.selection = None;
                self.drag = Some(Drag::Ink { slide, points: vec![InkPoint { x: raw.x.clamp(0., 1.), y: raw.y.clamp(0., 1.), p: NO_PRESSURE }] });
            }
            PressPlan::Erase => {
                self.selection = None;
                self.drag = Some(Drag::Erase { slide, last: raw, hit: HashSet::new() });
                self.erase_to(raw, cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A press on a text box or a memo: selects it and drags it; a press on the selected one types in it.
    pub(crate) fn press_item(&mut self, slide: u32, id: String, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.pens.hidden || self.editing.as_ref().is_some_and(|e| e.id == id) {
            return;
        }
        let Some(bounds) = self.slide_bounds(slide) else { return };
        let p = round_point(image_point(to_slide(bounds, event.position)));
        let selected = self.selected_on(slide);
        if event.modifiers.shift {
            self.end_editing(window, cx);
            let ids = toggle_id(&selected, &id);
            self.selection = (!ids.is_empty()).then_some(Selection { slide, ids });
        } else if selected == [id.clone()] {
            self.begin_editing(slide, id, window, cx);
        } else {
            self.end_editing(window, cx);
            if !selected.contains(&id) {
                self.selection = Some(Selection { slide, ids: vec![id] });
            }
            self.drag = Some(Drag::Move { slide, from: p, to: p });
        }
        cx.notify();
    }

    /// The pointer moved with a gesture going on.
    pub(crate) fn annot_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(slide) = self.drag.as_ref().map(Drag::slide) else { return };
        let Some(bounds) = self.slide_bounds(slide) else { return };
        let raw = image_point(to_slide(bounds, event.position));
        let p = round_point(raw);
        let width = f32::from(bounds.size.width).max(1.) as f64;
        let min = MIN_DRAG_PX as f64 / width;
        match &mut self.drag {
            Some(Drag::Ink { points, .. }) => {
                // Points closer than a quarter pixel add nothing.
                if points.last().is_none_or(|l| ((l.x - raw.x).powi(2) + (l.y - raw.y).powi(2)).sqrt() * width >= 0.25) {
                    points.push(InkPoint { x: raw.x.clamp(0., 1.), y: raw.y.clamp(0., 1.), p: NO_PRESSURE });
                }
            }
            Some(Drag::Erase { .. }) => self.erase_to(raw, cx),
            Some(Drag::Draw { from, to, moved, .. }) => {
                *to = p;
                *moved |= (from.x - p.x).abs() > min || (from.y - p.y).abs() > min;
            }
            Some(Drag::Move { to, .. }) | Some(Drag::Resize { to, .. }) | Some(Drag::Marquee { to, .. }) => *to = p,
            Some(Drag::Region { to, .. }) => *to = ImagePoint { x: raw.x.clamp(0., 1.), y: raw.y.clamp(0., 1.) },
            None => {}
        }
        cx.notify();
    }

    /// The strokes the eraser's move from its last point to `at` touches fade (removed on release).
    fn erase_to(&mut self, at: ImagePoint, cx: &mut Context<Self>) {
        let Some(Drag::Erase { slide, last, hit }) = &self.drag else { return };
        let (slide, from) = (*slide, *last);
        let Some(bounds) = self.slide_bounds(slide) else { return };
        let touched = match self.annotations.read(cx).slide(slide) {
            Some(doc) => {
                let (w, h) = (f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64);
                eraser_hits(&doc.items, from, at, w, h, EraseOptions { skip: Some(hit), ..Default::default() })
            }
            None => Vec::new(),
        };
        if let Some(Drag::Erase { last, hit, .. }) = &mut self.drag {
            *last = at;
            hit.extend(touched);
        }
    }

    /// The gesture ends: what it drew, moved or erased is written.
    pub(crate) fn annot_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        let slide = drag.slide();
        let doc = self.slide_doc(slide, cx).unwrap_or_else(|| es_core::annotation_store::empty(slide));
        match drag {
            Drag::Ink { points, .. } => {
                let (width, color) = (self.pens.ink_width, self.pens.ink_color);
                let ops = ink_pieces(&points, width, self.aspect())
                    .into_iter()
                    .map(|(rect, pts)| AnnotationOp::Add { item: new_item(self.seed(color, cx), ItemKind::Ink { rect, width, pts }) })
                    .collect();
                self.write(slide, ops, cx);
            }
            Drag::Erase { hit, .. } => {
                let ops = doc.items.iter().filter(|it| hit.contains(&it.id)).map(|it| AnnotationOp::Remove { id: it.id.clone() }).collect();
                self.write(slide, ops, cx);
            }
            Drag::Draw { tool, from, to, moved, redraw, .. } => self.place(slide, tool, from, to, moved, redraw, window, cx),
            Drag::Move { from, to, .. } => {
                let ids = self.selected_on(slide);
                self.write(slide, move_ops(&doc, &ids, to.x - from.x, to.y - from.y), cx);
            }
            Drag::Resize { id, handle, from, to, .. } => {
                if let Some(item) = doc.items.iter().find(|it| it.id == id)
                    && let Some(patch) = resize_patch(item, handle, to.x - from.x, to.y - from.y)
                {
                    self.write(slide, vec![update(&id, patch)], cx);
                }
            }
            Drag::Marquee { from, to, keep, .. } => {
                let area = rect_from_points(from, to, 0.);
                let crossed = marquee_select(&doc.items, &area, MarqueeOptions::default());
                let ids = union_ids(&keep, &crossed);
                self.selection = (!ids.is_empty()).then_some(Selection { slide, ids });
            }
            Drag::Region { from, to, .. } => {
                // A click (no drag) leaves nothing selected; a drag too small grows to MIN_REGION_PX.
                let size = self.slide_bounds(slide).map(|b| PxSize { width: f32::from(b.size.width) as f64, height: f32::from(b.size.height) as f64 });
                self.region = size.filter(|&size| drag_moved(from, to, size)).map(|size| (slide, region_from_points(from, to, size, MIN_REGION_PX)));
            }
        }
        cx.notify();
    }

    /// A drawing tool's release: the item it makes (a text box or a memo is typed in at once).
    #[allow(clippy::too_many_arguments)]
    fn place(&mut self, slide: u32, tool: Tool, from: ImagePoint, to: ImagePoint, moved: bool, redraw: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let color = self.pens.color;
        let m = &es_i18n::msg().annot;
        let kind = match tool {
            Tool::Highlight => {
                let layout = self.annotations.update(cx, |a, cx| a.text_layout(slide, cx));
                ItemKind::Highlight { rect: snap_band(from, to, layout.as_deref()) }
            }
            Tool::Rect | Tool::Ellipse if !moved => return,
            Tool::Rect => ItemKind::Rect { rect: rect_from_points(from, to, 0.01) },
            Tool::Ellipse => ItemKind::Ellipse { rect: rect_from_points(from, to, 0.01) },
            Tool::Text | Tool::Memo => {
                let item = match tool {
                    Tool::Text => new_text_box(self.seed(color, cx), text_box_from_drag(from, to), String::new(), text_box_is_click(from, to)),
                    _ => new_memo(self.seed(color, cx), memo_at(to)),
                };
                let id = item.id.clone();
                if self.write(slide, vec![AnnotationOp::Add { item }], cx) {
                    self.selection = Some(Selection { slide, ids: vec![id.clone()] });
                    self.begin_editing(slide, id, window, cx);
                }
                return;
            }
            Tool::TextHighlight => {
                if let Some(id) = &redraw
                    && !moved
                {
                    self.selection = Some(Selection { slide, ids: vec![id.clone()] });
                    return;
                }
                let Some(layout) = self.annotations.update(cx, |a, cx| a.text_layout(slide, cx)) else {
                    crate::toast::info(m.layout_pending, cx);
                    return;
                };
                let Some(fit) = text_highlight_from_drag(from, to, &layout) else {
                    crate::toast::info(m.no_text, cx);
                    return;
                };
                let text = cap_text(&fit.text);
                if let Some(id) = redraw {
                    let patch = json!({ "rects": fit.rects, "chars": [fit.chars.0, fit.chars.1], "engine": fit.engine, "text": text });
                    self.write(slide, vec![update(&id, patch)], cx);
                    return;
                }
                ItemKind::TextHighlight { rects: fit.rects, chars: fit.chars, engine: fit.engine, text }
            }
            Tool::Select | Tool::Marquee | Tool::Pen | Tool::Eraser => return,
        };
        self.write(slide, vec![AnnotationOp::Add { item: new_item(self.seed(color, cx), kind) }], cx);
    }

    // ---- the selection --------------------------------------------------------------------------------------------

    /// Delete: the selected items go (after a question when memos with text go with them).
    pub fn delete_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sel) = self.selection.clone() else { return };
        let Some(doc) = self.slide_doc(sel.slide, cx) else { return };
        let items: Vec<&AnnotationItem> = doc.items.iter().filter(|it| sel.ids.contains(&it.id)).collect();
        let memos = items.iter().filter(|it| matches!(&it.kind, ItemKind::Memo { text, .. } if !text.trim().is_empty())).count();
        let ops: Vec<AnnotationOp> = items.iter().map(|it| AnnotationOp::Remove { id: it.id.clone() }).collect();
        if memos == 0 {
            self.end_editing(window, cx);
            self.write(sel.slide, ops, cx);
            self.selection = None;
            cx.notify();
            return;
        }
        let m = &es_i18n::msg().annot;
        let (title, message) =
            if items.len() == 1 { (m.confirm_delete_memo.to_string(), None) } else { ((m.confirm_delete_title)(items.len()), Some((m.confirm_delete_message)(memos))) };
        let viewer = cx.entity().downgrade();
        crate::palette::confirm_deletion(window, cx, title, message.unwrap_or_default(), m.delete, move |window, cx| {
            let ops = ops.clone();
            let _ = viewer.update(cx, |v, cx| {
                v.end_editing(window, cx);
                v.write(sel.slide, ops, cx);
                v.selection = None;
                cx.notify();
            });
        });
    }

    /// A color for the selected items: strokes take the inks, everything else the four colors.
    pub fn recolor_selection(&mut self, color: AnnotationColor, cx: &mut Context<Self>) {
        let Some(sel) = self.selection.clone() else { return };
        let Some(doc) = self.slide_doc(sel.slide, cx) else { return };
        let ops = doc
            .items
            .iter()
            .filter(|it| sel.ids.contains(&it.id) && it.color != color)
            .filter(|it| {
                let palette: &[AnnotationColor] = if matches!(it.kind, ItemKind::Ink { .. }) { &es_api::INK_COLORS } else { &es_api::ANNOTATION_COLORS };
                palette.contains(&color)
            })
            .map(|it| update(&it.id, json!({ "color": color })))
            .collect();
        self.write(sel.slide, ops, cx);
    }

    /// A row of the 메모 tab: its slide shown, the memo selected and unfolded (once the slide is loaded).
    pub fn open_memo(&mut self, slide: u32, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        self.tool = Tool::Select;
        self.pens.hidden = false;
        self.go_to(slide, cx);
        self.selection = Some(Selection { slide, ids: vec![id.clone()] });
        self.opening = Some((slide, id));
        self.unfold_opening(cx);
        cx.notify();
    }

    pub(crate) fn unfold_opening(&mut self, cx: &mut Context<Self>) {
        let Some((slide, id)) = self.opening.clone() else { return };
        let Some(doc) = self.annotations.read(cx).slide(slide).cloned() else { return };
        self.opening = None;
        if let Some(item) = doc.items.iter().find(|it| it.id == id)
            && let ItemKind::Memo { collapsed: true, .. } = item.kind
        {
            self.write(slide, vec![update(&id, json!({ "collapsed": false }))], cx);
        }
    }

    pub fn deselect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        self.selection = None;
        cx.notify();
    }

    /// Esc: typing stops, then the selection goes, then the tool.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.region.is_some() {
            self.region = None;
        } else if self.editing.is_some() {
            self.end_editing(window, cx);
        } else if self.selection.is_some() {
            self.selection = None;
        } else {
            self.tool = Tool::Select;
        }
        cx.notify();
    }

    pub fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        if let Some((slide, _)) = self.annotations.update(cx, |a, cx| a.undo(cx)) {
            self.selection = None;
            self.bring_into_view(slide, cx);
        }
    }

    pub fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        if let Some((slide, _)) = self.annotations.update(cx, |a, cx| a.redo(cx)) {
            self.selection = None;
            self.bring_into_view(slide, cx);
        }
    }

    /// An undo on a slide out of view shows that slide.
    fn bring_into_view(&mut self, slide: u32, cx: &mut Context<Self>) {
        if slide.abs_diff(self.focused) > 1 {
            self.go_to(slide, cx);
        }
    }

    // ---- typing ---------------------------------------------------------------------------------------------------

    fn begin_editing(&mut self, slide: u32, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.slide_doc(slide, cx) else { return };
        let Some(item) = doc.items.iter().find(|it| it.id == id) else { return };
        let m = &es_i18n::msg().annot;
        let (text, placeholder) = match &item.kind {
            ItemKind::Text { text, .. } => (text.clone(), m.text_placeholder),
            ItemKind::Memo { text, .. } => (text.clone(), m.memo_placeholder),
            _ => return,
        };
        if let ItemKind::Memo { collapsed: true, .. } = item.kind {
            self.write(slide, vec![update(&id, json!({ "collapsed": false }))], cx);
        }
        let memo = matches!(item.kind, ItemKind::Memo { .. });
        let state = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 40).placeholder(placeholder).default_value(text));
        state.update(cx, |s, cx| s.focus(window, cx));
        let mut subscriptions = vec![cx.subscribe_in(&state, window, {
            let id = id.clone();
            move |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let text = cap_text(&state.read(cx).value());
                    this.write(slide, vec![update(&id, json!({ "text": text }))], cx);
                }
                InputEvent::Blur => this.blurred(window, cx),
                _ => {}
            }
        })];
        let (tags, link_slide) = if memo {
            self.annotations.update(cx, |a, cx| a.want_library_tags(cx));
            let tags = cx.new(|cx| InputState::new(window, cx).placeholder(m.tag_placeholder));
            let link_slide = cx.new(|cx| InputState::new(window, cx).default_value(slide.to_string()));
            subscriptions.push(cx.subscribe_in(&tags, window, {
                let id = id.clone();
                move |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        let typed = input.read(cx).value().to_string();
                        this.add_tag(slide, &id, &typed, cx);
                        input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    }
                    // A comma ends a tag too.
                    InputEvent::Change if input.read(cx).value().contains(',') => {
                        let typed = input.read(cx).value().to_string();
                        for part in typed.split(',') {
                            this.add_tag(slide, &id, part, cx);
                        }
                        input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    }
                    InputEvent::Change => cx.notify(),
                    InputEvent::Blur => this.blurred(window, cx),
                    _ => {}
                }
            }));
            subscriptions.push(cx.subscribe_in(&link_slide, window, {
                let id = id.clone();
                move |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        if let Ok(n) = input.read(cx).value().trim().parse::<u32>() {
                            this.add_link(slide, &id, MemoLink::Slide { slide: n.clamp(1, this.doc.page_count.max(1)) }, window, cx);
                        }
                    }
                    InputEvent::Blur => this.blurred(window, cx),
                    _ => {}
                }
            }));
            (Some(tags), Some(link_slide))
        } else {
            (None, None)
        };
        self.editing = Some(Editing { slide, id, state, card: cx.focus_handle(), tags, link_slide, linking: false, _subscriptions: subscriptions });
        cx.notify();
    }

    /// A field of the box or card lost the focus: typing ends once the focus is outside it (a moment later, when the
    /// focus has landed).
    fn blurred(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| {
            if this.editing.as_ref().is_some_and(|e| !e.card.contains_focused(window, cx)) {
                this.end_editing(window, cx);
            }
        });
    }

    fn memo_of(&self, slide: u32, id: &str, cx: &App) -> Option<(Vec<String>, Vec<MemoLink>)> {
        let doc = self.annotations.read(cx).slide(slide)?;
        doc.items.iter().find_map(|it| match &it.kind {
            ItemKind::Memo { tags, links, .. } if it.id == id => Some((tags.clone(), links.clone())),
            _ => None,
        })
    }

    /// A tag typed (or picked) for a memo: normalized, not twice, at most MAX_MEMO_TAGS.
    fn add_tag(&mut self, slide: u32, id: &str, raw: &str, cx: &mut Context<Self>) {
        let Some((mut tags, _)) = self.memo_of(slide, id, cx) else { return };
        let Some(tag) = normalize_tag(raw) else { return };
        if tags.contains(&tag) || tags.len() >= es_api::MAX_MEMO_TAGS {
            return;
        }
        tags.push(tag);
        self.write(slide, vec![update(id, json!({ "tags": tags }))], cx);
    }

    fn remove_tag(&mut self, slide: u32, id: &str, tag: &str, cx: &mut Context<Self>) {
        let Some((tags, _)) = self.memo_of(slide, id, cx) else { return };
        let tags: Vec<String> = tags.into_iter().filter(|t| t != tag).collect();
        self.write(slide, vec![update(id, json!({ "tags": tags }))], cx);
    }

    fn add_link(&mut self, slide: u32, id: &str, link: MemoLink, _window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, links)) = self.memo_of(slide, id, cx) else { return };
        match with_link(&links, link) {
            Some(links) => {
                self.write(slide, vec![update(id, json!({ "links": links }))], cx);
                if let Some(e) = &mut self.editing {
                    e.linking = false;
                }
            }
            None => crate::toast::error((es_i18n::msg().annot.too_many_links)(es_api::MAX_MEMO_LINKS), cx),
        }
    }

    fn remove_link(&mut self, slide: u32, id: &str, index: usize, cx: &mut Context<Self>) {
        let Some((_, mut links)) = self.memo_of(slide, id, cx) else { return };
        if index < links.len() {
            links.remove(index);
            self.write(slide, vec![update(id, json!({ "links": links }))], cx);
        }
    }

    /// A link chip's text, its tooltip and whether it can be followed.
    fn link_label(&self, link: &MemoLink) -> (String, String, bool) {
        let m = &es_i18n::msg().annot;
        match link {
            MemoLink::Slide { slide } => (format!("p.{slide}"), (es_i18n::msg().memos.go_to_slide)(*slide), true),
            MemoLink::Doc { doc_id, slide } => match self.lectures.iter().find(|(id, _)| id == doc_id) {
                Some((_, title)) => {
                    let page = slide.map(|s| format!(" · p.{s}")).unwrap_or_default();
                    (format!("{title}{page}"), (m.open_lecture)(title, *slide), true)
                }
                None => (m.deleted_lecture.to_string(), m.deleted_lecture.to_string(), false),
            },
            MemoLink::Recording { t, .. } => (es_core::recording::timeline::format_clock(*t), m.play_moment.to_string(), true),
        }
    }

    fn follow_link(&mut self, link: MemoLink, window: &mut Window, cx: &mut Context<Self>) {
        match link {
            MemoLink::Slide { slide } => {
                self.end_editing(window, cx);
                self.go_to(slide, cx);
            }
            MemoLink::Doc { doc_id, slide } => cx.emit(ViewerEvent::OpenLecture { doc_id, slide }),
            MemoLink::Recording { rid, t } => cx.emit(ViewerEvent::PlayRecording { rid, t }),
        }
    }

    /// Typing ends: an empty text box goes away.
    pub(crate) fn end_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        if let Some(doc) = self.slide_doc(editing.slide, cx)
            && let Some(item) = doc.items.iter().find(|it| it.id == editing.id)
            && let ItemKind::Text { text, .. } = &item.kind
            && text.trim().is_empty()
        {
            // Not an undo step of its own: the box never held anything.
            let op = AnnotationOp::Remove { id: editing.id.clone() };
            self.annotations.update(cx, |a, cx| a.mutate(editing.slide, vec![op], false, cx));
            self.selection = None;
        }
        if editing.card.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    // ---- drawing --------------------------------------------------------------------------------------------------

    /// What the canvas of a slide paints besides the items, and the document as a drag in progress would leave it.
    fn overlay(&self, slide: u32, doc: Option<&SlideAnnotations>, cx: &App) -> (Overlay, Option<SlideAnnotations>) {
        let mut overlay = Overlay { selected: self.selected_on(slide).into_iter().collect(), ..Default::default() };
        let mut shown = None;
        let color = self.pens.color;
        match &self.drag {
            Some(Drag::Ink { slide: s, points }) if *s == slide => {
                overlay.live = Some((layer::live_outline(points, self.pens.ink_width, self.aspect()), ink_color(self.pens.ink_color)));
            }
            Some(Drag::Erase { slide: s, hit, .. }) if *s == slide => overlay.erasing = hit.clone(),
            Some(Drag::Draw { slide: s, tool, from, to, moved, .. }) if *s == slide => {
                overlay.draft = match tool {
                    Tool::Highlight => {
                        let layout = self.annotations.read(cx).ready_layout(slide);
                        Some(Draft::Band(snap_band(*from, *to, layout.as_deref()), color))
                    }
                    Tool::TextHighlight => match self.annotations.read(cx).ready_layout(slide) {
                        Some(layout) if *moved => text_highlight_from_drag(*from, *to, &layout).map(|fit| Draft::Bands(fit.rects, color)),
                        _ => None,
                    },
                    Tool::Rect if *moved => Some(Draft::Rect(rect_from_points(*from, *to, 0.01), color)),
                    Tool::Ellipse if *moved => Some(Draft::Ellipse(rect_from_points(*from, *to, 0.01), color)),
                    Tool::Text if *moved => Some(Draft::Box(text_box_from_drag(*from, *to))),
                    _ => None,
                };
            }
            Some(Drag::Move { slide: s, from, to }) if *s == slide => {
                if let Some(doc) = doc {
                    let ops = move_ops(doc, &self.selected_on(slide), to.x - from.x, to.y - from.y);
                    shown = Some(es_core::annotations::applied(doc, &ops));
                }
            }
            Some(Drag::Resize { slide: s, id, handle, from, to }) if *s == slide => {
                if let Some(doc) = doc
                    && let Some(item) = doc.items.iter().find(|it| &it.id == id)
                    && let Some(patch) = resize_patch(item, *handle, to.x - from.x, to.y - from.y)
                {
                    shown = Some(es_core::annotations::applied(doc, &[update(id, patch)]));
                }
            }
            Some(Drag::Marquee { slide: s, from, to, .. }) | Some(Drag::Region { slide: s, from, to }) if *s == slide => {
                overlay.marquee = Some(rect_from_points(*from, *to, 0.))
            }
            _ => {}
        }
        (overlay, shown)
    }

    /// The 필기 of a slide over its image: the canvas (bands, outlines, strokes, the selection and its handles), then
    /// the text boxes and memos.
    pub(crate) fn render_layer(&self, slide: u32, width: Pixels, height: Pixels, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let bounds = self.bounds.clone();
        let hidden = self.pens.hidden;
        let held = self.annotations.read(cx).slide(slide);
        let (overlay, shown) = if hidden {
            let marquee = match &self.drag {
                Some(Drag::Region { slide: s, from, to }) if *s == slide => Some(rect_from_points(*from, *to, 0.)),
                _ => None,
            };
            (Overlay { marquee, ..Default::default() }, None)
        } else {
            self.overlay(slide, held, cx)
        };
        let mut doc = if hidden { None } else { shown.or_else(|| held.cloned()) };
        if let (Some(d), Some((rid, t))) = (doc.as_mut(), &self.replay) {
            d.items.retain(|it| es_core::annotations::replay_visible(it, Some((rid, *t))));
        }
        let accent = cx.theme().ring;
        let aspect = self.aspect();
        let ink = self.ink.clone();
        let handles = self
            .selection
            .as_ref()
            .filter(|s| s.slide == slide && s.ids.len() == 1 && self.drag.is_none() && self.editing.is_none())
            .and_then(|s| doc.as_ref()?.items.iter().find(|it| it.id == s.ids[0]))
            .and_then(|item| Some((rect_of(item)?, handles_of(item))));
        let painted = doc.clone();
        let mut out = vec![
            canvas(
                move |b, _, _| {
                    bounds.borrow_mut().insert(slide, b);
                },
                move |b, _, window, _| {
                    if let Some(doc) = &painted {
                        layer::paint(b, doc, aspect, &mut ink.borrow_mut(), &overlay, accent, window);
                    } else {
                        layer::paint(b, &es_core::annotation_store::empty(slide), aspect, &mut ink.borrow_mut(), &overlay, accent, window);
                    }
                    if let Some((rect, handles)) = &handles {
                        layer::paint_handles(b, rect, handles, accent, window);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        ];
        if let Some((s, rect)) = self.region
            && s == slide
            && self.drag.is_none()
        {
            out.push(self.region_menu(slide, rect, width, height, cx));
        }
        let Some(doc) = doc else { return out };
        let selected = self.selected_on(slide);
        out.extend(self.question_markers(slide, &doc, &selected, width, height, cx));
        if !selected.is_empty() && self.drag.is_none() {
            out.extend(self.render_item_menu(slide, &doc, &selected, width, height, cx));
        }
        for item in &doc.items {
            let is_selected = selected.contains(&item.id);
            let editing = self.editing.as_ref().filter(|e| e.slide == slide && e.id == item.id);
            match &item.kind {
                ItemKind::Text { .. } => out.push(self.text_box(slide, item, is_selected, editing, width, height, cx)),
                ItemKind::Memo { .. } => out.push(self.memo_card(slide, item, is_selected, editing, width, height, cx)),
                _ => {}
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn text_box(
        &self,
        slide: u32,
        item: &AnnotationItem,
        selected: bool,
        editing: Option<&Editing>,
        width: Pixels,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ItemKind::Text { rect, text, size, font, bold, auto_width } = &item.kind else { unreachable!("a text box") };
        let theme = cx.theme().clone();
        let color = annot_color(item.color);
        let font_px = px(text_font_px(*size, f32::from(height) as f64) as f32);
        let family = match font_family_of(*font) {
            FontFamily::App => None,
            FontFamily::AppMono => Some(theme.mono_font_family.clone()),
            FontFamily::Stack(stack) => installed_family(stack, cx),
        };
        let auto = auto_width.unwrap_or(false);
        let id = item.id.clone();
        let measured = self.measure_box(&item.id);
        div()
            .id(SharedString::from(format!("text-{}", item.id)))
            .child(measured)
            .absolute()
            .left(width * rect.x as f32)
            .top(height * rect.y as f32)
            .when(auto, |d| d.min_w(width * rect.w as f32).max_w(width * (1. - rect.x as f32)))
            .when(!auto, |d| d.w(width * rect.w as f32))
            .min_h(height * rect.h as f32)
            .px(px(3.))
            .py(px(1.))
            .rounded(px(3.))
            .border_1()
            .border_color(if selected { theme.ring } else { color.opacity(0.7) })
            .when(selected, |d| d.border_2().border_dashed())
            .bg(color.opacity(0.22))
            .text_color(rgb(TEXT_INK))
            .text_size(font_px)
            .line_height(font_px * TEXT_LINE_HEIGHT as f32)
            .when(bold.unwrap_or(false), |d| d.font_weight(FontWeight::BOLD))
            .when_some(family, |d, f| d.font_family(f))
            .cursor(if editing.is_some() { CursorStyle::IBeam } else { CursorStyle::PointingHand })
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.press_item(slide, id.clone(), e, window, cx)))
            .when_some(editing, |d, e| d.track_focus(&e.card))
            .map(|d| match editing {
                Some(e) => d.child(Textarea::new(&e.state).appearance(false)),
                None if text.is_empty() => d.child(div().text_color(theme.muted_foreground).child(es_i18n::msg().annot.text_placeholder)),
                None => d.when(auto, |d| d.whitespace_nowrap()).child(text.clone()),
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn memo_card(
        &self,
        slide: u32,
        item: &AnnotationItem,
        selected: bool,
        editing: Option<&Editing>,
        width: Pixels,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ItemKind::Memo { at, text, collapsed, size, tags, links, tutor, .. } = &item.kind else { unreachable!("a memo") };
        let dot = self.memo_question_dot(slide, &item.id, cx);
        let t = tokens(cx);
        let color = annot_color(item.color);
        let m = &es_i18n::msg().annot;
        // The web's .memo-card: tinted with its color, a border of it, a ring of the accent while selected.
        let (tint, edge) = (crate::palette::mix(color, t.surface, 0.28), crate::palette::mix(color, t.border, 0.7));
        let shadow = if selected {
            vec![
                BoxShadow { color: hsla(0., 0., 0., 0.14), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false },
                BoxShadow { color: t.accent, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: false },
            ]
        } else {
            vec![BoxShadow { color: hsla(0., 0., 0., 0.08), offset: point(px(0.), px(2.)), blur_radius: px(8.), spread_radius: px(0.), inset: false }]
        };
        let swatch = div().flex_none().size(px(10.)).rounded_full().bg(color).border_1().border_color(hsla(0., 0., 0., 0.14));
        let hidden = (!*tutor).then(|| div().flex_none().text_color(t.muted).child(Icon::new(IconName::EyeOff).size(px(14.))));
        let card_w = (width * 0.24).max(px(MEMO_MIN_W)).min(px(MEMO_MAX_W)).min(width);
        let top = height * at.y as f32;
        let font = px(memo_font_px(*size, MemoShown::Inline { slide_h: f32::from(height) as f64 }).unwrap_or(MEMO_UI_FONT_PX) as f32);
        let press = cx.listener({
            let id = item.id.clone();
            move |this, e: &MouseDownEvent, window, cx| this.press_item(slide, id.clone(), e, window, cx)
        });
        let stop = |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
        if *collapsed && editing.is_none() {
            // The web's .memo-card.is-collapsed: a pill of its dot, the start of the text, the tag count.
            let preview = memo_preview(text, 24);
            return h_flex()
                .id(SharedString::from(format!("memo-{}", item.id)))
                .child(self.measure_box(&item.id))
                .absolute()
                .left((width * at.x as f32).min(width - px(PILL_MAX_W)).max(px(0.)))
                .top(top)
                .max_w(px(PILL_MAX_W))
                .gap(px(6.))
                .pl(px(6.))
                .pr(px(10.))
                .py(px(2.))
                .rounded_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .bg(tint)
                .text_color(t.text)
                .border_1()
                .border_color(edge)
                .shadow(shadow)
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, press)
                .child(swatch)
                .child(div().min_w_0().truncate().child(if preview.is_empty() { m.memo_fallback.to_string() } else { preview }))
                .when(!tags.is_empty(), |d| d.child(div().flex_none().text_size(px(10.)).text_color(t.muted).child(format!("#{}", tags.len()))))
                .children(hidden)
                .children(dot)
                .into_any_element();
        }
        let fold = cx.listener({
            let id = item.id.clone();
            move |this, _: &ClickEvent, window, cx| {
                this.end_editing(window, cx);
                this.write(slide, vec![update(&id, json!({ "collapsed": true }))], cx);
            }
        });
        let toggle_tutor = cx.listener({
            let (id, tutor) = (item.id.clone(), *tutor);
            move |this, _: &ClickEvent, _, cx| {
                this.write(slide, vec![update(&id, json!({ "tutor": !tutor }))], cx);
            }
        });
        let attach = cx.listener({
            let item = item.clone();
            move |this, _: &ClickEvent, _, cx| cx.emit(ViewerEvent::AttachItems { slide, items: vec![item.clone()], ink: !this.pens.hidden })
        });
        let title = memo_preview(text, 40);
        let extras = self.memo_extras(slide, &item.id, tags, links, editing, cx);
        let (on, shown_tip) = (*tutor, if *tutor { m.tutor_shown_title } else { m.tutor_hidden_title });
        let attach_tip = es_i18n::msg().attach.memo_attach_title;
        div()
            .id(SharedString::from(format!("memo-{}", item.id)))
            .child(self.measure_box(&item.id))
            .absolute()
            .left((width * at.x as f32).min(width - card_w).max(px(0.)))
            .top(top)
            .w(card_w)
            .flex()
            .flex_col()
            .gap(px(4.))
            .pb(px(6.))
            .rounded(px(8.))
            .bg(tint)
            .border_1()
            .border_color(edge)
            .shadow(shadow)
            .text_size(px(13.))
            .text_color(t.text)
            .cursor(if editing.is_some() { CursorStyle::IBeam } else { CursorStyle::PointingHand })
            .on_mouse_down(MouseButton::Left, press)
            .when_some(editing, |d, e| d.track_focus(&e.card))
            .child(
                // .memo-head: the dot, 접기, the start of the text, hidden from the tutor, its questions.
                h_flex()
                    .gap(px(4.))
                    .min_h(px(26.))
                    .pt(px(4.))
                    .pr(px(4.))
                    .pl(px(8.))
                    .child(swatch)
                    .child(
                        div()
                            .id(SharedString::from(format!("fold-{}", item.id)))
                            .flex_none()
                            .px(px(2.))
                            .text_color(t.text_2)
                            .cursor_pointer()
                            .child(Icon::new(IconName::ChevronDown).size(px(13.)))
                            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(m.collapse_title).build(window, cx))
                            .on_mouse_down(MouseButton::Left, stop)
                            .on_click(fold),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_2)
                            .child(if title.is_empty() { m.memo_fallback.to_string() } else { title }),
                    )
                    .children(hidden)
                    .children(dot)
                    .child(self.memo_menu(slide, item, cx)),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .min_h(px(38.))
                    .text_size(font)
                    .line_height(font * MEMO_LINE_HEIGHT as f32)
                    .text_color(t.text)
                    .map(|d| match editing {
                        // The editor insets its text by the kit's 10 × 8 px: taken back, the text stays where it was shown.
                        Some(e) => d.child(Textarea::new(&e.state).appearance(false).mx(px(-10.)).my(px(-8.))),
                        None if text.is_empty() => d.child(div().text_color(t.muted).child(m.memo_placeholder)),
                        None => d.child(text.clone()),
                    }),
            )
            .children(extras)
            .child(
                // .memo-foot: 튜터에게 보이기 (green while on) and 첨부.
                h_flex()
                    .gap(px(4.))
                    .pl(px(8.))
                    .pr(px(6.))
                    .cursor(CursorStyle::Arrow)
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("memo-eye-{}", item.id)))
                            .flex_none()
                            .gap(px(4.))
                            .h(px(22.))
                            .pl(px(6.))
                            .pr(px(8.))
                            .rounded_full()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .map(|d| {
                                if on {
                                    d.bg(t.ok_soft).text_color(t.ok)
                                } else {
                                    d.text_color(t.muted).hover(move |s| s.bg(t.surface_2).text_color(t.text_2))
                                }
                            })
                            .child(Icon::new(if on { IconName::Eye } else { IconName::EyeOff }).size(px(14.)))
                            .child(m.tutor_show)
                            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(shown_tip).build(window, cx))
                            .on_mouse_down(MouseButton::Left, stop)
                            .on_click(toggle_tutor),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("memo-attach-{}", item.id)))
                            .flex_none()
                            .gap(px(4.))
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(8.))
                            .text_size(px(11.))
                            .text_color(t.muted)
                            .whitespace_nowrap()
                            .cursor_pointer()
                            .hover(move |s| s.text_color(t.text_2))
                            .child(Icon::new(IconName::Paperclip).size(px(12.)))
                            .child(es_i18n::msg().attach.menu_attach)
                            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(attach_tip).build(window, cx))
                            .on_mouse_down(MouseButton::Left, stop)
                            .on_click(attach),
                    ),
            )
            .into_any_element()
    }

    /// ⋯ of a memo's head (the web's memo menu): 질문에 첨부, 슬라이드·강의 연결, 지금 재생 위치 연결 while a recording
    /// plays, 튜터에게 숨기기 / 보이기, 접기, 메모 삭제.
    fn memo_menu(&self, slide: u32, item: &AnnotationItem, cx: &mut Context<Self>) -> AnyElement {
        let ItemKind::Memo { tutor, .. } = &item.kind else { return div().into_any_element() };
        let t = tokens(cx);
        let (viewer, item, tutor) = (cx.entity().downgrade(), item.clone(), *tutor);
        let playhead = self.playhead.clone();
        let button = div()
            .id(SharedString::from(format!("memo-menu-{}", item.id)))
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .text_color(t.text_2)
            .cursor_pointer()
            .hover(move |s| s.bg(t.surface_2).border_color(t.border_strong))
            .child(Icon::new(IconName::Ellipsis).size(px(14.)));
        let menu = crate::chat_panel::Trigger::new(button, t.surface_2, t.border_strong)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
                let m = &es_i18n::msg().annot;
                let id = item.id.clone();
                let act = |f: Box<MemoAct>| {
                    let viewer = viewer.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let _ = viewer.update(cx, |v, cx| f(v, window, cx));
                    }
                };
                let attached = item.clone();
                let mut menu = menu.min_w(px(200.)).max_w(px(340.));
                menu = menu
                    .item(crate::palette::menu_item(Some(IconName::Paperclip), m.memo_menu_attach, Some(m.memo_menu_attach_hint), false).on_click(act(Box::new(
                        move |v, _, cx| cx.emit(ViewerEvent::AttachItems { slide, items: vec![attached.clone()], ink: !v.pens.hidden }),
                    ))))
                    .item(crate::palette::menu_item(Some(IconName::Link), m.memo_menu_link, None::<SharedString>, false).on_click(act(Box::new({
                        let id = id.clone();
                        move |v, window, cx| {
                            v.begin_editing(slide, id.clone(), window, cx);
                            if let Some(e) = &mut v.editing {
                                e.linking = true;
                            }
                            cx.notify();
                        }
                    }))));
                if let Some((rid, at)) = playhead.clone() {
                    let clock = es_core::recording::timeline::format_clock(at);
                    menu = menu.item(crate::palette::menu_item(Some(IconName::Mic), (m.menu_link_now)(&clock), None::<SharedString>, false).on_click(act(Box::new({
                        let id = id.clone();
                        move |v, window, cx| {
                            let link = MemoLink::Recording { rid: rid.clone(), t: (at * 1000.).round() / 1000. };
                            v.add_link(slide, &id, link, window, cx);
                        }
                    }))));
                }
                menu.item(crate::palette::menu_item(None, if tutor { m.tutor_hide } else { m.tutor_show }, None::<SharedString>, false).on_click(act(Box::new({
                    let id = id.clone();
                    move |v, _, cx| {
                        v.write(slide, vec![update(&id, json!({ "tutor": !tutor }))], cx);
                    }
                }))))
                .item(crate::palette::menu_item(None, m.collapse, None::<SharedString>, false).on_click(act(Box::new({
                    let id = id.clone();
                    move |v, window, cx| {
                        v.end_editing(window, cx);
                        v.write(slide, vec![update(&id, json!({ "collapsed": true }))], cx);
                    }
                }))))
                .item(crate::palette::menu_item(None, m.memo_delete, None::<SharedString>, true).on_click(act(Box::new({
                    let id = id.clone();
                    move |v, window, cx| {
                        v.selection = Some(Selection { slide, ids: vec![id.clone()] });
                        v.delete_selection(window, cx);
                    }
                }))))
            });
        // The press opens the menu (its trigger sees it first) and goes no further: the card would take it.
        div().flex_none().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu).into_any_element()
    }

    /// The question marker of a memo asked about (in its header, or on its pill): a dot (the count when more than
    /// one) that opens the last question; its tooltip lists them.
    fn memo_question_dot(&self, slide: u32, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        use es_core::annotations::markers::derive_markers;
        let notes = self.qa_notes.as_deref().filter(|_| self.markers_shown)?;
        let doc = self.slide_doc(slide, cx)?;
        let marker = derive_markers(Some(notes), |s| (s == slide).then_some(&doc), true)
            .remove(&slide)?
            .into_iter()
            .find(|m| m.item_id.as_deref() == Some(id))?;
        let a = &es_i18n::msg().annot;
        let mut tip = vec![(a.marker_title)(marker.count())];
        tip.extend(marker.questions.iter().take(5).map(|q| format!("· {} ({})", q.label.as_deref().unwrap_or(a.marker_no_text), es_i18n::format_time(&q.created_at))));
        if marker.count() > 5 {
            tip.push((a.marker_more)(marker.count() - 5));
        }
        let tip = tip.join("\n");
        let (sid, mid) = (marker.key.session_id.clone(), marker.key.message_id.clone());
        let ink = hsla(229. / 360., 0.9, 0.63, 1.);
        let mark = if marker.count() > 1 {
            div().h(px(15.)).min_w(px(15.)).px(px(3.)).rounded_full().bg(ink).text_color(white()).text_size(px(10.)).font_weight(FontWeight::BOLD).flex().items_center().justify_center().child(marker.count().to_string())
        } else {
            div().size(px(8.)).rounded_full().bg(ink)
        };
        Some(
            div()
                .id(SharedString::from(format!("memo-qa-{id}")))
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ViewerEvent::OpenQa { session_id: sid.clone(), message_id: mid.clone() })))
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
                .child(mark.border_1().border_color(white()))
                .into_any_element(),
        )
    }

    /// A memo's tags and links under its text (a link chip is followed by a click); while the memo is being edited,
    /// a × on each, the tag field with its suggestions and 연결 with its panel (a slide of this lecture, or another
    /// lecture).
    fn memo_extras(&self, slide: u32, id: &str, tags: &[String], links: &[MemoLink], editing: Option<&Editing>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editing = editing.filter(|e| e.tags.is_some());
        if tags.is_empty() && links.is_empty() && editing.is_none() {
            return None;
        }
        let m = &es_i18n::msg().annot;
        let theme = cx.theme().clone();
        let stop = |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
        let on = editing.is_some();
        let mut tag_row: Vec<AnyElement> = Vec::new();
        // A tag: the accent on its soft tint, in a pill (web `.memo-tag`).
        let colors = tokens(cx);
        for tag in tags {
            let (t, memo) = (tag.clone(), id.to_string());
            tag_row.push(
                h_flex()
                    .px(px(6.))
                    .gap(px(2.))
                    .rounded_full()
                    .bg(colors.accent_soft)
                    .text_color(colors.accent)
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(format!("#{tag}"))
                    .when(on, |c| {
                        c.child(
                            div()
                                .id(SharedString::from(format!("tag-x-{id}-{tag}")))
                                .pl(px(2.))
                                .cursor_pointer()
                                .child(Icon::new(IconName::Close).size(px(11.)))
                                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(m.tag_remove_title).build(window, cx))
                                .on_mouse_down(MouseButton::Left, stop)
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_tag(slide, &memo, &t, cx))),
                        )
                    })
                    .into_any_element(),
            );
        }
        let tag_input = editing.and_then(|e| e.tags.clone()).filter(|_| tags.len() < es_api::MAX_MEMO_TAGS);
        if let Some(input) = &tag_input {
            tag_row.push(div().min_w(px(72.)).flex_1().child(Input::new(input).xsmall()).into_any_element());
        }
        let typed = tag_input.as_ref().map(|i| i.read(cx).value().to_string()).unwrap_or_default();
        let suggestions = if typed.trim().is_empty() { Vec::new() } else { suggest_tags(&typed, &self.annotations.read(cx).tag_candidates(), tags, 8) };
        let suggestion_row: Vec<AnyElement> = suggestions
            .into_iter()
            .map(|tag| {
                let memo = id.to_string();
                Button::new(SharedString::from(format!("tag-pick-{id}-{tag}")))
                    .xsmall()
                    .outline()
                    .label(format!("#{tag}"))
                    .on_mouse_down(MouseButton::Left, stop)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.add_tag(slide, &memo, &tag, cx);
                        if let Some(input) = this.editing.as_ref().and_then(|e| e.tags.clone()) {
                            input.update(cx, |s, cx| {
                                s.set_value(String::new(), window, cx);
                                s.focus(window, cx);
                            });
                        }
                    }))
                    .into_any_element()
            })
            .collect();
        let mut link_row: Vec<AnyElement> = Vec::new();
        for (i, link) in links.iter().enumerate() {
            let (label, title, can) = self.link_label(link);
            let icon = match link {
                MemoLink::Slide { .. } => None,
                MemoLink::Doc { .. } => Some(IconName::BookOpen),
                MemoLink::Recording { .. } => Some(IconName::Mic),
            };
            let (go, memo) = (link.clone(), id.to_string());
            // The web's .memo-link: a pill of the link (the accent; dimmed when it leads nowhere) and its ×.
            link_row.push(
                h_flex()
                    .overflow_hidden()
                    .rounded_full()
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface)
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("link-{id}-{i}")))
                            .max_w(px(180.))
                            .gap(px(3.))
                            .px(px(6.))
                            .py(px(1.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if can { colors.accent } else { colors.muted })
                            .when_some(icon, |b, icon| b.child(Icon::new(icon).size(px(11.))))
                            .child(div().min_w_0().truncate().child(label))
                            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(window, cx))
                            .on_mouse_down(MouseButton::Left, stop)
                            .when(can, |b| b.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.follow_link(go.clone(), window, cx)))),
                    )
                    .when(on, |c| {
                        c.child(
                            div()
                                .id(SharedString::from(format!("link-x-{id}-{i}")))
                                .px(px(5.))
                                .text_color(colors.muted)
                                .cursor_pointer()
                                .child(Icon::new(IconName::Close).size(px(11.)))
                                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(m.remove_link_title).build(window, cx))
                                .on_mouse_down(MouseButton::Left, stop)
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_link(slide, &memo, i, cx))),
                        )
                    })
                    .into_any_element(),
            );
        }
        if on {
            link_row.push(
                Button::new(SharedString::from(format!("link-add-{id}")))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Link)
                    .label(m.link)
                    .tooltip(m.link_title)
                    .selected(editing.is_some_and(|e| e.linking))
                    .on_mouse_down(MouseButton::Left, stop)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(e) = &mut this.editing {
                            e.linking = !e.linking;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let panel = editing.filter(|e| e.linking).and_then(|e| e.link_slide.clone()).map(|input| {
            let memo = id.to_string();
            let pick_slide = cx.listener({
                let (input, memo) = (input.clone(), memo.clone());
                move |this, _: &ClickEvent, window, cx| {
                    if let Ok(n) = input.read(cx).value().trim().parse::<u32>() {
                        this.add_link(slide, &memo, MemoLink::Slide { slide: n.clamp(1, this.doc.page_count.max(1)) }, window, cx);
                    }
                }
            });
            let others: Vec<AnyElement> = self
                .lectures
                .iter()
                .map(|(doc_id, title)| {
                    let (doc_id, memo) = (doc_id.clone(), memo.clone());
                    div()
                        .id(SharedString::from(format!("link-doc-{doc_id}")))
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .truncate()
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(theme.accent))
                        .child(title.clone())
                        .on_mouse_down(MouseButton::Left, stop)
                        .on_click(cx.listener(move |this, _, window, cx| this.add_link(slide, &memo, MemoLink::Doc { doc_id: doc_id.clone(), slide: None }, window, cx)))
                        .into_any_element()
                })
                .collect();
            v_flex()
                .gap_1()
                .p_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(div().text_color(theme.muted_foreground).child(m.this_lecture))
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().w(px(64.)).child(Input::new(&input).xsmall()))
                        .child(Button::new(SharedString::from(format!("link-slide-{id}"))).xsmall().primary().label(m.link).on_mouse_down(MouseButton::Left, stop).on_click(pick_slide)),
                )
                .child(div().text_color(theme.muted_foreground).child(m.other_lecture))
                .map(|p| {
                    if others.is_empty() {
                        p.child(div().text_color(theme.muted_foreground).child(m.no_others))
                    } else {
                        p.child(div().id(SharedString::from(format!("link-docs-{id}"))).max_h(px(120.)).overflow_y_scroll().child(v_flex().children(others)))
                    }
                })
        });
        Some(
            v_flex()
                .px(px(8.))
                .gap(px(4.))
                .text_size(px(11.))
                .text_color(colors.text)
                .cursor(CursorStyle::Arrow)
                .when(!tag_row.is_empty(), |c| c.child(h_flex().flex_wrap().items_center().gap_1().children(tag_row)))
                .when(!suggestion_row.is_empty(), |c| c.child(h_flex().flex_wrap().gap_1().children(suggestion_row)))
                .when(!link_row.is_empty(), |c| c.child(h_flex().flex_wrap().items_center().gap_1().children(link_row)))
                .children(panel)
                .into_any_element(),
        )
    }

    /// An element over a text box or a memo that records where it was drawn (the item menu is placed by it).
    fn measure_box(&self, id: &str) -> impl IntoElement {
        let (boxes, id) = (self.item_boxes.clone(), id.to_string());
        canvas(
            move |b, window, _| {
                if boxes.borrow_mut().insert(id.clone(), b) != Some(b) {
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The menu of the selected items (the web's ItemMenu), placed by es_core::menu from the items' boxes as drawn:
    /// below them when the visible viewer has room, else above, inside the slide sideways. The colors (the inks and
    /// widths for 펜 strokes; none for strokes mixed with other items), a text box's size, font and bold, a memo's
    /// size, 튜터에게 보이기 and 접기, 삭제, ×.
    /// 질문 표시 (DESIGN §25): a region asked about is tinted with a bar on its left and a "Q" label (with the count when
    /// several questions share it); a drawn item asked about gets a dot at its top-right corner (not while selected:
    /// its handles are there; not a memo). Hover lists the questions; a click opens the newest in the chat; a
    /// right-click hides the marker (the Q&A stays).
    fn question_markers(&self, slide: u32, doc: &SlideAnnotations, selected: &[String], width: Pixels, height: Pixels, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use es_core::annotations::markers::{RegionLabelPlace, derive_markers, region_label_place, region_label_width};
        let Some(notes) = self.qa_notes.as_deref().filter(|_| self.markers_shown) else { return Vec::new() };
        let markers = derive_markers(Some(notes), |s| (s == slide).then_some(doc), true).remove(&slide).unwrap_or_default();
        let (w, h) = (f32::from(width) as f64, f32::from(height) as f64);
        let ink = hsla(229. / 360., 0.9, 0.63, 1.);
        let strong = hsla(228. / 360., 0.73, 0.55, 1.);
        let soft = hsla(230. / 360., 1., 0.97, 1.);
        let a = &es_i18n::msg().annot;
        let mut under = Vec::new();
        let mut over = Vec::new();
        for (i, m) in markers.iter().enumerate() {
            if m.item_type == Some("memo") || m.item_id.as_ref().is_some_and(|id| selected.contains(id)) {
                continue;
            }
            let mut tip = vec![(a.marker_title)(m.count())];
            tip.extend(m.questions.iter().take(5).map(|q| format!("· {} ({})", q.label.as_deref().unwrap_or(a.marker_no_text), es_i18n::format_time(&q.created_at))));
            if m.count() > 5 {
                tip.push((a.marker_more)(m.count() - 5));
            }
            tip.push(a.marker_hint.to_string());
            let tip = tip.join("\n");
            let (sid, mid) = (m.key.session_id.clone(), m.key.message_id.clone());
            let keys: Vec<MarkerKey> = m.questions.iter().map(|q| q.key.clone()).collect();
            let r = m.rect;
            let button = div()
                .id(SharedString::from(format!("qa-{slide}-{i}")))
                .absolute()
                .cursor(CursorStyle::PointingHand)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ViewerEvent::OpenQa { session_id: sid.clone(), message_id: mid.clone() })))
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        let ops = keys.iter().map(|key| AnnotationOp::HideMarker { key: key.clone() }).collect();
                        this.write(slide, ops, cx);
                    }),
                )
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx));
            if m.item_id.is_some() {
                // A dot centred on the item's top-right corner, in a 20 px target.
                let (cx_, cy_) = ((r.x + r.w).min(0.99) * w, r.y.max(0.01) * h);
                let mark = if m.count() > 1 {
                    div().h(px(15.)).min_w(px(15.)).px(px(3.)).rounded_full().bg(ink).text_color(white()).text_size(px(10.)).font_weight(FontWeight::BOLD).flex().items_center().justify_center().child(m.count().to_string())
                } else {
                    div().size(px(8.)).rounded_full().bg(ink)
                };
                over.push(
                    button
                        .left(px((cx_ - 10.) as f32))
                        .top(px((cy_ - 10.) as f32))
                        .size(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark.border_2().border_color(white()).shadow_sm())
                        .into_any_element(),
                );
                continue;
            }
            under.push(div().absolute().left(px((r.x * w) as f32)).top(px((r.y * h) as f32)).w(px((r.w * w) as f32)).h(px((r.h * h) as f32)).rounded(px(2.)).bg(ink.opacity(0.07)).into_any_element());
            under.push(
                div().absolute().left(px(((r.x * w) - 5.).max(0.) as f32)).top(px((r.y * h) as f32)).w(px(3.)).h(px((r.h * h) as f32)).rounded(px(2.)).bg(ink.opacity(0.8)).into_any_element(),
            );
            let label_w = region_label_width(m.count());
            let (left, top) = match region_label_place(&r, m.count(), w, h) {
                RegionLabelPlace::Left => (r.x * w - 8. - label_w, r.y * h),
                RegionLabelPlace::Above => ((r.x * w - 5.).max(0.), r.y * h - 18.),
                RegionLabelPlace::Inside => (r.x * w + 4., r.y * h + 3.),
            };
            over.push(
                button
                    .left(px(left as f32))
                    .top(px(top as f32))
                    .h(px(16.))
                    .min_w(px(17.))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .rounded_full()
                    .bg(soft)
                    .border_1()
                    .border_color(ink.opacity(0.25))
                    .text_color(strong)
                    .text_size(px(11.))
                    .font_weight(FontWeight::BOLD)
                    .hover(move |s| s.bg(strong).text_color(white()))
                    .child("Q")
                    .when(m.count() > 1, |b| b.child(div().font_weight(FontWeight::SEMIBOLD).child(m.count().to_string())))
                    .into_any_element(),
            );
        }
        under.extend(over);
        under
    }

    /// The selected region (dashed) and its menu: 첨부, 이 부분 설명해줘, 취소.
    fn region_menu(&self, slide: u32, rect: RegionRect, width: Pixels, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let t = tokens(cx);
        let a = &es_i18n::msg().attach;
        let (w, h) = (f32::from(width) as f64, f32::from(height) as f64);
        let (top, bottom) = (rect.y * h, (rect.y + rect.h) * h);
        // Under it when the slide has room there, else over it, else inside its bottom edge.
        let need = REGION_MENU_HEIGHT_PX + 8.;
        let menu_top = if h - bottom >= need {
            bottom + 6.
        } else if top >= need {
            top - REGION_MENU_HEIGHT_PX - 2.
        } else {
            bottom - REGION_MENU_HEIGHT_PX - 4.
        };
        let ask = a.explain_region;
        div()
            .absolute()
            .left(px((rect.x * w) as f32))
            .top(px(top as f32))
            .w(px((rect.w * w) as f32))
            .h(px((rect.h * h) as f32))
            .border_2()
            .border_dashed()
            .border_color(theme.ring)
            .bg(theme.ring.opacity(0.08))
            .child(
                h_flex()
                    .id("region-menu")
                    .absolute()
                    .left_0()
                    .top(px((menu_top - top) as f32))
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface)
                    .shadow_lg()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        menu_btn("region-attach", Some(IconName::Paperclip), Some(a.menu_attach.into()), t.text, t.surface_2)
                            .tooltip(tip(a.menu_attach_title))
                            .on_click(cx.listener(move |this, _, _, cx| this.use_region(slide, rect, false, cx))),
                    )
                    .child(
                        menu_btn("region-ask", Some(IconName::MessageCircle), Some(ask.into()), t.accent, t.accent_soft)
                            .tooltip(tip((a.menu_ask_title)(ask)))
                            .on_click(cx.listener(move |this, _, _, cx| this.use_region(slide, rect, true, cx))),
                    )
                    .child(menu_close("region-cancel", &t).tooltip(tip(a.menu_cancel)).on_click(cx.listener(|this, _, _, cx| {
                        this.region = None;
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    /// The region goes to the chat: attached, or asked about at once.
    pub fn use_region(&mut self, slide: u32, rect: RegionRect, ask: bool, cx: &mut Context<Self>) {
        self.region = None;
        cx.emit(ViewerEvent::Region { slide, rect, ask, ink: !self.pens.hidden });
        cx.notify();
    }

    fn render_item_menu(&self, slide: u32, doc: &SlideAnnotations, ids: &[String], width: Pixels, height: Pixels, cx: &mut Context<Self>) -> Option<AnyElement> {
        let items: Vec<&AnnotationItem> = doc.items.iter().filter(|it| ids.contains(&it.id)).collect();
        if items.is_empty() {
            return None;
        }
        let slide_bounds = self.slide_bounds(slide)?;
        let (w, h) = (f32::from(width) as f64, f32::from(height) as f64);
        let origin = slide_bounds.origin;
        let rel = |b: Bounds<Pixels>| PxRect {
            left: f32::from(b.origin.x - origin.x) as f64,
            top: f32::from(b.origin.y - origin.y) as f64,
            right: f32::from(b.origin.x + b.size.width - origin.x) as f64,
            bottom: f32::from(b.origin.y + b.size.height - origin.y) as f64,
        };
        let boxes: Vec<PxRect> = items
            .iter()
            .map(|it| match (&it.kind, self.item_boxes.borrow().get(&it.id)) {
                (ItemKind::Text { .. } | ItemKind::Memo { .. }, Some(b)) => rel(*b),
                _ => {
                    let r = es_core::annotations::item_bounds(it);
                    PxRect { left: r.x * w, top: r.y * h, right: (r.x + r.w) * w, bottom: (r.y + r.h) * h }
                }
            })
            .collect();
        let item_box = union_px(&boxes)?;
        let slide_box = PxRect { left: 0., top: 0., right: w, bottom: h };
        let view = rel(self.scroller_bounds());
        let max_w = menu_max_width(&slide_box, &view);
        let measured = self.menu_size.get();
        let place = place_item_menu(&MenuPlaceInput {
            item: item_box,
            slide: slide_box,
            view,
            menu: PxSize { width: (f32::from(measured.width) as f64).min(max_w), height: f32::from(measured.height) as f64 },
            outside: items.iter().any(|it| matches!(it.kind, ItemKind::Memo { .. })),
        });

        let t = tokens(cx);
        let dark = cx.theme().mode.is_dark();
        let m = &es_i18n::msg().annot;
        let single = (items.len() == 1).then(|| items[0]);
        let many = items.len() > 1;
        let strokes = items.iter().filter(|it| matches!(it.kind, ItemKind::Ink { .. })).count();
        let all_ink = strokes == items.len();
        let palette: &[AnnotationColor] = if all_ink { &es_api::INK_COLORS } else if strokes == 0 { &es_api::ANNOTATION_COLORS } else { &[] };
        let common = items.iter().all(|it| it.color == items[0].color).then_some(items[0].color);
        let mut row = h_flex().flex_nowrap().gap(px(2.)).items_center();
        if many {
            row = row.child(div().flex_none().px(px(6.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child((m.count)(items.len())));
        }
        if !palette.is_empty() {
            let dots = palette.iter().fold(h_flex().flex_none().gap(px(5.)).px(px(6.)), |dots, &c| {
                let fill = if all_ink { ink_color(c) } else { annot_color(c) };
                let title = if many { (m.color_all_title)(color_name(c)) } else { color_name(c).to_string() };
                dots.child(dot(format!("menu-color-{c:?}"), fill, common == Some(c), all_ink, title, &t, dark).on_click(cx.listener(move |this, _, _, cx| this.recolor_selection(c, cx))))
            });
            row = row.child(dots);
        }
        if all_ink {
            let widths: Vec<f64> = items.iter().filter_map(|it| if let ItemKind::Ink { width, .. } = it.kind { Some(width) } else { None }).collect();
            let common_w = widths.iter().all(|x| *x == widths[0]).then_some(widths[0]);
            let chips = es_api::INK_WIDTHS.iter().enumerate().fold(h_flex().flex_none().gap(px(2.)), |chips, (i, &wd)| {
                chips.child(
                    width_chip(format!("menu-width-{i}"), wd, common_w == Some(wd), m.ink_widths[i].to_string(), &t)
                        .on_click(cx.listener(move |this, _, _, cx| this.patch_selection(json!({ "width": wd }), cx))),
                )
            });
            row = row.child(chips);
        }
        if let Some(item) = single {
            let id = item.id.clone();
            match &item.kind {
                ItemKind::Text { size, font, bold, .. } => {
                    let pt = size_to_pt(text_size_of(*size));
                    row = row.child(self.size_steps(slide, &id, pt, m.size_down, m.size_up, (m.size_title)(pt as u32), cx));
                    for (i, f) in TEXT_FONTS.into_iter().enumerate() {
                        let id = id.clone();
                        let on = font.unwrap_or(es_api::TextFont::Sans) == f;
                        let button = menu_btn(SharedString::from(format!("menu-font-{i}")), None, Some(m.fonts[i].into()), t.text, t.surface_2)
                            .px(px(8.))
                            .tooltip(tip((m.font_title)(m.fonts[i])))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let font = if f == es_api::TextFont::Sans { serde_json::Value::Null } else { json!(f) };
                                this.write(slide, vec![update(&id, json!({ "font": font }))], cx);
                            }));
                        row = row.child(menu_on(button, on, &t));
                    }
                    let bold = bold.unwrap_or(false);
                    let button = menu_btn("menu-bold", None, Some("B".into()), t.text, t.surface_2)
                        .w(px(32.))
                        .px_0()
                        .justify_center()
                        .font_weight(FontWeight::BOLD)
                        .tooltip(tip(m.bold))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = if bold { serde_json::Value::Null } else { json!(true) };
                            this.write(slide, vec![update(&id, json!({ "bold": next }))], cx);
                        }));
                    row = row.child(menu_on(button, bold, &t));
                }
                ItemKind::Memo { size, tutor, collapsed, .. } => {
                    let pt = memo_size_pt(*size, Some(MemoShown::Inline { slide_h: h }));
                    row = row.child(self.size_steps(slide, &id, pt, m.memo_size_down, m.memo_size_up, (m.memo_size_title)(pt as u32), cx));
                    let (tutor, collapsed) = (*tutor, *collapsed);
                    let tid = id.clone();
                    if let Some((_, t_now)) = &self.playhead {
                        let lid = id.clone();
                        row = row.child(
                            menu_btn("menu-link-now", Some(IconName::Mic), None, t.text, t.surface_2)
                                .tooltip(tip((es_i18n::msg().annot.menu_link_now)(&es_core::recording::timeline::format_clock(*t_now))))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let Some((rid, t)) = this.playhead.clone() else { return };
                                    let link = MemoLink::Recording { rid, t: (t * 1000.).round() / 1000. };
                                    this.add_link(slide, &lid, link, window, cx);
                                })),
                        );
                    }
                    row = row
                        .child(
                            menu_btn("menu-tutor", Some(if tutor { IconName::Eye } else { IconName::EyeOff }), None, if tutor { t.text } else { t.muted }, t.surface_2)
                                .tooltip(tip(if tutor { m.tutor_shown_title } else { m.tutor_hidden_title }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.write(slide, vec![update(&tid, json!({ "tutor": !tutor }))], cx);
                                })),
                        )
                        .child(
                            menu_btn("menu-fold", None, Some((if collapsed { m.expand } else { m.collapse }).into()), t.text, t.surface_2)
                                .tooltip(tip(if collapsed { m.expand_title } else { m.collapse_title }))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.end_editing(window, cx);
                                    this.write(slide, vec![update(&id, json!({ "collapsed": !collapsed }))], cx);
                                })),
                        );
                }
                _ => {}
            }
        }
        let questions = match (single, self.qa_notes.as_deref().filter(|_| self.markers_shown)) {
            (Some(item), Some(notes)) => {
                let markers = es_core::annotations::markers::derive_markers(Some(notes), |s| (s == slide).then_some(doc), true);
                es_core::annotations::markers::questions_on_item(markers.get(&slide).map(Vec::as_slice), &item.id)
            }
            _ => 0,
        };
        let attach_title = match single.map(|it| &it.kind) {
            Some(ItemKind::Memo { .. }) => es_i18n::msg().attach.memo_attach_title,
            Some(_) => es_i18n::msg().attach.item_attach_title,
            None => es_i18n::msg().attach.item_attach_many_title,
        };
        let attached: Vec<AnnotationItem> = items.iter().map(|it| (*it).clone()).collect();
        row = row
            .child(
                menu_btn("menu-attach", Some(IconName::Paperclip), Some(es_i18n::msg().attach.menu_attach.into()), t.text, t.surface_2)
                    .tooltip(tip(attach_title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.emit(ViewerEvent::AttachItems { slide, items: attached.clone(), ink: !this.pens.hidden });
                    })),
            )
            .child(
                menu_btn("menu-delete", Some(IconName::Delete), Some(m.delete.into()), t.danger, t.surface_2)
                    .tooltip(tip(if many { (m.delete_many_title)(items.len()) } else { m.delete_title.to_string() }))
                    .on_click(cx.listener(|this, _, window, cx| this.delete_selection(window, cx))),
            );
        if questions > 0 {
            row = row.child(
                h_flex()
                    .id("menu-questions")
                    .flex_none()
                    .gap(px(3.))
                    .px(px(6.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent)
                    .child(Icon::new(IconName::MessageCircle).size(px(14.)))
                    .child(questions.to_string())
                    .tooltip(tip((m.item_questions_title)(questions))),
            );
        }
        row = row.child(menu_close("menu-close", &t).tooltip(tip(m.deselect_title)).on_click(cx.listener(|this, _, window, cx| this.deselect(window, cx))));
        let size_cell = self.menu_size.clone();
        let menu = div()
            .id("item-menu")
            .absolute()
            .left(px(place.left as f32))
            .top(px(place.top as f32))
            .max_w(px(max_w as f32))
            .p(px(3.))
            .rounded(px(10.))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface)
            .text_color(t.text)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                canvas(
                    move |b, window, _| {
                        if size_cell.get() != b.size {
                            size_cell.set(b.size);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(row);
        Some(deferred(menu).with_priority(1).into_any_element())
    }

    /// − pt + of a text box's or a memo's size (web `.annot-size`).
    #[allow(clippy::too_many_arguments)]
    fn size_steps(&self, slide: u32, id: &str, pt: f64, down: &'static str, up: &'static str, title: String, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let hover = t.surface_2;
        let step = |by: f64, id: String| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                let next = clamp_pt(pt + by);
                if next != pt {
                    this.write(slide, vec![update(&id, json!({ "size": pt_to_size(next) }))], cx);
                }
            })
        };
        let button = |key: &'static str, label: &'static str, enabled: bool, tooltip: &'static str| {
            div()
                .id(key)
                .flex_none()
                .w(px(26.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(15.))
                .text_color(t.text_2)
                .child(label)
                .tooltip(tip(tooltip))
                .map(|b| if enabled { b.cursor_pointer().hover(move |s| s.bg(hover)) } else { b.opacity(0.45) })
        };
        let (can_down, can_up) = (pt > es_api::MIN_TEXT_SIZE_PT, pt < es_api::MAX_TEXT_SIZE_PT);
        h_flex()
            .id(SharedString::from(format!("menu-size-{id}")))
            .flex_none()
            .h(px(28.))
            .mx(px(2.))
            .rounded(px(7.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .child(button("menu-size-down", "−", can_down, down).when(can_down, |b| b.on_click(step(-1., id.to_string()))))
            .child(div().id("menu-size-pt").min_w(px(26.)).text_size(px(13.)).text_center().child(format!("{pt}")).tooltip(tip(title)))
            .child(button("menu-size-up", "+", can_up, up).when(can_up, |b| b.on_click(step(1., id.to_string()))))
    }

    /// One patch for every selected item (a stroke's width).
    fn patch_selection(&mut self, patch: serde_json::Value, cx: &mut Context<Self>) {
        let Some(sel) = self.selection.clone() else { return };
        let ops = sel.ids.iter().map(|id| update(id, patch.clone())).collect();
        self.write(sel.slide, ops, cx);
    }

    // ---- the toolbar ----------------------------------------------------------------------------------------------

    /// The toolbar's 필기 part (web AnnotationTools): the tools in one box, the color of new items (the inks, the pen's
    /// widths and 되돌리기 / 다시 실행 under 펜 / 지우개), then ⋯ 필기 (필기 보기). `folded`: the viewer is too narrow for
    /// them all — one button with the tool and its color opens them (as the web folds them).
    pub(crate) fn render_tools(&self, folded: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let dark = cx.theme().mode.is_dark();
        let row = h_flex().flex_none().gap(px(10.));
        let row = if folded {
            row.child(self.folded_tools(&t, dark, cx))
        } else {
            row.child(self.tool_group(&t, dark, false, cx)).children(self.tool_options(&t, dark, cx))
        };
        row.child(self.layer_menu(&t, cx))
    }

    /// How wide the tools are laid out in full: their box, and the colors, the pen's widths and 되돌리기 / 다시 실행
    /// of the tool (with the gaps before them).
    pub(crate) fn tools_width(&self) -> f32 {
        let mut width = 10. * 28. + 9. + 6.;
        if !self.pens.hidden {
            let colors = if self.tool == Tool::Pen { es_api::INK_COLORS.len() } else { es_api::ANNOTATION_COLORS.len() } as f32;
            if self.tool != Tool::Eraser {
                width += 10. + colors * 18. + (colors - 1.) * 5.;
            }
            if self.tool == Tool::Pen {
                width += 10. + 3. * 28. + 2. * 2.;
            }
            if self.tool.is_ink() {
                width += 10. + 2. * 28. + 1.;
            }
        }
        width
    }

    /// The toolbar's hint: what the tool does (web viewer.hint*).
    pub(crate) fn tool_hint(&self) -> String {
        let (v, m) = (&es_i18n::msg().viewer, &es_i18n::msg().annot);
        let tool = if self.pens.hidden { Tool::Select } else { self.tool };
        match tool {
            Tool::Select => v.hint_select.to_string(),
            Tool::Marquee => v.hint_marquee.to_string(),
            Tool::Pen => v.hint_pen.to_string(),
            Tool::Eraser => v.hint_eraser.to_string(),
            _ => (v.hint_draw)(m.tools[tool_index(tool)], tool.places_with_click()),
        }
    }

    /// The tools in one box (web `.annot-tools`): the chosen one filled with the accent (선택: raised); `vertical`: in
    /// the folded tools' popover, with their names.
    fn tool_group(&self, t: &Tokens, dark: bool, vertical: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = &es_i18n::msg().annot;
        let hidden = self.pens.hidden;
        let raised = if dark { t.surface_3 } else { t.surface };
        let (hover_bg, hover_fg) = (t.surface_3, t.text);
        let group = div().id("annot-tools").flex().flex_none().gap(px(1.)).p(px(2.)).rounded(px(8.)).border_1().border_color(t.border).bg(t.surface_2);
        let group = if vertical { group.flex_col() } else { group.flex_row().items_center() };
        Tool::ALL.into_iter().enumerate().fold(group, |group, (i, tool)| {
            let button = h_flex()
                .id(SharedString::from(format!("tool-{i}")))
                .flex_none()
                .h(px(if vertical { 28. } else { 24. }))
                .min_w(px(28.))
                .px(px(if vertical { 8. } else { 5. }))
                .gap(px(8.))
                .when(!vertical, |b| b.justify_center())
                .rounded(px(6.))
                .text_color(t.text_2)
                .text_size(px(13.))
                .child(Icon::new(TOOL_ICONS[i]).size(px(16.)))
                .when(vertical, |b| b.child(m.tools[i]))
                .tooltip(tip(m.tool_titles[i]));
            let button = if hidden {
                button.opacity(0.4)
            } else {
                let button = button.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.set_tool(tool, window, cx)));
                match (self.tool == tool, tool) {
                    (true, Tool::Select) => button.bg(raised).shadow_sm().text_color(t.text),
                    (true, _) => button.bg(t.accent).text_color(t.accent_contrast),
                    _ => button.hover(move |s| s.bg(hover_bg).text_color(hover_fg)),
                }
            };
            group.child(button)
        })
    }

    /// What goes with the tool: the colors of new items (the inks under 펜; none under 지우개), the pen's widths, and
    /// 되돌리기 / 다시 실행 under 펜 / 지우개.
    fn tool_options(&self, t: &Tokens, dark: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = &es_i18n::msg().annot;
        let mut out = Vec::new();
        if self.pens.hidden {
            return out;
        }
        let pen = self.tool == Tool::Pen;
        if self.tool != Tool::Eraser {
            let palette: &[AnnotationColor] = if pen { &es_api::INK_COLORS } else { &es_api::ANNOTATION_COLORS };
            let dots = palette.iter().fold(h_flex().flex_none().gap(px(5.)), |dots, &c| {
                let swatch = if pen {
                    dot(format!("ink-{c:?}"), ink_color(c), self.pens.ink_color == c, true, (m.ink_color_title)(color_name(c)), t, dark)
                } else {
                    dot(format!("color-{c:?}"), annot_color(c), self.pens.color == c, false, (m.color_title)(color_name(c)), t, dark)
                };
                dots.child(swatch.on_click(cx.listener(move |this, _, _, cx| {
                    let pens = if pen { Pens { ink_color: c, ..this.pens } } else { Pens { color: c, ..this.pens } };
                    this.set_pens(pens, cx)
                })))
            });
            out.push(dots.into_any_element());
        }
        if pen {
            let chips = es_api::INK_WIDTHS.iter().enumerate().fold(h_flex().flex_none().gap(px(2.)), |chips, (i, &w)| {
                chips.child(
                    width_chip(format!("ink-width-{i}"), w, self.pens.ink_width == w, (m.ink_width_title)(m.ink_widths[i]), t)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_pens(Pens { ink_width: w, ..this.pens }, cx))),
                )
            });
            out.push(chips.into_any_element());
        }
        if self.tool.is_ink() {
            let (can_undo, can_redo) = {
                let a = self.annotations.read(cx);
                (a.core.history.can_undo(), a.core.history.can_redo())
            };
            let (hover_bg, hover_fg) = (t.surface_3, t.text);
            let button = |id: &'static str, icon: IconName, title: &'static str, enabled: bool| {
                h_flex()
                    .id(id)
                    .flex_none()
                    .h(px(24.))
                    .min_w(px(28.))
                    .justify_center()
                    .rounded(px(6.))
                    .text_color(t.text_2)
                    .child(Icon::new(icon).size(px(16.)))
                    .tooltip(tip(title))
                    .map(|b| if enabled { b.cursor_pointer().hover(move |s| s.bg(hover_bg).text_color(hover_fg)) } else { b.opacity(0.4) })
            };
            out.push(
                h_flex()
                    .flex_none()
                    .gap(px(1.))
                    .child(
                        button("annot-undo", IconName::Undo2, m.undo_title, can_undo)
                            .when(can_undo, |b| b.on_click(cx.listener(|this, _, window, cx| this.undo(window, cx)))),
                    )
                    .child(
                        button("annot-redo", IconName::Redo2, m.redo_title, can_redo)
                            .when(can_redo, |b| b.on_click(cx.listener(|this, _, window, cx| this.redo(window, cx)))),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// The tools folded into one button (web `.annot-tools-compact`): the tool and its color, filled with the accent
    /// while a drawing tool is on; it opens the tools and their colors.
    fn folded_tools(&self, t: &Tokens, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().annot;
        let tool = if self.pens.hidden { Tool::Select } else { self.tool };
        let i = tool_index(tool);
        let drawing = tool != Tool::Select;
        let (fill, name) = if tool == Tool::Pen {
            (ink_color(self.pens.ink_color), color_name(self.pens.ink_color))
        } else {
            (annot_color(self.pens.color), color_name(self.pens.color))
        };
        let accent = t.accent;
        let base = h_flex()
            .id("annot-tools-folded")
            .flex_none()
            .h(px(28.))
            .px(px(8.))
            .gap(px(4.))
            .rounded(px(7.))
            .border_1()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|b| {
                if drawing {
                    b.border_color(accent).bg(accent).text_color(t.accent_contrast)
                } else {
                    b.border_color(t.border).bg(t.surface).text_color(t.text_2).hover(move |s| s.border_color(accent).text_color(accent))
                }
            })
            .child(Icon::new(TOOL_ICONS[i]).size(px(16.)))
            .child(div().flex_none().size(px(10.)).rounded_full().bg(fill).border_1().border_color(dot_edge(dark)))
            .tooltip(tip(format!("{} · {}", m.tools[i], name)));
        Popover::new("annot-tools-pop")
            .trigger(PopButton { base, open: false, accent, keep: drawing })
            .p(px(8.))
            .gap(px(8.))
            .rounded(px(10.))
            .border_color(t.border_strong)
            .bg(t.surface)
            .child(self.tool_group(t, dark, true, cx))
            .children(self.tool_options(t, dark, cx))
    }

    /// ⋯ 필기 (web `.annot-menu-btn`, "필기 숨김" in the accent while hidden) and its menu: 필기 보기.
    fn layer_menu(&self, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let (v, m) = (&es_i18n::msg().viewer, &es_i18n::msg().annot);
        let hidden = self.pens.hidden;
        let accent = t.accent;
        let base = h_flex()
            .id("annot-layer")
            .flex_none()
            .h(px(28.))
            .px(px(8.))
            .gap(px(4.))
            .rounded(px(7.))
            .border_1()
            .border_color(if hidden { accent } else { t.border })
            .bg(t.surface)
            .text_color(if hidden { accent } else { t.text_2 })
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.border_color(accent).text_color(accent))
            .tooltip(tip(v.layer_title))
            .child(Icon::new(IconName::Ellipsis).size(px(14.)))
            .child(if hidden { v.layer_button_hidden } else { v.layer_button });
        Popover::new("annot-layer-menu")
            .trigger(PopButton { base, open: false, accent, keep: false })
            .min_w(px(200.))
            .p(px(8.))
            .gap(px(6.))
            .rounded(px(10.))
            .border_color(t.border_strong)
            .bg(t.surface)
            .child(
                Checkbox::new("annot-layer-shown")
                    .label(m.show_layer)
                    .checked(!hidden)
                    .text_size(px(13.))
                    .on_click(cx.listener(|this, on: &bool, window, cx| this.set_layer_shown(*on, window, cx))),
            )
    }

    /// 필기 보기 / 숨기기: what is being typed or dragged ends, and the selection goes.
    pub fn set_layer_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        self.selection = None;
        self.drag = None;
        self.set_pens(Pens { hidden: !shown, ..self.pens }, cx);
    }
}

/// The tools' icons, in Tool::ALL order.
const TOOL_ICONS: [IconName; 10] = [
    IconName::MousePointer2,
    IconName::SquareDashedMousePointer,
    IconName::PenLine,
    IconName::Eraser,
    IconName::Highlighter,
    IconName::Baseline,
    IconName::Square,
    IconName::Circle,
    IconName::Type,
    IconName::StickyNote,
];

fn tool_index(tool: Tool) -> usize {
    Tool::ALL.iter().position(|t| *t == tool).unwrap_or(0)
}

/// A tooltip of plain text.
pub(crate) fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

/// The faint edge that keeps a light color visible on white (web --ink-swatch-edge).
fn dot_edge(dark: bool) -> Hsla {
    if dark { white().opacity(0.5) } else { black().opacity(0.14) }
}

/// A color to pick (web `.annot-dot`): ringed when chosen — an ink's ring stands off it.
fn dot(id: String, fill: Hsla, on: bool, ink: bool, title: String, t: &Tokens, dark: bool) -> Stateful<Div> {
    let ring = t.text;
    div()
        .id(SharedString::from(id))
        .flex_none()
        .relative()
        .size(px(18.))
        .rounded_full()
        .bg(fill)
        .border_2()
        .border_color(match (on, ink) {
            (true, false) => t.text,
            (true, true) => t.surface,
            _ => transparent_black(),
        })
        .cursor_pointer()
        .child(div().absolute().top_0().left_0().size_full().rounded_full().border_1().border_color(dot_edge(dark)))
        .when(on && ink, |d| d.child(div().absolute().top(px(-4.)).left(px(-4.)).size(px(22.)).rounded_full().border_2().border_color(ring)))
        .tooltip(tip(title))
}

/// A pen width to pick (web `.annot-width-chip`): a line as thick as the stroke, framed when chosen.
fn width_chip(id: String, width: f64, on: bool, title: String, t: &Tokens) -> Stateful<Div> {
    let line = (width * 560.).round().max(1.) as f32;
    let hover = t.surface_3;
    h_flex()
        .id(SharedString::from(id))
        .flex_none()
        .h(px(24.))
        .px(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(if on { t.text } else { transparent_black() })
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(div().w(px(14.)).h(px(line)).rounded_full().bg(t.text_2))
        .tooltip(tip(title))
}

/// A flat button of the region's and the selection's menus (web `.region-menu-btn`).
fn menu_btn(id: impl Into<ElementId>, icon: Option<IconName>, label: Option<SharedString>, fg: Hsla, hover: Hsla) -> Stateful<Div> {
    let padding = if label.is_some() { 10. } else { 7. };
    h_flex()
        .id(id)
        .flex_none()
        .h(px(32.))
        .gap(px(5.))
        .px(px(padding))
        .rounded(px(7.))
        .text_color(fg)
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when_some(icon, |b, icon| b.child(Icon::new(icon).size(px(15.))))
        .when_some(label, |b, label| b.child(label))
}

/// What an item of a memo's ⋯ menu does to the viewer.
type MemoAct = dyn Fn(&mut Viewer, &mut Window, &mut Context<Viewer>);

/// × of a menu: narrow and muted (web `.region-menu-btn.is-close`).
fn menu_close(id: &'static str, t: &Tokens) -> Stateful<Div> {
    menu_btn(id, Some(IconName::Close), None, t.muted, t.surface_2).w(px(30.)).px_0().justify_center().font_weight(FontWeight::MEDIUM)
}

/// A menu button that is on (web `.annot-bold-btn.is-active`): the accent on its soft tint.
fn menu_on(button: Stateful<Div>, on: bool, t: &Tokens) -> Stateful<Div> {
    if on { button.bg(t.accent_soft).text_color(t.accent) } else { button }
}

/// The trigger of a toolbar popover (⋯ 필기, the folded tools): its border and text turn to the accent while it is
/// open (`keep`: it is filled with the accent already).
#[derive(IntoElement)]
struct PopButton {
    base: Stateful<Div>,
    open: bool,
    accent: Hsla,
    keep: bool,
}

impl Selectable for PopButton {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for PopButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let accent = self.accent;
        self.base.when(self.open && !self.keep, |b| b.border_color(accent).text_color(accent))
    }
}
