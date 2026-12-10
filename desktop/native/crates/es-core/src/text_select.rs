//! 텍스트 형광 (DESIGN §25; web/src/lib/annotations/textSelect.ts): a drag over the slide's text layer becomes a
//! highlight fitted to the words — the nearest word to the drag's start and end in reading order (the layout's line
//! order, then the coordinate along the line's direction), the PDFium char range between them, one rect per line.
//! Also the re-anchoring of a stored item after the text engine changed (its `chars` may not mean the same glyphs any
//! more: its words are searched).

use crate::annotations::union_rects;
use crate::types::{ImagePoint, LayoutBox, LayoutLine, LayoutWord, LineDir, RegionRect, SlideTextLayout};

/// A text highlight fitted to a layout: the fields of ItemKind::TextHighlight.
#[derive(Clone, Debug, PartialEq)]
pub struct TextFit {
    /// One per line: the union of its words in the range.
    pub rects: Vec<RegionRect>,
    /// PDFium char indices [start, end).
    pub chars: (u32, u32),
    /// The words: a space between them within a line, a newline between lines.
    pub text: String,
    /// The layout's engine, what `chars` count in.
    pub engine: String,
}

/// Where a word is in reading order: its line in the layout, its index in the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WordPos {
    pub line: usize,
    pub word: usize,
}

/// JavaScript's `\s` (as markdown.rs): the words of a stored text split as the web client split them.
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

fn box_rect(r: &LayoutBox) -> RegionRect {
    RegionRect { x: r[0], y: r[1], w: r[2], h: r[3] }
}

/// Distance of `v` outside [lo, hi] (0 inside).
fn outside(v: f64, (lo, hi): (f64, f64)) -> f64 {
    if v < lo {
        lo - v
    } else if v > hi {
        v - hi
    } else {
        0.
    }
}

/// How far `p` is outside a box across a line's direction and along it (0 inside).
fn distances(r: &LayoutBox, dir: LineDir, p: ImagePoint) -> (f64, f64) {
    let [x, y, w, h] = *r;
    let (across, along, minor, major) = match dir {
        LineDir::H => (p.y, p.x, (y, y + h), (x, x + w)),
        LineDir::V => (p.x, p.y, (x, x + w), (y, y + h)),
    };
    (outside(across, minor), outside(along, major))
}

/// The line nearest to `p`: the one containing it across its direction, else the smallest distance across (ties: the
/// one nearer along). None for a layout without words.
pub fn nearest_line(layout: &SlideTextLayout, p: ImagePoint) -> Option<usize> {
    let mut best = None;
    let (mut best_across, mut best_along) = (f64::INFINITY, f64::INFINITY);
    for (i, line) in layout.lines.iter().enumerate() {
        if line.words.is_empty() {
            continue;
        }
        let (across, along) = distances(&line.r, line.dir, p);
        if across < best_across || (across == best_across && along < best_along) {
            best = Some(i);
            best_across = across;
            best_along = along;
        }
    }
    best
}

/// The word of `line` nearest to `p` along the line's direction (before the first → the first, past the last → the
/// last).
pub fn nearest_word_index(line: &LayoutLine, p: ImagePoint) -> usize {
    let mut best = 0;
    let mut best_distance = f64::INFINITY;
    for (i, word) in line.words.iter().enumerate() {
        let d = distances(&word.r, line.dir, p).1;
        if d < best_distance {
            best = i;
            best_distance = d;
        }
    }
    best
}

/// Reading-order position of a point: its line and word. None when the layout has no words.
pub fn word_at(layout: &SlideTextLayout, p: ImagePoint) -> Option<WordPos> {
    let line = nearest_line(layout, p)?;
    Some(WordPos { line, word: nearest_word_index(&layout.lines[line], p) })
}

/// The fit of the char range [start, end): per line, the union of the words in it and their text.
fn fit_range(layout: &SlideTextLayout, start: u32, end: u32) -> Option<TextFit> {
    let mut rects = Vec::new();
    let mut lines = Vec::new();
    for line in &layout.lines {
        let words: Vec<&LayoutWord> = line.words.iter().filter(|w| w.c.0 < end && w.c.1 > start).collect();
        if words.is_empty() {
            continue;
        }
        rects.push(union_rects(&words.iter().map(|w| box_rect(&w.r)).collect::<Vec<_>>()));
        lines.push(words.iter().map(|w| w.t.as_str()).collect::<Vec<_>>().join(" "));
    }
    if rects.is_empty() {
        return None;
    }
    Some(TextFit { rects, chars: (start, end), text: lines.join("\n"), engine: layout.engine.clone() })
}

/// The text highlight of a drag from `from` to `to`: the words between the nearest word to each end, as `chars` =
/// [min start, max end) (so either direction is the same), one rect per line and the words' text. None when the
/// layout has no words (the caller falls back to a plain band).
pub fn text_highlight_from_drag(from: ImagePoint, to: ImagePoint, layout: &SlideTextLayout) -> Option<TextFit> {
    let a = word_at(layout, from)?;
    let b = word_at(layout, to)?;
    let wa = &layout.lines[a.line].words[a.word];
    let wb = &layout.lines[b.line].words[b.word];
    fit_range(layout, wa.c.0.min(wb.c.0), wa.c.1.max(wb.c.1))
}

/// A stored text highlight (its `engine` and `text`) against a layout: when the layout's engine is the one the item's
/// `chars` came from, the item is trusted (None = no change). Otherwise its words are searched in the layout (the
/// first run of words equal to the item's text) and the fit is recomputed there; None too when they are not found
/// (the item keeps its rects).
pub fn reanchor_text_highlight(engine: &str, text: &str, layout: &SlideTextLayout) -> Option<TextFit> {
    if engine == layout.engine {
        return None;
    }
    let wanted: Vec<&str> = text.split(js_space).filter(|w| !w.is_empty()).collect();
    if wanted.is_empty() {
        return None;
    }
    let all: Vec<&LayoutWord> = layout.lines.iter().flat_map(|l| &l.words).collect();
    let i = all.windows(wanted.len()).position(|run| run.iter().zip(&wanted).all(|(w, t)| w.t == *t))?;
    let (start, end) = (all[i].c.0, all[i + wanted.len() - 1].c.1);
    fit_range(layout, start.min(end), start.max(end))
}
