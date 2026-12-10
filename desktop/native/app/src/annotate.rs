//! 필기 in the viewer (DESIGN §25, §29): the tools, what a press on a slide does (es_core::gesture::press_plan), the
//! selection and its colors and delete, typing in a text box or a memo. Existing items come first whatever the tool:
//! a press on one selects it and drags it (Shift adds it to the selection or takes it out); on empty area the tool
//! draws — 펜 writes, 지우개 removes the strokes it passes over, 형광펜 snaps to the text line, 텍스트 형광 fits the
//! words dragged over, 사각형 / 동그라미 / 텍스트 draw what is dragged (텍스트 and 메모 also with a click), 범위 선택
//! selects what its box crosses. A drag shows what it would write as it goes and writes it on release.

use std::collections::HashSet;
use std::sync::OnceLock;

use es_api::{AnnotationColor, AnnotationItem, AnnotationOp, ImagePoint, ItemKind, RegionRect, SlideAnnotations};
use es_core::annotation_text::{FontFamily, MEMO_LINE_HEIGHT, MEMO_UI_FONT_PX, MemoShown, TEXT_LINE_HEIGHT, font_family_of, memo_font_px, text_font_px};
use es_core::annotations::{
    Handle, ItemMove, ItemSeed, Tool, band_handles, cap_text, memo_at, memo_preview, move_items, new_annotation_id, new_item, new_memo, new_text_box,
    rect_from_points, resize_rect, round_point, snap_band, text_box_from_drag, text_box_is_click,
};
use es_core::gesture::{
    EraseOptions, HitOptions, MarqueeOptions, PressInput, PressPlan, PressTarget, eraser_hits, hit_test_items, marquee_select, outline_only, press_plan, slop_for,
    toggle_id, union_ids,
};
use es_core::ink::{InkPoint, NO_PRESSURE, ink_pieces};
use es_core::text_select::text_highlight_from_drag;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, WindowExt, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;

use crate::annotations::{now_iso, random_bytes};
use crate::layer::{self, Draft, Overlay, annot_color, ink_color, to_slide};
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
}

impl Drag {
    fn slide(&self) -> u32 {
        match self {
            Drag::Ink { slide, .. }
            | Drag::Erase { slide, .. }
            | Drag::Draw { slide, .. }
            | Drag::Move { slide, .. }
            | Drag::Resize { slide, .. }
            | Drag::Marquee { slide, .. } => *slide,
        }
    }
}

/// Typing in a text box or a memo.
pub struct Editing {
    pub slide: u32,
    pub id: String,
    pub state: Entity<TextareaState>,
    _subscription: Subscription,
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

    fn seed(&self, color: AnnotationColor) -> ItemSeed {
        ItemSeed { id: new_annotation_id(random_bytes()), color, created_at: now_iso(), recorded_at: None }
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
        if self.pens.hidden {
            return;
        }
        let Some(bounds) = self.slide_bounds(slide) else { return };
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
            // 영역 첨부 comes with the chat (P5): for now an empty press clears the selection.
            PressPlan::Region => self.selection = None,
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
                    .map(|(rect, pts)| AnnotationOp::Add { item: new_item(self.seed(color), ItemKind::Ink { rect, width, pts }) })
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
                    Tool::Text => new_text_box(self.seed(color), text_box_from_drag(from, to), String::new(), text_box_is_click(from, to)),
                    _ => new_memo(self.seed(color), memo_at(to)),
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
                    window.push_notification(Notification::info(m.layout_pending), cx);
                    return;
                };
                let Some(fit) = text_highlight_from_drag(from, to, &layout) else {
                    window.push_notification(Notification::info(m.no_text), cx);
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
        self.write(slide, vec![AnnotationOp::Add { item: new_item(self.seed(color), kind) }], cx);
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
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (viewer, ops) = (viewer.clone(), ops.clone());
            alert
                .title(title.clone())
                .when_some(message.clone(), |a, msg| a.description(msg))
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(m.delete)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let ops = ops.clone();
                    let _ = viewer.update(cx, |v, cx| {
                        v.end_editing(window, cx);
                        v.write(sel.slide, ops, cx);
                        v.selection = None;
                        cx.notify();
                    });
                    true
                })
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

    pub fn deselect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_editing(window, cx);
        self.selection = None;
        cx.notify();
    }

    /// Esc: typing stops, then the selection goes, then the tool.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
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
        let state = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 40).placeholder(placeholder).default_value(text));
        state.update(cx, |s, cx| s.focus(window, cx));
        let subscription = cx.subscribe_in(&state, window, {
            let id = id.clone();
            move |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let text = cap_text(&state.read(cx).value());
                    this.write(slide, vec![update(&id, json!({ "text": text }))], cx);
                }
                InputEvent::Blur => this.end_editing(window, cx),
                _ => {}
            }
        });
        self.editing = Some(Editing { slide, id, state, _subscription: subscription });
        cx.notify();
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
        window.focus(&self.focus, cx);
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
            Some(Drag::Marquee { slide: s, from, to, .. }) if *s == slide => overlay.marquee = Some(rect_from_points(*from, *to, 0.)),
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
        let (overlay, shown) = if hidden { (Overlay::default(), None) } else { self.overlay(slide, held, cx) };
        let doc = if hidden { None } else { shown.or_else(|| held.cloned()) };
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
        let Some(doc) = doc else { return out };
        let selected = self.selected_on(slide);
        for item in &doc.items {
            let is_selected = selected.contains(&item.id);
            let editing = self.editing.as_ref().filter(|e| e.slide == slide && e.id == item.id).map(|e| e.state.clone());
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
        editing: Option<Entity<TextareaState>>,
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
        div()
            .id(SharedString::from(format!("text-{}", item.id)))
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
            .map(|d| match editing {
                Some(state) => d.child(Textarea::new(&state).appearance(false)),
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
        editing: Option<Entity<TextareaState>>,
        width: Pixels,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ItemKind::Memo { at, text, collapsed, size, .. } = &item.kind else { unreachable!("a memo") };
        let theme = cx.theme().clone();
        let color = annot_color(item.color);
        let m = &es_i18n::msg().annot;
        let card_w = (width * 0.24).max(px(MEMO_MIN_W)).min(px(MEMO_MAX_W)).min(width);
        let top = height * at.y as f32;
        let font = px(memo_font_px(*size, MemoShown::Inline { slide_h: f32::from(height) as f64 }).unwrap_or(MEMO_UI_FONT_PX) as f32);
        let press = cx.listener({
            let id = item.id.clone();
            move |this, e: &MouseDownEvent, window, cx| this.press_item(slide, id.clone(), e, window, cx)
        });
        if *collapsed && editing.is_none() {
            let preview = memo_preview(text, 24);
            return div()
                .id(SharedString::from(format!("memo-{}", item.id)))
                .absolute()
                .left((width * at.x as f32).min(width - px(PILL_MAX_W)).max(px(0.)))
                .top(top)
                .max_w(px(PILL_MAX_W))
                .px_2()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .bg(color)
                .text_color(rgb(TEXT_INK))
                .border_2()
                .border_color(if selected { theme.ring } else { transparent_black() })
                .shadow_sm()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, press)
                .child(div().truncate().child(if preview.is_empty() { m.memo_fallback.to_string() } else { preview }))
                .into_any_element();
        }
        let fold = cx.listener({
            let id = item.id.clone();
            move |this, _: &ClickEvent, window, cx| {
                this.end_editing(window, cx);
                this.write(slide, vec![update(&id, json!({ "collapsed": true }))], cx);
            }
        });
        div()
            .id(SharedString::from(format!("memo-{}", item.id)))
            .absolute()
            .left((width * at.x as f32).min(width - card_w).max(px(0.)))
            .top(top)
            .w(card_w)
            .rounded_md()
            .overflow_hidden()
            .bg(white())
            .border_2()
            .border_color(if selected { theme.ring } else { color })
            .shadow_md()
            .cursor(if editing.is_some() { CursorStyle::IBeam } else { CursorStyle::PointingHand })
            .on_mouse_down(MouseButton::Left, press)
            .child(
                h_flex()
                    .pl_2()
                    .pr_0p5()
                    .bg(color)
                    .text_xs()
                    .text_color(rgb(TEXT_INK))
                    .child(div().flex_1().child(m.memo_fallback))
                    .child(
                        Button::new(SharedString::from(format!("fold-{}", item.id)))
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronUp)
                            .tooltip(m.collapse_title)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(fold),
                    ),
            )
            .child(
                div()
                    .p_2()
                    .text_size(font)
                    .line_height(font * MEMO_LINE_HEIGHT as f32)
                    .text_color(rgb(TEXT_INK))
                    .map(|d| match editing {
                        Some(state) => d.child(Textarea::new(&state).appearance(false)),
                        None if text.is_empty() => d.child(div().text_color(theme.muted_foreground).child(m.memo_placeholder)),
                        None => d.child(text.clone()),
                    }),
            )
            .into_any_element()
    }

    // ---- the toolbar ----------------------------------------------------------------------------------------------

    /// The 필기 tools: the tools, the color of new items (the inks and widths under 펜), undo / redo, 필기 보기/숨기기;
    /// with a selection, its colors and delete instead.
    pub(crate) fn render_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = &es_i18n::msg().annot;
        let icons = [
            IconName::MousePointer2,
            IconName::SquareDashed,
            IconName::PenLine,
            IconName::Eraser,
            IconName::Highlighter,
            IconName::Baseline,
            IconName::Square,
            IconName::Circle,
            IconName::Type,
            IconName::StickyNote,
        ];
        let hidden = self.pens.hidden;
        let color_name = |c: AnnotationColor| {
            m.colors[match c {
                AnnotationColor::Yellow => 0,
                AnnotationColor::Green => 1,
                AnnotationColor::Pink => 2,
                AnnotationColor::Blue => 3,
                AnnotationColor::Black => 4,
                AnnotationColor::Red => 5,
            }]
        };
        let swatch = |id: String, fill: Hsla, on: bool, title: String| {
            div()
                .id(SharedString::from(id))
                .flex_none()
                .size_5()
                .rounded_full()
                .bg(fill)
                .border_2()
                .border_color(if on { theme.foreground } else { theme.border })
                .cursor(CursorStyle::PointingHand)
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(window, cx))
        };
        let mut row = h_flex().id("annot-tools").flex_none().px_4().py_1().gap_1().border_b_1().border_color(theme.border).bg(theme.background);
        for (i, tool) in Tool::ALL.into_iter().enumerate() {
            row = row.child(
                Button::new(SharedString::from(format!("tool-{i}")))
                    .small()
                    .ghost()
                    .icon(icons[i])
                    .selected(self.tool == tool && !hidden)
                    .disabled(hidden)
                    .tooltip(m.tool_titles[i])
                    .on_click(cx.listener(move |this, _, window, cx| this.set_tool(tool, window, cx))),
            );
        }
        row = row.child(div().flex_none().w_px().h_5().mx_1().bg(theme.border));
        if hidden {
            // Nothing to color while 필기 is hidden.
        } else if let Some(sel) = &self.selection {
            let n = sel.ids.len();
            let inks = self.annotations.read(cx).slide(sel.slide).is_some_and(|d| d.items.iter().any(|it| sel.ids.contains(&it.id) && matches!(it.kind, ItemKind::Ink { .. })));
            let palette: &[AnnotationColor] = if inks { &es_api::INK_COLORS } else { &es_api::ANNOTATION_COLORS };
            for &c in palette {
                let fill = if inks { ink_color(c) } else { annot_color(c) };
                row = row.child(
                    swatch(format!("sel-color-{c:?}"), fill, false, (m.color_all_title)(color_name(c))).on_click(cx.listener(move |this, _, _, cx| this.recolor_selection(c, cx))),
                );
            }
            row = row
                .child(
                    Button::new("sel-delete")
                        .small()
                        .ghost()
                        .icon(IconName::Delete)
                        .tooltip(if n == 1 { m.delete_title.to_string() } else { (m.delete_many_title)(n) })
                        .on_click(cx.listener(|this, _, window, cx| this.delete_selection(window, cx))),
                )
                .child(
                    Button::new("sel-clear").small().ghost().icon(IconName::Close).tooltip(m.deselect_title).on_click(cx.listener(|this, _, window, cx| this.deselect(window, cx))),
                );
        } else if self.tool == Tool::Pen {
            for &c in &es_api::INK_COLORS {
                row = row.child(
                    swatch(format!("ink-{c:?}"), ink_color(c), self.pens.ink_color == c, (m.ink_color_title)(color_name(c)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_pens(Pens { ink_color: c, ..this.pens }, cx))),
                );
            }
            for (i, &w) in es_api::INK_WIDTHS.iter().enumerate() {
                row = row.child(
                    Button::new(SharedString::from(format!("ink-width-{i}")))
                        .xsmall()
                        .ghost()
                        .label(m.ink_widths[i])
                        .selected(self.pens.ink_width == w)
                        .tooltip((m.ink_width_title)(m.ink_widths[i]))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_pens(Pens { ink_width: w, ..this.pens }, cx))),
                );
            }
        } else if self.tool != Tool::Eraser {
            for &c in &es_api::ANNOTATION_COLORS {
                row = row.child(
                    swatch(format!("color-{c:?}"), annot_color(c), self.pens.color == c, (m.color_title)(color_name(c)))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_pens(Pens { color: c, ..this.pens }, cx))),
                );
            }
        }
        let (can_undo, can_redo, unsaved) = {
            let a = self.annotations.read(cx);
            (a.core.history.can_undo(), a.core.history.can_redo(), !a.core.unsaved.is_empty())
        };
        row.child(div().flex_1())
            .when(unsaved, |r| {
                r.child(
                    div()
                        .id("annot-unsaved")
                        .text_xs()
                        .text_color(theme.danger)
                        .child(m.unsaved)
                        .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(es_i18n::msg().annot.unsaved_title).build(window, cx)),
                )
            })
            .child(Button::new("annot-undo").small().ghost().icon(IconName::Undo2).disabled(!can_undo).tooltip(m.undo_title).on_click(cx.listener(|this, _, window, cx| this.undo(window, cx))))
            .child(Button::new("annot-redo").small().ghost().icon(IconName::Redo2).disabled(!can_redo).tooltip(m.redo_title).on_click(cx.listener(|this, _, window, cx| this.redo(window, cx))))
            .child(
                Button::new("annot-layer")
                    .small()
                    .ghost()
                    .icon(if hidden { IconName::EyeOff } else { IconName::Eye })
                    .tooltip(if hidden { m.show_layer } else { m.hide_layer })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.end_editing(window, cx);
                        this.selection = None;
                        this.drag = None;
                        this.set_pens(Pens { hidden: !this.pens.hidden, ..this.pens }, cx);
                    })),
            )
    }
}
