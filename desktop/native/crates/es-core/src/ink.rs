//! 펜 strokes (DESIGN §29; shared/ink.ts, checked against its answers in tests/golden/ink.json): the point encoding of
//! InkItem.pts, simplification, the filled outline a stroke is drawn as (its width follows the pen pressure) and hit
//! testing. Points are normalised 0..1 to the slide image; the outline and every distance are in pixels of a box
//! `w` × `h` with the image's aspect.
//!
//! The arithmetic is JavaScript's: Math.round (halves up), Math.hypot (V8's scaled, compensated sum), so the outline
//! is the same path the web client draws, to the tenth of a pixel it prints.

use crate::types::RegionRect;

/// One sample: x, y on the image (0..1) and the pen pressure (0..1; NO_PRESSURE for a mouse or a finger).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkPoint {
    pub x: f64,
    pub y: f64,
    pub p: f64,
}

/// The pressure of input without one: a stroke of the nominal width.
pub const NO_PRESSURE: f64 = 0.5;
pub const INK_POINT_CHARS: usize = 5;
/// The box height the points are simplified in (px); the width follows the image's aspect.
pub const INK_SIMPLIFY_HEIGHT: f64 = 1000.;
/// Points of one stroke after simplification (shared/types.ts MAX_INK_POINTS).
pub const MAX_INK_POINTS: usize = 2000;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const COORD_MAX: f64 = 4095.;
const PRESSURE_MAX: f64 = 63.;
/// inkOutline samples the centre line so neighbours are at most this far apart (px).
const CURVE_STEP_PX: f64 = 2.5;

fn value(c: u8) -> Option<u32> {
    ALPHABET.iter().position(|&a| a == c).map(|v| v as u32)
}

fn clamp01(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}

/// JavaScript's Math.round: the nearest integer, halves towards +∞.
pub fn js_round(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let f = x.floor();
    if x - f >= 0.5 { f + 1. } else { f }
}

/// V8's Math.hypot: the largest magnitude factored out, the squares summed with Kahan compensation.
pub fn js_hypot(values: &[f64]) -> f64 {
    let mut max = 0f64;
    let mut nan = false;
    for v in values {
        let a = v.abs();
        if a == f64::INFINITY {
            return f64::INFINITY;
        }
        if a.is_nan() {
            nan = true;
        } else if a > max {
            max = a;
        }
    }
    if nan {
        return f64::NAN;
    }
    if max == 0. {
        return 0.;
    }
    let (mut sum, mut compensation) = (0f64, 0f64);
    for v in values {
        let n = v.abs() / max;
        let summand = n * n - compensation;
        let preliminary = sum + summand;
        compensation = (preliminary - sum) - summand;
        sum = preliminary;
    }
    sum.sqrt() * max
}

fn hypot2(x: f64, y: f64) -> f64 {
    js_hypot(&[x, y])
}

/// Encodes points (image coordinates) relative to `rect` (InkItem.pts). Points outside the rect are clamped to it.
pub fn encode_ink_points(points: &[InkPoint], rect: &RegionRect) -> String {
    let mut out = String::with_capacity(points.len() * INK_POINT_CHARS);
    for pt in points {
        let qx = js_round(clamp01(if rect.w > 0. { (pt.x - rect.x) / rect.w } else { 0. }) * COORD_MAX) as usize;
        let qy = js_round(clamp01(if rect.h > 0. { (pt.y - rect.y) / rect.h } else { 0. }) * COORD_MAX) as usize;
        let qp = js_round(clamp01(pt.p) * PRESSURE_MAX) as usize;
        for v in [qx >> 6, qx & 63, qy >> 6, qy & 63, qp] {
            out.push(ALPHABET[v] as char);
        }
    }
    out
}

/// The points of InkItem.pts in image coordinates (empty when `pts` is not a valid encoding).
pub fn decode_ink_points(pts: &str, rect: &RegionRect) -> Vec<InkPoint> {
    let bytes = pts.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(INK_POINT_CHARS) {
        return Vec::new();
    }
    let Some(values) = bytes.iter().map(|&b| value(b)).collect::<Option<Vec<u32>>>() else { return Vec::new() };
    values
        .chunks(INK_POINT_CHARS)
        .map(|v| {
            let qx = ((v[0] << 6) | v[1]) as f64;
            let qy = ((v[2] << 6) | v[3]) as f64;
            InkPoint { x: rect.x + (qx / COORD_MAX) * rect.w, y: rect.y + (qy / COORD_MAX) * rect.h, p: v[4] as f64 / PRESSURE_MAX }
        })
        .collect()
}

/// The width factor of a pressure: 0.7 … 1.3 times the nominal width, 1 at NO_PRESSURE.
pub fn ink_pressure_scale(p: f64) -> f64 {
    0.7 + 0.6 * clamp01(p)
}

/// The stroke's radius in px at full pressure, for a box `h` px tall.
pub fn ink_max_radius(width: f64, h: f64) -> f64 {
    (width * h * ink_pressure_scale(1.)) / 2.
}

/// The stored rect of a stroke: the points' bounding box padded by its widest half width (`aspect` = the image's
/// width / height), clamped to the image, at least 0.001 wide and tall, on the 4-decimal grid (rounded outwards).
pub fn ink_rect(points: &[InkPoint], width: f64, aspect: f64) -> RegionRect {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for pt in points {
        x0 = x0.min(pt.x);
        y0 = y0.min(pt.y);
        x1 = x1.max(pt.x);
        y1 = y1.max(pt.y);
    }
    if !x0.is_finite() {
        return RegionRect { x: 0., y: 0., w: 0.001, h: 0.001 };
    }
    let pad_y = (width * ink_pressure_scale(1.)) / 2.;
    let pad_x = pad_y / if aspect > 0. { aspect } else { 1. };
    let down = |v: f64| (clamp01(v) * 1e4).floor() / 1e4;
    let up = |v: f64| (clamp01(v) * 1e4).ceil() / 1e4;
    let (mut left, mut top, mut right, mut bottom) = (down(x0 - pad_x), down(y0 - pad_y), up(x1 + pad_x), up(y1 + pad_y));
    if right - left < 0.001 {
        (left, right) = if left + 0.001 <= 1. { (left, left + 0.001) } else { (right - 0.001, right) };
    }
    if bottom - top < 0.001 {
        (top, bottom) = if top + 0.001 <= 1. { (top, top + 0.001) } else { (bottom - 0.001, bottom) };
    }
    let r4 = |v: f64| js_round(v * 1e4) / 1e4;
    RegionRect { x: r4(left), y: r4(top), w: r4(right - left), h: r4(bottom - top) }
}

/// The indices of the points simplification keeps (Ramer–Douglas–Peucker in px of a box INK_SIMPLIFY_HEIGHT tall, the
/// pressure counted as a third axis), the ends included.
pub fn simplify_ink_indices(points: &[InkPoint], aspect: f64, tolerance: f64) -> Vec<usize> {
    let n = points.len();
    if n <= 2 {
        return (0..n).collect();
    }
    let h = INK_SIMPLIFY_HEIGHT;
    let w = h * if aspect > 0. { aspect } else { 1. };
    let pressure_axis = 6.;
    let xs: Vec<f64> = points.iter().map(|pt| pt.x * w).collect();
    let ys: Vec<f64> = points.iter().map(|pt| pt.y * h).collect();
    let ps: Vec<f64> = points.iter().map(|pt| pt.p * pressure_axis).collect();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0, n - 1)];
    while let Some((a, b)) = stack.pop() {
        let mut best = None;
        let mut best_dist = tolerance;
        for i in a + 1..b {
            let d = segment_distance3([xs[i], ys[i], ps[i]], [xs[a], ys[a], ps[a]], [xs[b], ys[b], ps[b]]);
            if d > best_dist {
                best_dist = d;
                best = Some(i);
            }
        }
        if let Some(best) = best {
            keep[best] = true;
            stack.push((a, best));
            stack.push((best, b));
        }
    }
    (0..n).filter(|&i| keep[i]).collect()
}

/// simplifyInk: the points simplification keeps (tolerance 0.08 px: only points on a straight run go).
pub fn simplify_ink(points: &[InkPoint], aspect: f64) -> Vec<InkPoint> {
    simplify_ink_indices(points, aspect, 0.08).into_iter().map(|i| points[i]).collect()
}

fn segment_distance3(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let (dx, dy, dz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
    let len = dx * dx + dy * dy + dz * dz;
    let t = if len > 0. { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy + (p[2] - a[2]) * dz) / len).clamp(0., 1.) } else { 0. };
    js_hypot(&[p[0] - (a[0] + t * dx), p[1] - (a[1] + t * dy), p[2] - (a[2] + t * dz)])
}

/// A finished stroke as stored items' geometry: simplified, split into pieces of at most MAX_INK_POINTS (each piece
/// starts where the previous one ended), each with its rect and encoded points.
pub fn ink_pieces(points: &[InkPoint], width: f64, aspect: f64) -> Vec<(RegionRect, String)> {
    let simple = simplify_ink(points, aspect);
    let mut pieces = Vec::new();
    let mut start = 0;
    while start < simple.len() {
        let part = &simple[start..(start + MAX_INK_POINTS).min(simple.len())];
        if part.is_empty() || (start > 0 && part.len() < 2) {
            break;
        }
        let rect = ink_rect(part, width, aspect);
        let pts = encode_ink_points(part, &rect);
        pieces.push((rect, pts));
        start += MAX_INK_POINTS - 1;
    }
    pieces
}

/// The centre line of a stroke in px, with the half width at each sample, and the widest the pen pressed.
struct Curve {
    xs: Vec<f64>,
    ys: Vec<f64>,
    rs: Vec<f64>,
    peak: f64,
}

fn ink_curve(points: &[InkPoint], width: f64, w: f64, h: f64) -> Curve {
    let base = (width * h) / 2.;
    let (mut px, mut py, mut pr): (Vec<f64>, Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new(), Vec::new());
    for pt in points {
        let (x, y) = (pt.x * w, pt.y * h);
        let r = (base * ink_pressure_scale(pt.p)).max(0.3);
        if let (Some(&lx), Some(&ly)) = (px.last(), py.last())
            && hypot2(x - lx, y - ly) < 0.25
        {
            let last = pr.len() - 1;
            pr[last] = pr[last].max(r);
            continue;
        }
        px.push(x);
        py.push(y);
        pr.push(r);
    }
    let n = px.len();
    let peak = pr.iter().fold(0f64, |max, &r| max.max(r));
    let mut c = Curve { xs: Vec::new(), ys: Vec::new(), rs: Vec::new(), peak };
    if n == 0 {
        return c;
    }
    c.xs.push(px[0]);
    c.ys.push(py[0]);
    c.rs.push(pr[0]);
    if n == 1 {
        return c;
    }
    let line = |c: &mut Curve, (x0, y0, r0): (f64, f64, f64), (x1, y1, r1): (f64, f64, f64)| {
        let steps = (hypot2(x1 - x0, y1 - y0) / CURVE_STEP_PX).ceil().clamp(1., 400.) as usize;
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            c.xs.push(x0 + (x1 - x0) * t);
            c.ys.push(y0 + (y1 - y0) * t);
            c.rs.push(r0 + (r1 - r0) * t);
        }
    };
    let mid = |i: usize| ((px[i] + px[i + 1]) / 2., (py[i] + py[i + 1]) / 2., (pr[i] + pr[i + 1]) / 2.);
    let mut m = mid(0);
    line(&mut c, (px[0], py[0], pr[0]), m);
    for i in 1..n - 1 {
        let next = mid(i);
        let (mx, my, mr) = m;
        let (nx, ny, nr) = next;
        let steps = ((hypot2(px[i] - mx, py[i] - my) + hypot2(nx - px[i], ny - py[i])) / CURVE_STEP_PX).ceil().clamp(1., 400.) as usize;
        for k in 1..=steps {
            let t = k as f64 / steps as f64;
            let (a, b, cc) = ((1. - t) * (1. - t), 2. * t * (1. - t), t * t);
            c.xs.push(a * mx + b * px[i] + cc * nx);
            c.ys.push(a * my + b * py[i] + cc * ny);
            c.rs.push(a * mr + b * pr[i] + cc * nr);
        }
        m = next;
    }
    line(&mut c, m, (px[n - 1], py[n - 1], pr[n - 1]));
    c
}

/// One command of a stroke's outline (SVG path semantics, absolute unless said otherwise).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    Move(f64, f64),
    Line(f64, f64),
    /// Quadratic Bézier: control, end.
    Quad(f64, f64, f64, f64),
    /// An arc to (x, y) of radius r: SVG `A r r 0 large sweep x y`.
    Arc { r: f64, large: bool, sweep: bool, x: f64, y: f64 },
    /// The same, relative to the current point (`a`).
    ArcRel { r: f64, large: bool, sweep: bool, dx: f64, dy: f64 },
    Close,
}

/// The filled outline of a stroke in a box of `w` × `h` px: a ribbon along the stroke's curve whose half width follows
/// the pressure (`width` = InkItem.width, a fraction of `h`), with round ends; a tap is a dot. Coordinates are rounded
/// to the tenth of a pixel, as the web client's SVG path has them. Filled nonzero.
pub fn ink_outline(points: &[InkPoint], width: f64, w: f64, h: f64) -> Vec<PathCmd> {
    let Curve { xs, ys, rs, peak } = ink_curve(points, width, w, h);
    let n = xs.len();
    if n == 0 {
        return Vec::new();
    }
    let (mut widest, mut spread) = (0, 0f64);
    for i in 0..n {
        if rs[i] > rs[widest] {
            widest = i;
        }
        spread = spread.max(hypot2(xs[i] - xs[0], ys[i] - ys[0]));
    }
    let mut out = Vec::new();
    if n == 1 || spread <= peak {
        circle(&mut out, xs[widest], ys[widest], peak, false);
        return out;
    }
    let (mut lx, mut ly, mut rx, mut ry) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
    let (mut tx, mut ty) = (1f64, 0f64);
    for i in 0..n {
        let (a, b) = (i.saturating_sub(1), (i + 1).min(n - 1));
        let (dx, dy) = (xs[b] - xs[a], ys[b] - ys[a]);
        let len = hypot2(dx, dy);
        if len > 1e-6 {
            tx = dx / len;
            ty = dy / len;
        }
        let (nx, ny) = (-ty, tx);
        lx.push(xs[i] + nx * rs[i]);
        ly.push(ys[i] + ny * rs[i]);
        rx.push(xs[i] - nx * rs[i]);
        ry.push(ys[i] - ny * rs[i]);
    }
    let side = |out: &mut Vec<PathCmd>, px: &[f64], py: &[f64], order: &[usize]| {
        for k in 1..order.len() - 1 {
            let (i, j) = (order[k], order[k + 1]);
            out.push(PathCmd::Quad(r1(px[i]), r1(py[i]), r1((px[i] + px[j]) / 2.), r1((py[i] + py[j]) / 2.)));
        }
        let last = order[order.len() - 1];
        out.push(PathCmd::Line(r1(px[last]), r1(py[last])));
    };
    let forward: Vec<usize> = (0..n).collect();
    let backward: Vec<usize> = (0..n).rev().collect();
    let end = n - 1;
    out.push(PathCmd::Move(r1(lx[0]), r1(ly[0])));
    side(&mut out, &lx, &ly, &forward);
    out.push(PathCmd::Arc { r: r1(rs[end]), large: false, sweep: false, x: r1(rx[end]), y: r1(ry[end]) });
    side(&mut out, &rx, &ry, &backward);
    out.push(PathCmd::Arc { r: r1(rs[0]), large: false, sweep: false, x: r1(lx[0]), y: r1(ly[0]) });
    out.push(PathCmd::Close);
    let turns = sharp_turns(&xs, &ys);
    if turns.is_empty() {
        return out;
    }
    let ring: Vec<(f64, f64)> = forward.iter().map(|&i| (lx[i], ly[i])).chain(backward.iter().map(|&i| (rx[i], ry[i]))).collect();
    let mut area = 0.;
    for k in 0..ring.len() {
        let (x0, y0) = ring[k];
        let (x1, y1) = ring[(k + 1) % ring.len()];
        area += x0 * y1 - x1 * y0;
    }
    for i in turns {
        circle(&mut out, xs[i], ys[i], rs[i], area > 0.);
    }
    out
}

/// The tenth of a pixel the path is written with (Math.round(v * 10) / 10).
fn r1(v: f64) -> f64 {
    js_round(v * 10.) / 10.
}

fn circle(out: &mut Vec<PathCmd>, x: f64, y: f64, r: f64, clockwise: bool) {
    out.push(PathCmd::Move(r1(x - r), r1(y)));
    out.push(PathCmd::ArcRel { r: r1(r), large: true, sweep: clockwise, dx: r1(2. * r), dy: 0. });
    out.push(PathCmd::ArcRel { r: r1(r), large: true, sweep: clockwise, dx: r1(-2. * r), dy: 0. });
    out.push(PathCmd::Close);
}

/// Points of a centre line where it turns by more than ~100° within ±3 points: the sharpest of each turn.
fn sharp_turns(xs: &[f64], ys: &[f64]) -> Vec<usize> {
    let k = 3;
    let n = xs.len();
    let mut cos = vec![1f64; n];
    for i in k..n.saturating_sub(k) {
        let (ax, ay) = (xs[i] - xs[i - k], ys[i] - ys[i - k]);
        let (bx, by) = (xs[i + k] - xs[i], ys[i + k] - ys[i]);
        let (la, lb) = (hypot2(ax, ay), hypot2(bx, by));
        if la > 1e-6 && lb > 1e-6 {
            cos[i] = (ax * bx + ay * by) / (la * lb);
        }
    }
    let mut out = Vec::new();
    for i in k..n.saturating_sub(k) {
        if cos[i] > -0.17 {
            continue;
        }
        let sharpest = (i.saturating_sub(k)..=(i + k).min(n - 1)).all(|j| !(cos[j] < cos[i] || (cos[j] == cos[i] && j < i)));
        if sharpest {
            out.push(i);
        }
    }
    out
}

/// The outline as the web client's SVG path string (for the golden comparison).
pub fn outline_svg(cmds: &[PathCmd]) -> String {
    let mut d = String::new();
    for cmd in cmds {
        match *cmd {
            PathCmd::Move(x, y) => d += &format!("M{} {}", js_num(x), js_num(y)),
            PathCmd::Line(x, y) => d += &format!("L{} {}", js_num(x), js_num(y)),
            PathCmd::Quad(cx, cy, x, y) => d += &format!("Q{} {} {} {}", js_num(cx), js_num(cy), js_num(x), js_num(y)),
            PathCmd::Arc { r, large, sweep, x, y } => {
                d += &format!("A{} {} 0 {} {} {} {}", js_num(r), js_num(r), large as u8, sweep as u8, js_num(x), js_num(y))
            }
            PathCmd::ArcRel { r, large, sweep, dx, dy } => {
                d += &format!("a{} {} 0 {} {} {} {}", js_num(r), js_num(r), large as u8, sweep as u8, js_num(dx), js_num(dy))
            }
            PathCmd::Close => d.push('Z'),
        }
    }
    d
}

/// A number as JavaScript's toString writes one rounded to a tenth (no "-0").
fn js_num(v: f64) -> String {
    if v == 0. { "0".into() } else { format!("{v}") }
}

/// The distance in px (box `w` × `h`) from a point (image coordinates) to a stroke's centre line.
pub fn ink_distance(points: &[InkPoint], x: f64, y: f64, w: f64, h: f64) -> f64 {
    let Some(first) = points.first() else { return f64::INFINITY };
    let (px, py) = (x * w, y * h);
    let mut best = hypot2(first.x * w - px, first.y * h - py);
    for s in points.windows(2) {
        best = best.min(point_segment(px, py, s[0].x * w, s[0].y * h, s[1].x * w, s[1].y * h));
    }
    best
}

/// Whether the segment a → b (image coordinates; an eraser's move) comes within `radius` px of a stroke's centre line,
/// or of its own width at that point.
pub fn ink_touches(points: &[InkPoint], width: f64, a: (f64, f64), b: (f64, f64), w: f64, h: f64, radius: f64) -> bool {
    let (ax, ay, bx, by) = (a.0 * w, a.1 * h, b.0 * w, b.1 * h);
    let reach = radius + (width * h * ink_pressure_scale(1.)) / 2.;
    if points.len() == 1 {
        return point_segment(points[0].x * w, points[0].y * h, ax, ay, bx, by) <= reach;
    }
    points.windows(2).any(|s| segment_segment(s[0].x * w, s[0].y * h, s[1].x * w, s[1].y * h, ax, ay, bx, by) <= reach)
}

fn point_segment(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let len = dx * dx + dy * dy;
    let t = if len > 0. { (((px - ax) * dx + (py - ay) * dy) / len).clamp(0., 1.) } else { 0. };
    hypot2(px - (ax + t * dx), py - (ay + t * dy))
}

#[allow(clippy::too_many_arguments)]
fn segment_segment(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64, dx: f64, dy: f64) -> f64 {
    let cross = |ux: f64, uy: f64, vx: f64, vy: f64| ux * vy - uy * vx;
    let d1 = cross(bx - ax, by - ay, cx - ax, cy - ay);
    let d2 = cross(bx - ax, by - ay, dx - ax, dy - ay);
    let d3 = cross(dx - cx, dy - cy, ax - cx, ay - cy);
    let d4 = cross(dx - cx, dy - cy, bx - cx, by - cy);
    if ((d1 > 0. && d2 < 0.) || (d1 < 0. && d2 > 0.)) && ((d3 > 0. && d4 < 0.) || (d3 < 0. && d4 > 0.)) {
        return 0.;
    }
    point_segment(ax, ay, cx, cy, dx, dy)
        .min(point_segment(bx, by, cx, cy, dx, dy))
        .min(point_segment(cx, cy, ax, ay, bx, by))
        .min(point_segment(dx, dy, ax, ay, bx, by))
}
