// Synthetic handwriting for the G3 spike: strokes shaped like shared/ink.ts's inkOutline (a ribbon along a centre line
// sampled every ~2.5 px with quadratic segments and round ends), in slide-normalized coordinates, drawn either as GPUI
// paths every frame or rasterized once per slide size with tiny-skia.
use std::sync::Arc;

use gpui_kit::*;
use smallvec::SmallVec;

pub struct Stroke {
    left: Vec<(f32, f32)>,
    right: Vec<(f32, f32)>,
    r_start: f32,
    r_end: f32,
    pub color: u32,
}

const COLORS: [u32; 4] = [0x1d4ed8, 0xdc2626, 0x111827, 0x059669];

/// Deterministic pseudo-random strokes for one page: `count` strokes of 12–40 centre-line samples (a letter or a short
/// word written at ~1000 px slide width), in lines like handwritten notes.
pub fn page(seed: u64, count: usize) -> Vec<Stroke> {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let mut rnd = move || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((state >> 33) as f32) / ((1u64 << 31) as f32)
    };
    let (w, h) = (1000.0f32, 562.5f32);
    let mut strokes = Vec::with_capacity(count);
    for i in 0..count {
        let line = (i / 25) as f32;
        let mut x = 40.0 + (i % 25) as f32 * 36.0 + rnd() * 10.0;
        let mut y = 30.0 + (line % 20.0) * 26.0 + rnd() * 6.0;
        let n = 12 + (rnd() * 28.0) as usize;
        let mut angle = rnd() * std::f32::consts::TAU;
        let radius = 1.2 + rnd() * 1.6;
        let mut center = Vec::with_capacity(n);
        for _ in 0..n {
            center.push((x, y));
            angle += (rnd() - 0.5) * 0.9;
            x += angle.cos() * 2.5;
            y += angle.sin() * 2.5;
        }
        let mut left = Vec::with_capacity(n);
        let mut right = Vec::with_capacity(n);
        for k in 0..n {
            let a = center[k.saturating_sub(1)];
            let b = center[(k + 1).min(n - 1)];
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            let (nx, ny) = (-dy / len, dx / len);
            let r = radius * (0.8 + 0.4 * (k as f32 / n as f32));
            let (cx, cy) = center[k];
            left.push(((cx + nx * r) / w, (cy + ny * r) / h));
            right.push(((cx - nx * r) / w, (cy - ny * r) / h));
        }
        strokes.push(Stroke { left, right, r_start: radius * 0.8 / h, r_end: radius * 1.2 / h, color: COLORS[i % 4] });
    }
    strokes
}

/// One stroke as a filled GPUI path in `bounds`.
pub fn gpui_path(stroke: &Stroke, bounds: Bounds<Pixels>) -> Option<Path> {
    let (ox, oy) = (bounds.origin.x, bounds.origin.y);
    let (w, h) = (bounds.size.width, bounds.size.height);
    let p = |(x, y): (f32, f32)| point(ox + w * x, oy + h * y);
    let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let n = stroke.left.len();
    let mut b = PathBuilder::fill();
    b.move_to(p(stroke.left[0]));
    for k in 1..n - 1 {
        b.curve_to(p(mid(stroke.left[k], stroke.left[k + 1])), p(stroke.left[k]));
    }
    b.line_to(p(stroke.left[n - 1]));
    let r_end = h * stroke.r_end;
    b.arc_to(point(r_end, r_end), px(0.), false, false, p(stroke.right[n - 1]));
    for k in (1..n - 1).rev() {
        b.curve_to(p(mid(stroke.right[k], stroke.right[k - 1])), p(stroke.right[k]));
    }
    b.line_to(p(stroke.right[0]));
    let r_start = h * stroke.r_start;
    b.arc_to(point(r_start, r_start), px(0.), false, false, p(stroke.left[0]));
    b.close();
    b.build().ok()
}

/// All of a page's strokes rasterized at `width` × `height` device pixels, as an image GPUI can draw (BGRA).
pub fn raster(strokes: &[Stroke], width: u32, height: u32) -> Arc<RenderImage> {
    let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
    let (w, h) = (width as f32, height as f32);
    let p = |(x, y): (f32, f32)| (x * w, y * h);
    for stroke in strokes {
        let n = stroke.left.len();
        let mut pb = tiny_skia::PathBuilder::new();
        let (x0, y0) = p(stroke.left[0]);
        pb.move_to(x0, y0);
        for k in 1..n - 1 {
            let (cx, cy) = p(stroke.left[k]);
            let (ex, ey) = p(((stroke.left[k].0 + stroke.left[k + 1].0) / 2.0, (stroke.left[k].1 + stroke.left[k + 1].1) / 2.0));
            pb.quad_to(cx, cy, ex, ey);
        }
        let (lx, ly) = p(stroke.left[n - 1]);
        pb.line_to(lx, ly);
        let (rx, ry) = p(stroke.right[n - 1]);
        // Round end approximated by a quadratic bulge past the tip.
        pb.quad_to((lx + rx) / 2.0 + (rx - lx).abs() * 0.0, (ly + ry) / 2.0, rx, ry);
        for k in (1..n - 1).rev() {
            let (cx, cy) = p(stroke.right[k]);
            let (ex, ey) = p(((stroke.right[k].0 + stroke.right[k - 1].0) / 2.0, (stroke.right[k].1 + stroke.right[k - 1].1) / 2.0));
            pb.quad_to(cx, cy, ex, ey);
        }
        let (sx, sy) = p(stroke.right[0]);
        pb.line_to(sx, sy);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = tiny_skia::Paint::default();
            let c = stroke.color;
            paint.set_color_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
            paint.anti_alias = true;
            pixmap.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        }
    }
    let mut data = pixmap.take();
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(width, height, data).unwrap();
    let frames: SmallVec<[image::Frame; 1]> = SmallVec::from_elem(image::Frame::new(buffer), 1);
    Arc::new(RenderImage::new(frames))
}
