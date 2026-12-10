//! 필기 drawn on a slide (DESIGN §25, §29): bands and outlines and 펜 strokes painted on a canvas over the slide image,
//! text boxes and memos as elements over it. Every geometry is a fraction of the slide image; a stroke's outline
//! (es_core::ink, the web client's path to the tenth of a pixel) is computed once per stroke in a box REF_H tall and
//! scaled to the slide as drawn.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use es_api::{AnnotationColor, AnnotationItem, ItemKind, RegionRect, SlideAnnotations};
use es_core::ink::{InkPoint, PathCmd, decode_ink_points, ink_outline};
use gpui_kit::*;

/// The height of the box stroke outlines are computed in (shared/ink.ts INK_SIMPLIFY_HEIGHT: the same detail).
pub const REF_H: f64 = 1000.;
/// A band's opacity (the web's fill-opacity, without its multiply blend).
const BAND_ALPHA: f32 = 0.42;

fn rgb_hex(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// The color of a band, an outline, a text box or a memo (the web's --annot-*).
pub fn annot_color(color: AnnotationColor) -> Hsla {
    rgb_hex(match color {
        AnnotationColor::Yellow => 0xffd23f,
        AnnotationColor::Green => 0x5fd68a,
        AnnotationColor::Pink => 0xff7fb0,
        AnnotationColor::Blue => 0x6fb0ff,
        AnnotationColor::Black => 0x1c2230,
        AnnotationColor::Red => 0xc62828,
    })
}

/// The color of 펜 ink (the web's --ink-*): darker, opaque.
pub fn ink_color(color: AnnotationColor) -> Hsla {
    rgb_hex(match color {
        AnnotationColor::Black => 0x1c2230,
        AnnotationColor::Blue => 0x1f4fbf,
        AnnotationColor::Red => 0xc62828,
        AnnotationColor::Green => 0x1b7a3d,
        other => return annot_color(other),
    })
}

/// The pixels of a fraction of the slide.
pub fn to_bounds(slide: Bounds<Pixels>, r: &RegionRect) -> Bounds<Pixels> {
    let (w, h) = (slide.size.width, slide.size.height);
    Bounds::new(point(slide.origin.x + w * r.x as f32, slide.origin.y + h * r.y as f32), size(w * r.w as f32, h * r.h as f32))
}

/// The slide fraction of a window point (not clamped).
pub fn to_slide(slide: Bounds<Pixels>, at: Point<Pixels>) -> (f64, f64) {
    let x = f32::from(at.x - slide.origin.x) / f32::from(slide.size.width).max(1.);
    let y = f32::from(at.y - slide.origin.y) / f32::from(slide.size.height).max(1.);
    (x as f64, y as f64)
}

/// Stroke outlines, computed once per stroke (the same id with the same points, rect, width and slide aspect).
#[derive(Default)]
pub struct InkCache {
    outlines: HashMap<String, (u64, Arc<Vec<PathCmd>>)>,
}

impl InkCache {
    pub fn outline(&mut self, item: &AnnotationItem, aspect: f64) -> Option<Arc<Vec<PathCmd>>> {
        let ItemKind::Ink { rect, width, pts } = &item.kind else { return None };
        let mut h = DefaultHasher::new();
        pts.hash(&mut h);
        for v in [rect.x, rect.y, rect.w, rect.h, *width, aspect] {
            v.to_bits().hash(&mut h);
        }
        let key = h.finish();
        if let Some((k, cmds)) = self.outlines.get(&item.id)
            && *k == key
        {
            return Some(cmds.clone());
        }
        let points = decode_ink_points(pts, rect);
        let cmds = Arc::new(ink_outline(&points, *width, REF_H * aspect, REF_H));
        self.outlines.insert(item.id.clone(), (key, cmds.clone()));
        Some(cmds)
    }

    /// Forgets the strokes that are no longer shown (a lecture closed, slides dropped).
    pub fn retain(&mut self, ids: &HashSet<String>) {
        self.outlines.retain(|id, _| ids.contains(id));
    }
}

/// The outline of a stroke being written (not cached: it changes every move).
pub fn live_outline(points: &[InkPoint], width: f64, aspect: f64) -> Vec<PathCmd> {
    ink_outline(points, width, REF_H * aspect, REF_H)
}

/// A filled path of outline commands (in the REF_H box) scaled into the slide's bounds; nonzero, as the web's SVG.
pub fn fill_path(cmds: &[PathCmd], slide: Bounds<Pixels>, aspect: f64) -> Option<Path> {
    let sx = f32::from(slide.size.width) / (REF_H * aspect) as f32;
    let sy = f32::from(slide.size.height) / REF_H as f32;
    let p = |x: f64, y: f64| point(slide.origin.x + px(x as f32 * sx), slide.origin.y + px(y as f32 * sy));
    let mut b = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
    for cmd in cmds {
        match *cmd {
            PathCmd::Move(x, y) => b.move_to(p(x, y)),
            PathCmd::Line(x, y) => b.line_to(p(x, y)),
            PathCmd::Quad(cx, cy, x, y) => b.curve_to(p(x, y), p(cx, cy)),
            PathCmd::Arc { r, large, sweep, x, y } => b.arc_to(point(px(r as f32 * sx), px(r as f32 * sy)), px(0.), large, sweep, p(x, y)),
            PathCmd::ArcRel { r, large, sweep, dx, dy } => {
                b.relative_arc_to(point(px(r as f32 * sx), px(r as f32 * sy)), px(0.), large, sweep, point(px(dx as f32 * sx), px(dy as f32 * sy)))
            }
            PathCmd::Close => b.close(),
        }
    }
    b.build().ok()
}

/// An ellipse inscribed in `r`, stroked `width` px wide (dashed when `dash`).
fn ellipse_path(r: Bounds<Pixels>, width: Pixels, dash: bool) -> Option<Path> {
    let (rx, ry) = (r.size.width / 2., r.size.height / 2.);
    let (cx, cy) = (r.origin.x + rx, r.origin.y + ry);
    let mut b = PathBuilder::stroke(width);
    if dash {
        b = b.dash_array(&[px(6.), px(4.)]);
    }
    b.move_to(point(cx + rx, cy));
    b.arc_to(point(rx, ry), px(0.), false, true, point(cx - rx, cy));
    b.arc_to(point(rx, ry), px(0.), false, true, point(cx + rx, cy));
    b.close();
    b.build().ok()
}

/// What the canvas paints besides the items: the selection, strokes under the eraser, a draft.
#[derive(Default)]
pub struct Overlay {
    pub selected: HashSet<String>,
    pub erasing: HashSet<String>,
    /// A band or shape being drawn: the tool's look, at this rect.
    pub draft: Option<Draft>,
    /// The stroke being written: its outline (REF_H box) and ink.
    pub live: Option<(Vec<PathCmd>, Hsla)>,
    /// The marquee of 범위 선택.
    pub marquee: Option<RegionRect>,
}

#[derive(Clone, Debug)]
pub enum Draft {
    Band(RegionRect, AnnotationColor),
    /// 텍스트 형광 over the words dragged across: a band per line.
    Bands(Vec<RegionRect>, AnnotationColor),
    Rect(RegionRect, AnnotationColor),
    Ellipse(RegionRect, AnnotationColor),
    /// A text box being dragged out.
    Box(RegionRect),
}

/// Paints a slide's bands, outlines and strokes (text boxes and memos are elements: `overlay_elements`).
pub fn paint(slide: Bounds<Pixels>, doc: &SlideAnnotations, aspect: f64, cache: &mut InkCache, overlay: &Overlay, accent: Hsla, window: &mut Window) {
    for item in &doc.items {
        let selected = overlay.selected.contains(&item.id);
        match &item.kind {
            ItemKind::Highlight { rect } => window.paint_quad(fill(to_bounds(slide, rect), annot_color(item.color).opacity(BAND_ALPHA))),
            ItemKind::TextHighlight { rects, .. } => {
                for r in rects {
                    window.paint_quad(fill(to_bounds(slide, r), annot_color(item.color).opacity(BAND_ALPHA)));
                }
            }
            ItemKind::Rect { rect } => window.paint_quad(quad(
                to_bounds(slide, rect),
                px(0.),
                transparent_black(),
                px(3.),
                if selected { accent } else { annot_color(item.color) },
                if selected { BorderStyle::Dashed } else { BorderStyle::Solid },
            )),
            ItemKind::Ellipse { rect } => {
                if let Some(path) = ellipse_path(to_bounds(slide, rect), px(3.), selected) {
                    window.paint_path(path, if selected { accent } else { annot_color(item.color) });
                }
            }
            ItemKind::Ink { .. } => {
                if let Some(cmds) = cache.outline(item, aspect)
                    && let Some(path) = fill_path(&cmds, slide, aspect)
                {
                    let color = ink_color(item.color);
                    window.paint_path(path, if overlay.erasing.contains(&item.id) { color.opacity(0.25) } else { color });
                }
            }
            ItemKind::Text { .. } | ItemKind::Memo { .. } => {}
        }
        // A selected band or stroke: its box, dashed.
        if selected && matches!(item.kind, ItemKind::Highlight { .. } | ItemKind::TextHighlight { .. } | ItemKind::Ink { .. }) {
            let r = es_core::annotations::item_bounds(item);
            window.paint_quad(quad(to_bounds(slide, &r), px(0.), transparent_black(), px(1.5), accent, BorderStyle::Dashed));
        }
    }
    match &overlay.draft {
        Some(Draft::Band(r, color)) => window.paint_quad(fill(to_bounds(slide, r), annot_color(*color).opacity(BAND_ALPHA))),
        Some(Draft::Bands(rects, color)) => {
            for r in rects {
                window.paint_quad(fill(to_bounds(slide, r), annot_color(*color).opacity(BAND_ALPHA)));
            }
        }
        Some(Draft::Rect(r, color)) => window.paint_quad(quad(to_bounds(slide, r), px(0.), transparent_black(), px(3.), annot_color(*color), BorderStyle::Solid)),
        Some(Draft::Ellipse(r, color)) => {
            if let Some(path) = ellipse_path(to_bounds(slide, r), px(3.), false) {
                window.paint_path(path, annot_color(*color));
            }
        }
        Some(Draft::Box(r)) => window.paint_quad(quad(to_bounds(slide, r), px(3.), accent.opacity(0.08), px(2.), accent, BorderStyle::Dashed)),
        None => {}
    }
    if let Some((cmds, color)) = &overlay.live
        && let Some(path) = fill_path(cmds, slide, aspect)
    {
        window.paint_path(path, *color);
    }
    if let Some(r) = overlay.marquee {
        window.paint_quad(quad(to_bounds(slide, &r), px(0.), accent.opacity(0.07), px(1.5), accent, BorderStyle::Dashed));
    }
}

/// The selection handles of a rect (8) or a band (its 2 ends), as window bounds 10 px square.
pub fn handle_bounds(slide: Bounds<Pixels>, rect: &RegionRect, handle: es_core::annotations::Handle) -> Bounds<Pixels> {
    let (x, y) = handle.at(rect);
    let c = point(slide.origin.x + slide.size.width * x as f32, slide.origin.y + slide.size.height * y as f32);
    Bounds::new(point(c.x - px(5.), c.y - px(5.)), size(px(10.), px(10.)))
}

pub fn paint_handles(slide: Bounds<Pixels>, rect: &RegionRect, handles: &[es_core::annotations::Handle], accent: Hsla, window: &mut Window) {
    for &h in handles {
        window.paint_quad(quad(handle_bounds(slide, rect, h), px(2.), white(), px(1.5), accent, BorderStyle::Solid));
    }
}
