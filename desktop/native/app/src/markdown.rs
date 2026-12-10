//! Markdown as the LLM writes it (정리본, later chat; web/src/components/Markdown.tsx): GFM tables and code through
//! gpui-component's TextView, math through the server's MathJax (POST /api/math, DESIGN §30) drawn as images — inline
//! formulas on the text baseline, display formulas centred — and remote images never loaded: a label that opens the
//! link in the browser instead. The delimiters LLMs write (\( \), \[ \], `$$` inside a line) are made remark-math's
//! first (es_core::markdown, the web's normalizeMathDelimiters).
//!
//! The formulas are asked for once per app: every TextView shares MathStore, a global. A formula not there yet shows
//! its TeX, as does one MathJax refused (KaTeX's throwOnError: false on the web); when an answer arrives every
//! markdown view lays out again.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use es_api::Client;
use es_core::types::{MATH_MAX_ITEMS, MATH_MAX_TEX_CHARS, MathRequestItem, MathResult};
use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView,
    TextViewState, markdown_ast as mdast,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::*;

type Key = (String, bool);

struct Svg {
    svg: String,
    width_ex: f32,
    height_ex: f32,
    valign_ex: f32,
}

/// The formulas of the whole app.
#[derive(Default)]
pub struct MathStore {
    client: Option<Arc<Client>>,
    /// None: no image (MathJax refused it, or the server could not be asked): its TeX shows.
    done: HashMap<Key, Option<Svg>>,
    /// Each formula's image per text color (an image does not inherit the color; MathJax draws in currentColor).
    images: HashMap<(Key, u32), Arc<Image>>,
    queued: Vec<Key>,
    asked: HashSet<Key>,
    flushing: bool,
    views: Vec<WeakEntity<TextViewState>>,
}

impl Global for MathStore {}

/// The server formulas are asked of (a new server: the formulas it could not be asked for are asked again).
pub fn set_math_client(client: Option<Arc<Client>>, cx: &mut App) {
    let store = cx.default_global::<MathStore>();
    store.client = client;
    store.done.retain(|_, svg| svg.is_some());
    store.asked.retain(|key| store.done.contains_key(key));
}

/// A markdown view of `text` (selectable; the caller decides on scrolling).
pub fn new_view(text: &str, cx: &mut App) -> Entity<TextViewState> {
    let view = cx.new(|cx| TextViewState::markdown(&es_core::markdown::normalize_math_delimiters(text), cx).selectable(true));
    cx.default_global::<MathStore>().views.push(view.downgrade());
    view
}

/// Replaces the text of a view made by new_view.
pub fn set_text(view: &Entity<TextViewState>, text: &str, cx: &mut App) {
    let text = es_core::markdown::normalize_math_delimiters(text);
    view.update(cx, |state, cx| state.set_text(&text, cx));
}

/// The plugins every markdown view of the app uses.
pub fn extensions() -> MarkdownExtensions {
    MarkdownExtensions::default().plugin(InlineMath).plugin(DisplayMath).plugin(RemoteImage)
}

/// The element of a view made by new_view: links open in the browser (web pages and mail only).
pub fn render(view: &Entity<TextViewState>, extensions: &MarkdownExtensions) -> TextView {
    TextView::new(view).markdown_extensions(extensions.clone()).on_link_click(|url, _, _, cx| open_link(url, cx))
}

fn open_link(url: &str, cx: &mut App) {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:") {
        cx.open_url(url.trim());
    }
}

fn color_key(color: Hsla) -> u32 {
    let rgba = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    (byte(rgba.r) << 16) | (byte(rgba.g) << 8) | byte(rgba.b)
}

/// The image of a formula and its size in ex (width, height, vertical-align); None while it is on its way, or when
/// it has none (then the TeX shows).
fn formula(tex: &str, display: bool, color: Hsla, cx: &mut App) -> Option<(Arc<Image>, f32, f32, f32)> {
    let key = (tex.to_string(), display);
    let mut flush = false;
    let found = cx.update_default_global(|store: &mut MathStore, _| {
        match store.done.get(&key) {
            Some(Some(svg)) => {
                let color = color_key(color);
                let image = store.images.entry((key.clone(), color)).or_insert_with(|| {
                    let svg = svg.svg.replace("currentColor", &format!("#{color:06x}"));
                    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
                });
                Some((image.clone(), svg.width_ex, svg.height_ex, svg.valign_ex))
            }
            Some(None) => None,
            None => {
                if tex.chars().count() <= MATH_MAX_TEX_CHARS && store.asked.insert(key.clone()) {
                    store.queued.push(key.clone());
                    flush = !store.flushing;
                    store.flushing = true;
                }
                None
            }
        }
    });
    if flush {
        cx.defer(ask);
    }
    found
}

/// Asks the server for the formulas queued, MATH_MAX_ITEMS at a time, then lays every markdown view out again.
fn ask(cx: &mut App) {
    let batch = cx.update_default_global(|store: &mut MathStore, _| {
        let client = store.client.clone().filter(|_| !store.queued.is_empty());
        let Some(client) = client else {
            store.flushing = false;
            return None;
        };
        let n = store.queued.len().min(MATH_MAX_ITEMS);
        Some((client, store.queued.drain(..n).collect::<Vec<Key>>()))
    });
    let Some((client, keys)) = batch else { return };
    let items = keys.iter().map(|(tex, display)| MathRequestItem { tex: tex.clone(), display: *display }).collect();
    let task = cx.background_executor().spawn(async move { client.math(items) });
    cx.spawn(async move |cx| {
        let answer = task.await;
        cx.update(|cx| {
            let views = cx.update_default_global(|store: &mut MathStore, _| {
                let results: Vec<Option<MathResult>> = match answer {
                    Ok(results) => results.into_iter().map(Some).collect(),
                    Err(_) => Vec::new(),
                };
                for (ix, key) in keys.into_iter().enumerate() {
                    let svg = match results.get(ix) {
                        Some(Some(MathResult::Rendered(r))) => Some(Svg {
                            svg: r.svg.clone(),
                            width_ex: r.width_ex as f32,
                            height_ex: r.height_ex as f32,
                            valign_ex: r.valign_ex as f32,
                        }),
                        _ => None,
                    };
                    store.done.insert(key, svg);
                }
                store.views.retain(|view| view.upgrade().is_some());
                store.views.clone()
            });
            for view in views.iter().filter_map(WeakEntity::upgrade) {
                view.update(cx, |state, cx| state.invalidate_inline_layout(cx));
            }
            ask(cx);
        });
    })
    .detach();
}

struct Formula {
    tex: String,
}

/// 1ex in pixels at a font size (MathJax's default ex/em ratio).
fn ex(font_size: Pixels) -> Pixels {
    font_size * 0.5
}

struct InlineMath;

impl MarkdownPlugin for InlineMath {
    fn name(&self) -> &str {
        "math"
    }

    fn parse(&self, node: &mdast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::InlineMath(math) = node else { return None };
        Some(MarkdownNode::new("math", Formula { tex: math.value.clone() }).text(math.value.clone()))
    }

    fn render_inline(&self, node: &MarkdownNode, context: &InlineRenderContext, _: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let tex = &node.data::<Formula>()?.tex;
        let (image, width, height, valign) = formula(tex, false, context.text_style().color, cx)?;
        let ex = ex(context.font_size());
        // Whole pixels, as the layout has them: a baseline past the measured height is refused (the TeX shows).
        let (w, h) = ((ex * width).ceil(), (ex * height).round().max(px(1.)));
        // MathJax's vertical-align is the depth below the baseline (negative): the baseline is that far above the
        // bottom edge.
        let baseline = (h + ex * valign).round().clamp(px(0.), h);
        Some(InlineElement::new(img(image).w(w).h(h)).with_baseline(baseline))
    }
}

struct DisplayMath;

impl MarkdownPlugin for DisplayMath {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "math-block"
    }

    fn parse(&self, node: &mdast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::Math(math) = node else { return None };
        Some(MarkdownNode::new("math-block", Formula { tex: math.value.clone() }).text(math.value.clone()))
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let tex = node.data::<Formula>().map(|f| f.tex.clone()).unwrap_or_default();
        let style = window.text_style();
        let ex = ex(style.font_size.to_pixels(window.rem_size()));
        let body = match formula(&tex, true, style.color, cx) {
            Some((image, width, height, _)) => img(image).w(ex * width).h(ex * height).flex_none().into_any_element(),
            None => div().font_family(cx.theme().mono_font_family.clone()).text_sm().child(tex).into_any_element(),
        };
        div().id("math").w_full().overflow_x_scroll().flex().justify_center().py_2().child(body)
    }
}

/// A remote image is never loaded by itself (it would tell its server the page was read): its name and host,
/// clickable (web: BlockedImage in Markdown.tsx).
struct RemoteImage;

struct ImageLink {
    url: String,
    label: String,
}

impl MarkdownPlugin for RemoteImage {
    fn name(&self) -> &str {
        "remote-image"
    }

    fn parse(&self, node: &mdast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::Image(image) = node else { return None };
        let label = blocked_image_label(&image.alt, &image.url);
        Some(MarkdownNode::new("remote-image", ImageLink { url: image.url.clone(), label: label.clone() }).text(label))
    }

    fn render_inline(&self, node: &MarkdownNode, _: &InlineRenderContext, _: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let link = node.data::<ImageLink>()?;
        let url = link.url.clone();
        let theme = cx.theme();
        let element = h_flex()
            .id(SharedString::from(format!("image-{}", link.url)))
            .gap_1()
            .text_color(theme.link)
            .cursor_pointer()
            .child(Icon::new(IconName::Image).xsmall())
            .child(link.label.clone())
            .on_click(move |_, _, cx| open_link(&url, cx));
        Some(InlineElement::new(element))
    }
}

/// "name (host)", the name "외부 이미지" when there is none, no host when the URL has none.
pub fn blocked_image_label(alt: &str, url: &str) -> String {
    let alt = alt.trim();
    let name = if alt.is_empty() { es_i18n::msg().digest.external_image.to_string() } else { alt.to_string() };
    let host = url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .map(|host| host.rsplit_once('@').map_or(host, |(_, h)| h))
        .unwrap_or_default();
    if host.is_empty() { name } else { format!("{name} ({host})") }
}

/// No formula is on its way (tests).
pub fn math_idle(cx: &App) -> bool {
    cx.try_global::<MathStore>().is_none_or(|store| !store.flushing)
}

/// Whether a formula came back as an image (None: never asked for, or on its way).
pub fn math_rendered(tex: &str, display: bool, cx: &App) -> Option<bool> {
    cx.try_global::<MathStore>()?.done.get(&(tex.to_string(), display)).map(Option::is_some)
}
