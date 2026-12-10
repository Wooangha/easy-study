//! The look of typed text on a slide (DESIGN §25, 0.6.2; web/src/lib/annotations/text.ts): the "pt on the slide"
//! units of a text box's / memo's size (stored as a fraction of the slide image's height so the zoom scales it, shown
//! in points of a SLIDE_PT_HEIGHT-pt-tall slide), the clamps, the defaults of items written before the fields existed,
//! the font per choice, and the px sizes the web client's CSS computed from them.

use crate::annotations::round4;
use crate::ink::js_round;
use crate::types::{DEFAULT_MEMO_TEXT_SIZE_PT, MAX_TEXT_SIZE_PT, MIN_TEXT_SIZE_PT, SLIDE_PT_HEIGHT, TextFont};

/// The fonts a text box offers, in the menu's order (shared/types.ts TEXT_FONTS).
pub const TEXT_FONTS: [TextFont; 3] = [TextFont::Sans, TextFont::Serif, TextFont::Mono];

/// pt_to_size(DEFAULT_TEXT_SIZE_PT): a text box without a size (checked by the tests).
pub const DEFAULT_TEXT_SIZE: f64 = 0.0296;
/// pt_to_size(DEFAULT_MEMO_TEXT_SIZE_PT) (checked by the tests).
pub const DEFAULT_MEMO_TEXT_SIZE: f64 = 0.0222;

/// The UI font size (px) of a memo's text without a size (styles.css `.memo-text`, 0.6.1).
pub const MEMO_UI_FONT_PX: f64 = 13.;
/// Line height of a text box's text, × its font size (styles.css `.annot-text`).
pub const TEXT_LINE_HEIGHT: f64 = 1.25;
/// Line height of a memo's text, × its font size (styles.css `.memo-text`).
pub const MEMO_LINE_HEIGHT: f64 = 1.4;

/// CSS points per px: where a memo is shown outside the slide its size is in points of the screen.
const PT_PER_PX: f64 = 0.75;

/// Points, clamped to the allowed range and rounded to whole points.
pub fn clamp_pt(pt: f64) -> f64 {
    js_round(pt).clamp(MIN_TEXT_SIZE_PT, MAX_TEXT_SIZE_PT)
}

/// The stored size (a fraction of the slide height, 4 decimals) of a size in points.
pub fn pt_to_size(pt: f64) -> f64 {
    round4(clamp_pt(pt) / SLIDE_PT_HEIGHT)
}

/// A stored size back in whole points (the number field), clamped.
pub fn size_to_pt(size: f64) -> f64 {
    clamp_pt(size * SLIDE_PT_HEIGHT)
}

/// A stored size kept inside the allowed range (the server caps the same way).
pub fn clamp_size(size: f64) -> f64 {
    round4(size.clamp(MIN_TEXT_SIZE_PT / SLIDE_PT_HEIGHT, MAX_TEXT_SIZE_PT / SLIDE_PT_HEIGHT))
}

/// The size a text box renders with: its own (clamped, not replaced), or the default of an item without one.
pub fn text_size_of(size: Option<f64>) -> f64 {
    size.filter(|s| s.is_finite()).map_or(DEFAULT_TEXT_SIZE, clamp_size)
}

/// The font size (px) of a text box's text on a slide `slide_h` px tall: its size scales with the zoom.
pub fn text_font_px(size: Option<f64>, slide_h: f64) -> f64 {
    text_size_of(size) * slide_h
}

/// Where a memo's text is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MemoShown {
    /// On a slide rendered `slide_h` px tall.
    Inline { slide_h: f64 },
    /// In the bottom sheet: no slide height to scale with, sizes are screen points.
    Sheet,
}

/// The points shown in a memo's size field: its own size — or, for a memo without one (its text renders UI-sized,
/// MEMO_UI_FONT_PX), the points that 13 px amount to where it is shown right now: against the slide's rendered height
/// inline (13 px of a 400-px slide = 18 pt of a 540-pt one), or screen points in the bottom sheet (10 pt), so the field
/// starts at "today's size" and its first ▲ step grows the text a little instead of shrinking it (the field's value
/// then follows the zoom until a size is set). DEFAULT_MEMO_TEXT_SIZE_PT when nothing is known.
pub fn memo_size_pt(size: Option<f64>, shown: Option<MemoShown>) -> f64 {
    if let Some(size) = size.filter(|s| s.is_finite()) {
        return size_to_pt(size);
    }
    match shown {
        Some(MemoShown::Sheet) => clamp_pt(MEMO_UI_FONT_PX * PT_PER_PX),
        Some(MemoShown::Inline { slide_h }) if slide_h > 0. => clamp_pt(MEMO_UI_FONT_PX / slide_h * SLIDE_PT_HEIGHT),
        _ => DEFAULT_MEMO_TEXT_SIZE_PT,
    }
}

/// The font size (px) of a memo's text where it is shown: its stored size against the slide's height inline, its
/// points in the bottom sheet. None for a memo without a size: UI-sized (MEMO_UI_FONT_PX).
pub fn memo_font_px(size: Option<f64>, shown: MemoShown) -> Option<f64> {
    let size = size.filter(|s| s.is_finite())?;
    Some(match shown {
        MemoShown::Inline { slide_h } => clamp_size(size) * slide_h,
        MemoShown::Sheet => size_to_pt(size) / PT_PER_PX,
    })
}

/// What a font choice renders with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontFamily {
    /// The app's own UI font ('sans', and items without a font).
    App,
    /// The app's monospace font.
    AppMono,
    /// The first installed of these, else the platform's serif.
    Stack(&'static [&'static str]),
}

/// The 'serif' choice: families with Hangul first, so Korean text is serif too.
pub const SERIF_FAMILIES: &[&str] = &["Noto Serif KR", "Noto Serif CJK KR", "Apple Myungjo", "Nanum Myeongjo", "Batang", "Songti SC", "Georgia"];

pub fn font_family_of(font: Option<TextFont>) -> FontFamily {
    match font {
        Some(TextFont::Serif) => FontFamily::Stack(SERIF_FAMILIES),
        Some(TextFont::Mono) => FontFamily::AppMono,
        Some(TextFont::Sans) | None => FontFamily::App,
    }
}

/// The weight of a text box's text: 700 when bold.
pub fn font_weight_of(bold: Option<bool>) -> u16 {
    if bold == Some(true) { 700 } else { 400 }
}
