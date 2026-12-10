//! A lecture's slides (DESIGN §8 "Slide viewer"): all of them in one vertical scroll, fit to the width by default,
//! zoomed with − / ＋ (es_core::zoom); the focused slide is the one under the vertical centre, outlined, and kept per
//! lecture (the library reopens it there). j / ↓ / PageDown and k / ↑ / PageUp go to the next / previous slide. Only
//! the slides in view are laid out (uniform_list), and only the most recently drawn images stay decoded.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use es_api::{Client, DocMeta, slide_path};
use es_core::zoom::{ZOOM_MAX, ZOOM_MIN, step_zoom, zoom_percent};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex};
use gpui_kit::*;

/// Space around and between the slides.
const GAP: f32 = 16.;
/// The widest a slide is shown at 맞춤: past this a wide window leaves margins (the renditions are 1600 px).
const FIT_MAX: f32 = 1400.;
/// Decoded slide images kept: about 30 MB at 1600 px.
const KEEP_IMAGES: usize = 12;

actions!(viewer, [NextSlide, PrevSlide, ZoomIn, ZoomOut, ZoomFit]);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Viewer");
    cx.bind_keys([
        KeyBinding::new("j", NextSlide, ctx),
        KeyBinding::new("down", NextSlide, ctx),
        KeyBinding::new("pagedown", NextSlide, ctx),
        KeyBinding::new("k", PrevSlide, ctx),
        KeyBinding::new("up", PrevSlide, ctx),
        KeyBinding::new("pageup", PrevSlide, ctx),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomIn, ctx),
        KeyBinding::new("cmd--", ZoomOut, ctx),
        KeyBinding::new("cmd-0", ZoomFit, ctx),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-=", ZoomIn, ctx),
        KeyBinding::new("ctrl--", ZoomOut, ctx),
        KeyBinding::new("ctrl-0", ZoomFit, ctx),
    ]);
}

pub enum ViewerEvent {
    /// The focused slide changed (1-based), of this deck.
    SlideChanged { doc_id: String, slide: u32, deck_rev: u32 },
}

pub struct Viewer {
    pub doc: DocMeta,
    client: Arc<Client>,
    zoom: f32,
    scroll: UniformListScrollHandle,
    images: Entity<LruImages>,
    focus: FocusHandle,
    /// 1-based.
    pub focused: u32,
    /// The slide to bring to the centre once the list has been laid out.
    pending: Option<u32>,
}

impl EventEmitter<ViewerEvent> for Viewer {}

impl Viewer {
    pub fn new(doc: DocMeta, client: Arc<Client>, start: u32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let start = start.clamp(1, doc.page_count.max(1));
        Viewer {
            doc,
            client,
            zoom: 1.,
            scroll: UniformListScrollHandle::new(),
            images: cx.new(|_| LruImages::new(KEEP_IMAGES)),
            focus,
            focused: start,
            pending: Some(start),
        }
    }

    fn go_to(&mut self, slide: u32, cx: &mut Context<Self>) {
        let slide = slide.clamp(1, self.doc.page_count.max(1));
        self.scroll.scroll_to_item_strict((slide - 1) as usize, ScrollStrategy::Center);
        self.set_focused(slide, cx);
        cx.notify();
    }

    fn set_focused(&mut self, slide: u32, cx: &mut Context<Self>) {
        if slide != self.focused {
            self.focused = slide;
            cx.emit(ViewerEvent::SlideChanged { doc_id: self.doc.id.clone(), slide, deck_rev: self.doc.deck_rev.unwrap_or(0) });
        }
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom = zoom;
        // The focused slide stays in the middle.
        self.pending = Some(self.focused);
        cx.notify();
    }

    /// The slide under the vertical centre of the scroller, from the scroll offset and the measured slide height.
    fn slide_at_centre(&self, viewport: Pixels) -> Option<u32> {
        let state = self.scroll.0.borrow();
        let item = state.last_item_size?.item.height;
        if item <= px(0.) {
            return None;
        }
        let top = -state.base_handle.offset().y;
        let centre = top + viewport / 2. - px(GAP);
        let index = (centre / item).floor().max(0.) as u32;
        Some((index + 1).min(self.doc.page_count.max(1)))
    }

    fn slide(&self, index: usize, width: Pixels, focused: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let ratio = if self.doc.aspect_ratio > 0. { self.doc.aspect_ratio as f32 } else { 16. / 9. };
        let height = width / ratio;
        let slide = index as u32 + 1;
        let url = self.client.url(&slide_path::view(&self.doc.id, self.doc.deck_rev.unwrap_or(0), slide, f32::from(width) * 2.));
        div()
            .flex()
            .justify_center()
            .pb(px(GAP))
            .child(
                div()
                    .relative()
                    .w(width)
                    .h(height)
                    .bg(white())
                    .shadow_sm()
                    .border_2()
                    .border_color(if focused { theme.ring } else { transparent_black() })
                    .child(img(url).size_full().object_fit(ObjectFit::Contain))
                    .child(
                        div()
                            .absolute()
                            .top_1()
                            .left_1()
                            .px_1p5()
                            .rounded_sm()
                            .text_xs()
                            .bg(black().opacity(0.55))
                            .text_color(white())
                            .child(slide.to_string()),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let viewport = window.viewport_size();
        // The scroller's size: the window less the top bar and the toolbar (close enough for the centre line).
        let scroller_h = viewport.height - px(88.);
        if let Some(slide) = self.pending.take() {
            self.scroll.scroll_to_item_strict((slide - 1) as usize, ScrollStrategy::Center);
        } else if let Some(slide) = self.slide_at_centre(scroller_h) {
            self.set_focused(slide, cx);
        }
        let fit = (viewport.width - px(2. * GAP)).min(px(FIT_MAX)).max(px(120.));
        let width = fit * self.zoom;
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
        let toolbar = h_flex()
            .flex_none()
            .px_4()
            .py_1p5()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .child(div().text_sm().text_color(theme.muted_foreground).child(format!("p.{focused} / {count}")))
            .child(div().flex_1())
            .child(
                Button::new("zoom-out")
                    .small()
                    .ghost()
                    .icon(IconName::Minus)
                    .disabled(zoom <= ZOOM_MIN)
                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(step_zoom(this.zoom, -1), cx))),
            )
            .child(
                Button::new("zoom-fit")
                    .small()
                    .ghost()
                    .label(if zoom == 1. { es_i18n::msg().viewer.fit.to_string() } else { zoom_percent(zoom) })
                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(1., cx))),
            )
            .child(
                Button::new("zoom-in")
                    .small()
                    .ghost()
                    .icon(IconName::Plus)
                    .disabled(zoom >= ZOOM_MAX)
                    .on_click(cx.listener(|this, _, _, cx| this.set_zoom(step_zoom(this.zoom, 1), cx))),
            );
        div()
            .id("viewer")
            .key_context("Viewer")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextSlide, _, cx| this.go_to(this.focused + 1, cx)))
            .on_action(cx.listener(|this, _: &PrevSlide, _, cx| this.go_to(this.focused.saturating_sub(1), cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(step_zoom(this.zoom, 1), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(step_zoom(this.zoom, -1), cx)))
            .on_action(cx.listener(|this, _: &ZoomFit, _, cx| this.set_zoom(1., cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.muted)
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(image_cache(self.images.clone()).size_full().child(list)))
    }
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
