//! A lecture's slides (DESIGN §8 "Slide viewer"): all of them in one vertical scroll, fit to the width by default,
//! zoomed with − / ＋, Ctrl (⌘) + wheel or a trackpad pinch (es_core::zoom) — the point under the pointer stays under
//! it, and the point at the centre stays there when the window changes size; the zoom is kept per server. The focused
//! slide is the one under the vertical centre, outlined, and kept per
//! lecture (the library reopens it there). j / ↓ / PageDown and k / ↑ / PageUp go to the next / previous slide. Only
//! the slides in view are laid out (uniform_list), and only the most recently drawn images stay decoded. After a new
//! version replaced the deck (versions.rs), a banner says what changed — ‹ › through the changed and new slides, 되돌리기
//! while the swap can be undone, × — and the slides carry 수정 / 새로 until it is dismissed. Over every slide its 필기
//! (annotate.rs, layer.rs), with the tools in a bar above the slides.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use es_api::{Client, DeckChange, DocMeta, slide_path};
use es_core::versions::{Badge, change_badges, change_slides, step_slide};
use es_core::zoom::{Anchor, Column, WheelUnit, ZOOM_MAX, ZOOM_MIN, pinch_zoom, snap_zoom, step_zoom, wheel_zoom, zoom_percent};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::annotate::{Drag, Editing, Selection, tip};
use crate::annotations::Annotations;
use crate::layer::InkCache;
use crate::palette::{Tokens, tokens};
use crate::state::Pens;
use es_core::annotations::Tool;

/// Space around and between the slides (the web's .viewer-scroll padding and .slides-track gap).
const GAP: f32 = 18.;
/// The widest a slide is shown at 맞춤: past this a wide window leaves margins (the renditions are 1600 px).
const FIT_MAX: f32 = 1400.;
/// Decoded slide images kept: about 30 MB at 1600 px.
const KEEP_IMAGES: usize = 12;
/// A wheel zoom is kept (written to ui-state.json) this long after its last step.
const COMMIT_ZOOM: std::time::Duration = std::time::Duration::from_millis(300);
/// Above the scroller: the top bar and the toolbar (until the scroller has been laid out once).
const ABOVE: f32 = 89.;
/// The toolbar's width besides the tools and the hint: its padding, the page box, ⋯ 필기, − 맞춤 + and the gaps.
const TOOLBAR_FIXED: f32 = 24. + 80. + 10. + 10. + 62. + 10. + 10. + 112.;

actions!(
    viewer,
    [NextSlide, PrevSlide, FirstSlide, LastSlide, ZoomIn, ZoomOut, ZoomFit, UndoAnnotation, RedoAnnotation, DeleteSelected, Cancel, FocusComposer]
);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Viewer");
    cx.bind_keys([
        KeyBinding::new("j", NextSlide, ctx),
        KeyBinding::new("down", NextSlide, ctx),
        KeyBinding::new("pagedown", NextSlide, ctx),
        KeyBinding::new("k", PrevSlide, ctx),
        KeyBinding::new("up", PrevSlide, ctx),
        KeyBinding::new("pageup", PrevSlide, ctx),
        KeyBinding::new("home", FirstSlide, ctx),
        KeyBinding::new("end", LastSlide, ctx),
        KeyBinding::new("escape", Cancel, ctx),
        // (Typed into a text field, "/" stays text: GPUI prefers the character there.)
        KeyBinding::new("/", FocusComposer, ctx),
        KeyBinding::new("delete", DeleteSelected, ctx),
        KeyBinding::new("backspace", DeleteSelected, ctx),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomIn, ctx),
        KeyBinding::new("cmd--", ZoomOut, ctx),
        KeyBinding::new("cmd-0", ZoomFit, ctx),
        KeyBinding::new("cmd-z", UndoAnnotation, ctx),
        KeyBinding::new("cmd-shift-z", RedoAnnotation, ctx),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-=", ZoomIn, ctx),
        KeyBinding::new("ctrl--", ZoomOut, ctx),
        KeyBinding::new("ctrl-0", ZoomFit, ctx),
        KeyBinding::new("ctrl-z", UndoAnnotation, ctx),
        KeyBinding::new("ctrl-y", RedoAnnotation, ctx),
        KeyBinding::new("ctrl-shift-z", RedoAnnotation, ctx),
    ]);
}

pub enum ViewerEvent {
    /// The focused slide changed (1-based), of this deck.
    SlideChanged { doc_id: String, slide: u32, deck_rev: u32 },
    /// The zoom was chosen (a wheel or a pinch: once it ends).
    ZoomChanged(f32),
    /// The banner of the deck's last swap was dismissed (× ) for this swap.
    DismissBanner { doc_id: String, rev: u32 },
    /// 되돌리기 of the banner: the deck `from_rev` is the one shown.
    Undo { doc_id: String, from_rev: u32 },
    /// The 필기 colors, the pen or 필기 보기/숨기기 were changed (kept per device).
    PensChanged(Pens),
    /// A memo's link to another lecture was followed.
    OpenLecture { doc_id: String, slide: Option<u32> },
    /// A region selected on a slide goes to the chat (`ask`: asked about at once).
    Region { slide: u32, rect: es_api::RegionRect, ask: bool, ink: bool },
    /// 📎 첨부 of the item menu: these 필기 items of a slide go to the chat (`ink`: 펜 strokes drawn into crops).
    AttachItems { slide: u32, items: Vec<es_api::AnnotationItem>, ink: bool },
    /// A 질문 표시 was clicked: that Q&A in the chat.
    OpenQa { session_id: String, message_id: String },
    /// A memo's link to a moment of a recording: the 녹음 tab plays it from there.
    PlayRecording { rid: String, t: f64 },
    /// "/": the chat's input takes the keys (the web's Composer).
    FocusComposer,
}

pub struct Viewer {
    pub doc: DocMeta,
    client: Arc<Client>,
    zoom: f32,
    scroll: UniformListScrollHandle,
    images: Entity<LruImages>,
    pub(crate) focus: FocusHandle,
    /// 1-based.
    pub focused: u32,
    /// The slide to bring to the centre once the list has been laid out.
    pending: Option<u32>,
    /// A wheel or pinch zoom going on: its unrounded value (zoom shows it snapped to 맞춤).
    carry: Option<f32>,
    /// The point to keep under the pointer at the next frame (a wheel or pinch step), and the pointer.
    zoom_anchor: Option<(Anchor, (f32, f32))>,
    /// The slides as the last frame laid them out, and how far they were scrolled.
    column: Option<Column>,
    scrolled: (f32, f32),
    /// The point at the scroller's centre (kept there when its size changes).
    centre: Option<Anchor>,
    /// The wheel's steps, so only the last one commits.
    gesture: u64,
    /// The deck's last swap, while its banner shows, and its slides' 수정 / 새로.
    pub banner: Option<DeckChange>,
    badges: BTreeMap<u32, Badge>,
    /// The lecture's 필기, as the server has it.
    pub annotations: Entity<Annotations>,
    /// Where each slide drawn in the last frame was (window coordinates).
    pub bounds: Rc<RefCell<HashMap<u32, Bounds<Pixels>>>>,
    pub ink: Rc<RefCell<InkCache>>,
    pub tool: Tool,
    pub pens: Pens,
    pub selection: Option<Selection>,
    pub drag: Option<Drag>,
    /// The lecture's Q&As (the 노트 tab's): where the 질문 표시 go; and whether they show (설정 › 공부).
    pub qa_notes: Option<std::rc::Rc<es_api::NotesResponse>>,
    pub markers_shown: bool,
    /// A region selected with 선택·첨부, its menu shown.
    pub region: Option<(u32, es_api::RegionRect)>,
    pub editing: Option<Editing>,
    /// Where each text box and memo was drawn in the last frame, and the item menu's own size (to place it).
    pub item_boxes: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub(crate) menu_size: Rc<std::cell::Cell<Size<Pixels>>>,
    /// A memo opened from the 메모 tab on a slide not loaded yet: unfolded once it is.
    pub(crate) opening: Option<(u32, String)>,
    /// The other ready lectures of the library (id, title): a memo's 연결 offers them and names its links.
    pub lectures: Vec<(String, String)>,
    /// The recorder: 필기 made while this lecture is recorded here carries the recording's moment.
    pub recorder: Option<Entity<crate::recorder::Recorder>>,
    /// 그때 필기 재생: a recording of this lecture playing in the 녹음 tab (its id and the playhead in seconds); only the
    /// 필기 made up to that moment shows.
    pub replay: Option<(String, f64)>,
    /// The playhead of this lecture's recording selected in the 녹음 tab: a memo's "지금 재생 위치 연결".
    pub playhead: Option<(String, f64)>,
    /// The page box (web `.page-jump-input`): the focused slide's number; typed in, Enter goes there.
    page_input: Entity<InputState>,
}

impl EventEmitter<ViewerEvent> for Viewer {}

impl Viewer {
    /// `banner`: show the banner of the deck's last swap (not dismissed yet).
    #[allow(clippy::too_many_arguments)]
    pub fn new(doc: DocMeta, client: Arc<Client>, start: u32, zoom: f32, banner: bool, pens: Pens, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let start = start.clamp(1, doc.page_count.max(1));
        let annotations = cx.new(|cx| Annotations::new(&doc, client.clone(), start, cx));
        cx.observe(&annotations, |this: &mut Self, _, cx| {
            this.unfold_opening(cx);
            cx.notify();
        })
        .detach();
        let banner = doc.last_change.clone().filter(|_| banner);
        let badges = banner.as_ref().map(change_badges).unwrap_or_default();
        let page_input =
            cx.new(|cx| InputState::new(window, cx).default_value(start.to_string()).validate(|s, _| s.chars().all(|c| c.is_ascii_digit())));
        cx.subscribe_in(&page_input, window, |this: &mut Self, input, event: &InputEvent, window, cx| match event {
            // Typing replaces the number (the web's box is empty with the number as its placeholder).
            InputEvent::Focus => input.update(cx, |s, cx| s.select_all(window, cx)),
            InputEvent::PressEnter { .. } => {
                if let Ok(n) = input.read(cx).value().parse::<u32>() {
                    this.go_to(n, cx);
                }
                window.focus(&this.focus, cx);
            }
            InputEvent::Blur => {
                let shown = this.focused.to_string();
                input.update(cx, |s, cx| s.set_value(shown, window, cx));
            }
            InputEvent::Change => {}
        })
        .detach();
        Viewer {
            banner,
            badges,
            doc,
            client,
            zoom: es_core::zoom::clamp_zoom(zoom),
            scroll: UniformListScrollHandle::new(),
            images: cx.new(|_| LruImages::new(KEEP_IMAGES)),
            focus,
            focused: start,
            pending: Some(start),
            carry: None,
            zoom_anchor: None,
            column: None,
            scrolled: (0., 0.),
            centre: None,
            gesture: 0,
            annotations,
            bounds: Rc::default(),
            ink: Rc::default(),
            tool: Tool::Select,
            pens,
            selection: None,
            drag: None,
            region: None,
            qa_notes: None,
            markers_shown: true,
            editing: None,
            item_boxes: Rc::default(),
            menu_size: Rc::new(std::cell::Cell::new(size(px(360.), px(36.)))),
            opening: None,
            lectures: Vec::new(),
            recorder: None,
            replay: None,
            playhead: None,
            page_input,
        }
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// The page box's input (tests).
    pub fn page_input(&self) -> &Entity<InputState> {
        &self.page_input
    }

    /// The point of a slide under a window point as the last frame laid the slides out, and the model's slide pitch
    /// and horizontal scroll range next to the list's own (to check es_core::zoom::Column against it).
    pub fn point_at(&self, at: Point<Pixels>) -> Option<(Anchor, Measured, [Measured; 2])> {
        let column = self.column?;
        let state = self.scroll.0.borrow();
        let laid = state.base_handle.bounds();
        // (`item` is the list's own size; `contents` all the rows.)
        let pitch = f32::from(state.last_item_size?.contents.height) / column.count.max(1) as f32;
        let max = state.base_handle.max_offset();
        let (model_x, model_y) = column.max_scroll();
        let anchor = column.anchor(self.scrolled, (f32::from(at.x - laid.origin.x), f32::from(at.y - laid.origin.y)));
        Some((anchor, (pitch, column.slide_h + column.gap), [(f32::from(max.x.abs()), model_x), (f32::from(max.y.abs()), model_y)]))
    }

    /// The slides' scroller as the last frame laid it out (window coordinates).
    pub(crate) fn scroller_bounds(&self) -> Bounds<Pixels> {
        self.scroll.0.borrow().base_handle.bounds()
    }

    pub fn go_to(&mut self, slide: u32, cx: &mut Context<Self>) {
        let slide = slide.clamp(1, self.doc.page_count.max(1));
        self.scroll.scroll_to_item_strict((slide - 1) as usize, ScrollStrategy::Center);
        self.set_focused(slide, cx);
        cx.notify();
    }

    /// ‹ › of the banner: the next (previous) changed or new slide, around.
    pub fn step_change(&mut self, dir: i32, cx: &mut Context<Self>) {
        let Some(change) = &self.banner else { return };
        if let Some(slide) = step_slide(&change_slides(change), self.focused, dir) {
            self.go_to(slide, cx);
        }
    }

    pub fn dismiss_banner(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.banner.take() {
            self.badges.clear();
            cx.emit(ViewerEvent::DismissBanner { doc_id: self.doc.id.clone(), rev: change.rev });
            cx.notify();
        }
    }

    /// The banner of the deck's last swap (web DeckBanner): what changed, ‹ › through those slides, 되돌리기, ×.
    fn render_banner(&self, change: &DeckChange, cx: &mut Context<Self>) -> impl IntoElement {
        let (m, t) = (&es_i18n::msg().versions, tokens(cx));
        let apply = change.kind == "apply";
        let mut text = (if apply { m.banner_applied } else { m.banner_undone }).to_string();
        if apply {
            let counts: Vec<String> = [(change.changed.len(), m.banner_changed), (change.added.len(), m.banner_added), (change.removed.len(), m.banner_removed)]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, f)| f(n))
                .collect();
            if !counts.is_empty() {
                text = format!("{text} · {}", counts.join(" · "));
            }
        }
        let steps = !change_slides(change).is_empty();
        let (doc_id, from_rev) = (self.doc.id.clone(), self.doc.deck_rev.unwrap_or(0));
        let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
        h_flex()
            .id("deck-banner")
            .flex_none()
            .gap(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(t.border)
            .bg(t.accent_soft)
            .text_color(t.text)
            .text_size(px(13.))
            .child(div().min_w_0().child(text))
            .when(steps, |c| {
                c.child(
                    h_flex()
                        .flex_none()
                        .gap(px(2.))
                        .child(icon_btn("deck-prev", IconName::ChevronLeft, 26., 6., false, &t).tooltip(tip(m.prev)).on_click(cx.listener(|this, _, _, cx| this.step_change(-1, cx))))
                        .child(icon_btn("deck-next", IconName::ChevronRight, 26., 6., false, &t).tooltip(tip(m.next)).on_click(cx.listener(|this, _, _, cx| this.step_change(1, cx)))),
                )
            })
            .child(div().flex_1())
            .when(apply && change.undoable, |c| {
                c.child(
                    h_flex()
                        .id("deck-undo")
                        .flex_none()
                        .gap(px(4.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface)
                        .text_size(px(12.))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .child(Icon::new(IconName::Undo2).size(px(13.)))
                        .child(m.undo)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ViewerEvent::Undo { doc_id: doc_id.clone(), from_rev }))),
                )
            })
            .child(icon_btn("deck-dismiss", IconName::Close, 26., 6., false, &t).tooltip(tip(m.dismiss)).on_click(cx.listener(|this, _, _, cx| this.dismiss_banner(cx))))
    }

    fn set_focused(&mut self, slide: u32, cx: &mut Context<Self>) {
        if slide != self.focused {
            self.focused = slide;
            let zoom = self.zoom;
            self.annotations.update(cx, |a, cx| a.set_window(slide, zoom, cx));
            cx.emit(ViewerEvent::SlideChanged { doc_id: self.doc.id.clone(), slide, deck_rev: self.doc.deck_rev.unwrap_or(0) });
        }
    }

    /// − / ＋ / 맞춤 and their keys: the point at the centre stays there.
    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if let (Some(column), Some(centre)) = (self.column, self.centre) {
            self.zoom_anchor = Some((centre, (column.view_w / 2., column.view_h / 2.)));
        }
        self.zoom = zoom;
        self.carry = None;
        let focused = self.focused;
        self.annotations.update(cx, |a, cx| a.set_window(focused, zoom, cx));
        cx.emit(ViewerEvent::ZoomChanged(zoom));
        cx.notify();
    }

    /// One step of a wheel or pinch zoom to the unrounded `carry`, around `at` (window coordinates).
    fn zoom_around(&mut self, carry: f32, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(column) = self.column else { return };
        let origin = self.scroll.0.borrow().base_handle.bounds().origin;
        let at = (f32::from(at.x - origin.x), f32::from(at.y - origin.y));
        // Several steps between two frames keep the point the first one found (the scroll has not followed yet).
        let anchor = match self.zoom_anchor {
            Some((anchor, _)) => anchor,
            None => column.anchor(self.scrolled, at),
        };
        self.zoom_anchor = Some((anchor, at));
        self.carry = Some(carry);
        self.zoom = snap_zoom(carry);
        self.gesture += 1;
        cx.notify();
    }

    /// The zoom a wheel or pinch ended on is kept.
    fn commit_zoom(&mut self, cx: &mut Context<Self>) {
        if self.carry.take().is_some() {
            let (focused, zoom) = (self.focused, self.zoom);
            self.annotations.update(cx, |a, cx| a.set_window(focused, zoom, cx));
            cx.emit(ViewerEvent::ZoomChanged(self.zoom));
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !(event.modifiers.control || event.modifiers.platform) {
            return;
        }
        // The scroller has already moved by this event (its listener runs first): zoom_around anchors on where the
        // last frame showed the slides, and the next frame puts the scroll where the zoom needs it.
        let (delta, unit) = match event.delta {
            ScrollDelta::Pixels(p) => (-f32::from(p.y), WheelUnit::Pixels),
            ScrollDelta::Lines(l) => (-l.y, WheelUnit::Lines),
        };
        let carry = wheel_zoom(self.carry.unwrap_or(self.zoom), delta, unit);
        self.zoom_around(carry, event.position, cx);
        cx.stop_propagation();
        let gesture = self.gesture;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(COMMIT_ZOOM).await;
            let _ = this.update(cx, |this, cx| {
                if this.gesture == gesture {
                    this.commit_zoom(cx);
                }
            });
        })
        .detach();
    }

    fn on_pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        let carry = pinch_zoom(self.carry.unwrap_or(self.zoom), event.delta);
        self.zoom_around(carry, event.position, cx);
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.commit_zoom(cx);
        }
    }

    /// While a 필기 gesture goes on, the pointer's moves and its release anywhere in the window are its.
    fn drag_listeners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let viewer = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = viewer.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |v, cx| v.annot_move(e, cx));
                    }
                });
                let released = viewer.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = released.update(cx, |v, cx| v.annot_release(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// A slide (web `.slide-box`): a rounded card with its number in a pill at the top left (the accent on the focused
    /// slide, which an accent ring stands around), 수정 / 새로 in that pill, and 저장 안 됨 at the bottom right.
    fn slide(&self, index: usize, width: Pixels, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        // web --overlay.
        let overlay: Hsla = if cx.theme().mode.is_dark() { black().opacity(0.66) } else { Hsla::from(rgb(0x0f1219)).opacity(0.62) };
        let height = slide_height(width, self.doc.aspect_ratio);
        let slide = index as u32 + 1;
        let url = self.client.url(&slide_path::view(&self.doc.id, self.doc.deck_rev.unwrap_or(0), slide, f32::from(width) * 2.));
        let layer = self.render_layer(slide, width, height, cx);
        let draws = !self.pens.hidden && !matches!(self.tool, Tool::Select);
        let unsaved = self.annotations.read(cx).core.unsaved.contains(&slide);
        let label = h_flex()
            .absolute()
            .top(px(8.))
            .left(px(8.))
            .px(px(9.))
            .py(px(1.))
            .rounded_full()
            .bg(if focused { t.accent } else { overlay })
            .text_color(if focused { t.accent_contrast } else { white() })
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(slide.to_string())
            .when_some(self.badges.get(&slide), |label, badge| {
                let m = &es_i18n::msg().versions;
                let (text, bg, fg) = match badge {
                    Badge::Changed => (m.badge_changed, t.warn_soft, t.warn),
                    Badge::Added => (m.badge_added, t.ok_soft, t.ok),
                };
                label.child(div().ml(px(6.)).px(px(6.)).rounded_full().bg(bg).text_color(fg).text_size(px(10.5)).font_weight(FontWeight::BOLD).child(text))
            });
        div()
            .flex()
            .justify_center()
            .pb(px(GAP))
            .child(
                div()
                    .relative()
                    .w(width)
                    .h(height)
                    .rounded(px(6.))
                    .bg(white())
                    .map(|d| if focused { d.shadow_md() } else { d.shadow_sm() })
                    .when(draws, |d| d.cursor(CursorStyle::Crosshair))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.annot_press(slide, e, window, cx)))
                    // The focus ring, 3px off the card (web outline-offset).
                    .when(focused, |d| {
                        d.child(div().absolute().top(px(-6.)).left(px(-6.)).w(width + px(12.)).h(height + px(12.)).rounded(px(9.)).border_3().border_color(t.accent))
                    })
                    .child(img(url).size_full().rounded(px(6.)).object_fit(ObjectFit::Contain))
                    .children(layer)
                    .child(label)
                    .when(unsaved, |d| {
                        let m = &es_i18n::msg().annot;
                        d.child(
                            div()
                                .id("annot-unsaved")
                                .absolute()
                                .right(px(8.))
                                .bottom(px(8.))
                                .px(px(8.))
                                .py(px(1.))
                                .rounded_full()
                                .border_1()
                                .border_color(t.danger)
                                .bg(t.danger_soft)
                                .text_color(t.danger)
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(m.unsaved)
                                .tooltip(tip(m.unsaved_title)),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        // The scroller, below the bars and beside the side panel, as laid out last (before that: the window's width).
        let laid = self.scroll.0.borrow().base_handle.bounds();
        let above = if laid.size.height > px(0.) { laid.origin.y } else { px(ABOVE) };
        let view_w = if laid.size.width > px(0.) { laid.size.width } else { viewport.width };
        let fit = (view_w - px(2. * GAP)).min(px(FIT_MAX)).max(px(120.));
        // Whole pixels, as the layout rounds them: the model then is the layout.
        let width = (fit * self.zoom).round();
        let column = Column {
            view_w: f32::from(view_w),
            view_h: f32::from(viewport.height - above),
            slide_w: f32::from(width),
            slide_h: f32::from(slide_height(width, self.doc.aspect_ratio)),
            gap: GAP,
            count: self.doc.page_count as usize,
        };
        let scroll_to = |this: &Self, (x, y): (f32, f32)| this.scroll.0.borrow().base_handle.set_offset(point(px(-x), px(-y)));
        let centre = (column.view_w / 2., column.view_h / 2.);
        if let Some(slide) = self.pending.filter(|_| laid.size.width > px(0.)) {
            self.pending = None;
            self.scroll.scroll_to_item_strict((slide - 1) as usize, ScrollStrategy::Center);
            self.centre = None;
        } else if self.pending.is_some() {
            // Not laid out yet: the jump waits a frame for the scroller's own width (the side panel takes some of the
            // window's), or it would centre a slide of another size.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        } else {
            if let Some((anchor, at)) = self.zoom_anchor.take() {
                scroll_to(self, column.scroll_for(anchor, at));
            } else if let (Some(before), Some(anchor)) = (self.column, self.centre)
                && before != column
            {
                scroll_to(self, column.scroll_for(anchor, centre));
            }
            let offset = self.scroll.0.borrow().base_handle.offset();
            self.scrolled = (-f32::from(offset.x), -f32::from(offset.y));
            let anchor = column.anchor(self.scrolled, centre);
            self.centre = Some(anchor);
            self.set_focused(anchor.index as u32 + 1, cx);
        }
        self.column = Some(column);
        let focused = self.focused;
        let count = self.doc.page_count as usize;
        let list = uniform_list(
            "slides",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                range.map(|ix| this.slide(ix, width, ix as u32 + 1 == focused, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .pt(px(GAP))
        .px(px(GAP))
        .size_full();
        let zoom = self.zoom;
        let v = &es_i18n::msg().viewer;
        let t = tokens(cx);
        // The page: the focused slide's number in a box, of all (web `.page-jump`); a click types a number to go to.
        let typing = self.page_input.focus_handle(cx).is_focused(window);
        if !typing && self.page_input.read(cx).value() != focused.to_string() {
            self.page_input.update(cx, |s, cx| s.set_value(focused.to_string(), window, cx));
        }
        let page = h_flex()
            .flex_none()
            .gap(px(6.))
            .text_size(px(13.))
            .child(
                div()
                    .id("page-jump")
                    .flex()
                    .items_center()
                    .w(px(52.))
                    .h(px(28.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if typing { t.accent } else { t.border })
                    .bg(t.surface)
                    .text_color(t.text)
                    .child(Input::new(&self.page_input).appearance(false).w_full().text_align(TextAlign::Center).text_size(px(13.))),
            )
            .child(div().whitespace_nowrap().text_color(t.muted).child(format!("/ {count}")));
        let (can_out, can_in) = (zoom > ZOOM_MIN, zoom < ZOOM_MAX);
        let hover_bg = t.surface_2;
        let zooms = h_flex()
            .flex_none()
            .gap(px(2.))
            .child(
                icon_btn("zoom-out", IconName::Minus, 28., 8., !can_out, &t)
                    .tooltip(tip(v.zoom_out_title))
                    .when(can_out, |b| b.on_click(cx.listener(|this, _, _, cx| this.set_zoom(step_zoom(this.zoom, -1), cx)))),
            )
            .child(
                div()
                    .id("zoom-fit")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .min_w(px(52.))
                    .h(px(28.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .text_color(t.text)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(tip(v.fit_title))
                    .child(if zoom == 1. { v.fit.to_string() } else { zoom_percent(zoom) })
                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(1., cx))),
            )
            .child(
                icon_btn("zoom-in", IconName::Plus, 28., 8., !can_in, &t)
                    .tooltip(tip(v.zoom_in_title))
                    .when(can_in, |b| b.on_click(cx.listener(|this, _, _, cx| this.set_zoom(step_zoom(this.zoom, 1), cx)))),
            );
        // The tools fold into one button when the row has no room for them (the hint may shrink to nothing).
        let folded = f32::from(view_w) < TOOLBAR_FIXED + self.tools_width() + if self.pens.hidden { 20. } else { 0. };
        let toolbar = h_flex()
            .id("viewer-toolbar")
            .flex_none()
            .h(px(43.))
            .px(px(12.))
            .gap(px(10.))
            .border_b_1()
            .border_color(t.border)
            .bg(t.surface)
            .child(page)
            .child(self.render_tools(folded, cx))
            .child(div().id("viewer-hint").flex_1().min_w_0().truncate().text_size(px(11.)).text_color(t.muted).child(self.tool_hint()).tooltip(tip(v.keyboard_title)))
            .child(zooms);
        div()
            .id("viewer")
            .key_context("Viewer")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextSlide, _, cx| this.go_to(this.focused + 1, cx)))
            .on_action(cx.listener(|this, _: &PrevSlide, _, cx| this.go_to(this.focused.saturating_sub(1), cx)))
            .on_action(cx.listener(|this, _: &FirstSlide, _, cx| this.go_to(1, cx)))
            .on_action(cx.listener(|this, _: &LastSlide, _, cx| this.go_to(this.doc.page_count, cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(step_zoom(this.zoom, 1), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(step_zoom(this.zoom, -1), cx)))
            .on_action(cx.listener(|this, _: &ZoomFit, _, cx| this.set_zoom(1., cx)))
            .on_action(cx.listener(|this, _: &UndoAnnotation, window, cx| this.undo(window, cx)))
            .on_action(cx.listener(|this, _: &RedoAnnotation, window, cx| this.redo(window, cx)))
            // Not while typing in a box or a memo (its buttons take the focus from the text field).
            .on_action(cx.listener(|this, _: &DeleteSelected, window, cx| {
                if this.editing.is_none() {
                    this.delete_selection(window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|_, _: &FocusComposer, _, cx| cx.emit(ViewerEvent::FocusComposer)))
            .on_scroll(cx.listener(Self::on_wheel))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| this.on_pinch(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.viewer_bg)
            .child(toolbar)
            .when_some(self.banner.clone(), |c, change| c.child(self.render_banner(&change, cx)))
            .when(self.drag.is_some(), |c| c.child(self.drag_listeners(cx)))
            .child(div().flex_1().min_h_0().child(image_cache(self.images.clone()).size_full().child(list)))
    }
}

/// A bordered square button (web `.icon-btn`): `disabled` fades it (it takes no click then).
fn icon_btn(id: &'static str, icon: IconName, side: f32, radius: f32, disabled: bool, t: &Tokens) -> Stateful<Div> {
    let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded(px(radius))
        .border_1()
        .border_color(t.border)
        .bg(t.surface)
        .text_color(t.text)
        .child(Icon::new(icon).size(px(15.)))
        .map(|b| if disabled { b.opacity(0.5) } else { b.cursor_pointer().hover(move |s| s.bg(hover_bg).border_color(hover_border)) })
}

/// A size as the list measured it, and as es_core::zoom::Column has it.
pub type Measured = (f32, f32);

/// A slide's height at a width, in whole pixels.
fn slide_height(width: Pixels, aspect_ratio: f64) -> Pixels {
    let ratio = if aspect_ratio > 0. { aspect_ratio as f32 } else { 16. / 9. };
    (width / ratio).round()
}

/// A bounded image cache: GPUI's default keeps every decoded image (81 slides at 1600 px ≈ 470 MB); this one keeps
/// the most recently drawn `capacity` and frees the rest, in the GPU atlas too (the P1 viewer spike).
pub struct LruImages {
    capacity: usize,
    items: HashMap<u64, ImageCacheItem>,
    order: VecDeque<u64>,
}

impl LruImages {
    pub fn new(capacity: usize) -> Self {
        LruImages { capacity, items: HashMap::new(), order: VecDeque::new() }
    }
}

impl ImageCache for LruImages {
    fn load(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let mut hasher = DefaultHasher::new();
        resource.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(pos) = self.order.iter().position(|k| *k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key);
        while self.order.len() > self.capacity {
            let Some(old) = self.order.pop_front() else { break };
            if let Some(item) = self.items.remove(&old)
                && let Some(Ok(image)) = item.get()
            {
                cx.drop_image(image, Some(window));
            }
        }
        self.items.entry(key).or_insert_with(|| ImageCacheItem::new(resource, cx)).use_image(window)
    }
}
