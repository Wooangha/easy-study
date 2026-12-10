// Math in markdown as SVG made by MathJax (the spike calls a Node helper; the app will call the planned
// POST /api/math), drawn as images: inline formulas sit on the text baseline, display formulas are centered blocks.
// A formula without an SVG yet, or one MathJax could not parse, shows its TeX source, like KaTeX's throwOnError:false.
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;

use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast as mdast,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct Request<'a> {
    tex: &'a str,
    display: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    tex: String,
    display: bool,
    svg: String,
    width_ex: f32,
    height_ex: f32,
    valign_ex: f32,
    error: Option<bool>,
}

pub struct MathSvg {
    pub image: Arc<Image>,
    pub width_ex: f32,
    pub height_ex: f32,
    pub valign_ex: f32,
}

pub type MathCache = Arc<HashMap<(String, bool), MathSvg>>;

/// Renders every formula in one Node call; `color` replaces MathJax's currentColor (an image has no inherited color).
pub fn render_all(helper: &str, formulas: &[(String, bool)], color: Hsla) -> MathCache {
    let requests: Vec<Request> = formulas.iter().map(|(tex, display)| Request { tex, display: *display }).collect();
    let mut child = Command::new("node")
        .arg(helper)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node");
    child.stdin.take().unwrap().write_all(&serde_json::to_vec(&requests).unwrap()).unwrap();
    let out = child.wait_with_output().expect("tex2svg");
    let responses: Vec<Response> = serde_json::from_slice(&out.stdout).expect("tex2svg output");
    let rgba = Rgba::from(color);
    let hex = format!(
        "#{:02x}{:02x}{:02x}",
        (rgba.r * 255.0) as u8,
        (rgba.g * 255.0) as u8,
        (rgba.b * 255.0) as u8
    );
    Arc::new(
        responses
            .into_iter()
            .filter(|r| r.error != Some(true))
            .map(|r| {
                let svg = r.svg.replace("currentColor", &hex);
                let image = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
                ((r.tex, r.display), MathSvg { image, width_ex: r.width_ex, height_ex: r.height_ex, valign_ex: r.valign_ex })
            })
            .collect(),
    )
}

struct Formula {
    tex: String,
}

/// 1ex in pixels for a font size; MathJax's default ex/em ratio.
fn ex(font_size: Pixels) -> Pixels {
    font_size * 0.5
}

pub struct InlineMath(pub MathCache);

impl MarkdownPlugin for InlineMath {
    fn name(&self) -> &str {
        "math"
    }

    fn parse(&self, node: &mdast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::InlineMath(math) = node else { return None };
        Some(MarkdownNode::new("math", Formula { tex: math.value.clone() }).text(math.value.clone()))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let formula = node.data::<Formula>()?;
        let svg = self.0.get(&(formula.tex.clone(), false))?;
        let ex = ex(context.font_size());
        let height = ex * svg.height_ex;
        // MathJax's vertical-align is the depth below the baseline (negative), so the baseline is that far above the
        // bottom edge.
        let baseline = height + ex * svg.valign_ex;
        Some(InlineElement::new(img(svg.image.clone()).w(ex * svg.width_ex).h(height)).with_baseline(baseline))
    }
}

pub struct DisplayMath(pub MathCache);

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

    fn render(&self, node: &MarkdownNode, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let formula = node.data::<Formula>();
        let svg = formula.and_then(|f| self.0.get(&(f.tex.clone(), true)));
        let ex = ex(window.text_style().font_size.to_pixels(window.rem_size()));
        let body = match svg {
            Some(svg) => img(svg.image.clone()).w(ex * svg.width_ex).h(ex * svg.height_ex).into_any_element(),
            None => formula.map(|f| f.tex.clone()).unwrap_or_default().into_any_element(),
        };
        div().w_full().flex().justify_center().py_2().child(body)
    }
}
