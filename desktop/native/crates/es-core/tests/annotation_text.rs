//! The units of typed text on a slide (es_core::annotation_text), the cases of web/tests/annotation-text.test.ts: "pt
//! on the slide" ↔ the stored fraction of the slide height, the 4–72 pt clamp, the defaults of items without the
//! fields, the font per choice and the px sizes a text box / memo renders with.

use es_core::annotation_text::*;
use es_core::annotations::round4;
use es_core::types::{DEFAULT_MEMO_TEXT_SIZE_PT, DEFAULT_TEXT_SIZE_PT, MAX_TEXT_SIZE_PT, MIN_TEXT_SIZE_PT, SLIDE_PT_HEIGHT, TextFont};

#[test]
fn a_size_is_pt_over_540_4_decimals_back_to_whole_points() {
    assert_eq!(pt_to_size(16.), round4(16. / SLIDE_PT_HEIGHT));
    assert_eq!(pt_to_size(16.), 0.0296);
    assert_eq!(size_to_pt(0.0296), 16.);
    assert_eq!(size_to_pt(pt_to_size(24.)), 24.);
    assert_eq!(size_to_pt(pt_to_size(72.)), 72.);
    assert_eq!(size_to_pt(pt_to_size(8.)), 8.);
    let mut pt = MIN_TEXT_SIZE_PT;
    while pt <= MAX_TEXT_SIZE_PT {
        assert_eq!(size_to_pt(pt_to_size(pt)), pt, "{pt} pt survives the round trip");
        pt += 1.;
    }
}

#[test]
fn clamping_points_out_of_range_and_fractions_are_pulled_in_sizes_the_same_way() {
    assert_eq!(clamp_pt(2.), MIN_TEXT_SIZE_PT);
    assert_eq!(clamp_pt(500.), MAX_TEXT_SIZE_PT);
    assert_eq!(clamp_pt(23.6), 24.);
    assert_eq!(pt_to_size(1000.), round4(MAX_TEXT_SIZE_PT / SLIDE_PT_HEIGHT));
    assert_eq!(size_to_pt(0.5), MAX_TEXT_SIZE_PT);
    assert_eq!(size_to_pt(0.), MIN_TEXT_SIZE_PT);
    assert_eq!(clamp_size(0.001), round4(MIN_TEXT_SIZE_PT / SLIDE_PT_HEIGHT));
    assert_eq!(clamp_size(1.), round4(MAX_TEXT_SIZE_PT / SLIDE_PT_HEIGHT));
    assert_eq!(clamp_size(0.05), 0.05);
}

#[test]
fn defaults_a_text_box_without_a_size_is_16_pt_a_memos_field_starts_at_12_pt() {
    assert_eq!(DEFAULT_TEXT_SIZE, pt_to_size(DEFAULT_TEXT_SIZE_PT));
    assert_eq!(DEFAULT_MEMO_TEXT_SIZE, pt_to_size(DEFAULT_MEMO_TEXT_SIZE_PT));
    assert_eq!(text_size_of(None), DEFAULT_TEXT_SIZE);
    assert_eq!(text_size_of(Some(f64::NAN)), DEFAULT_TEXT_SIZE);
    assert_eq!(text_size_of(Some(pt_to_size(30.))), pt_to_size(30.));
    assert_eq!(text_size_of(Some(9.)), clamp_size(9.), "an out-of-range stored size is clamped, not replaced");
    assert_eq!(memo_size_pt(None, None), DEFAULT_MEMO_TEXT_SIZE_PT);
    assert_eq!(memo_size_pt(Some(pt_to_size(20.)), None), 20.);
    assert_eq!(memo_size_pt(Some(pt_to_size(20.)), Some(MemoShown::Inline { slide_h: 400. })), 20., "a memo with a size shows it wherever it is");
    assert_eq!(memo_size_pt(Some(pt_to_size(20.)), Some(MemoShown::Sheet)), 20.);
    // The memo's text px (the web client's memoFontSize / memoSheetFontSize): none without a size (UI-sized).
    assert_eq!(memo_font_px(None, MemoShown::Inline { slide_h: 600. }), None);
    assert_eq!(memo_font_px(Some(pt_to_size(20.)), MemoShown::Inline { slide_h: 600. }), Some(pt_to_size(20.) * 600.));
    assert_eq!(memo_font_px(None, MemoShown::Sheet), None);
    assert_eq!(memo_font_px(Some(pt_to_size(20.)), MemoShown::Sheet), Some(20. / 0.75), "20 pt of the screen");
}

#[test]
fn a_memo_without_a_size_the_field_starts_at_the_points_its_13_px_text_amounts_to_where_it_is_shown() {
    assert_eq!(MEMO_UI_FONT_PX, 13.);
    let inline = |slide_h: f64| Some(MemoShown::Inline { slide_h });
    // Inline: 13 px of a 400-px slide = 17.55 → 18 pt of a 540-pt slide; the next step, 19 pt, renders 14.1 px there (no shrink).
    assert_eq!(memo_size_pt(None, inline(400.)), 18.);
    const { assert!(19. / SLIDE_PT_HEIGHT * 400. > MEMO_UI_FONT_PX) };
    assert_eq!(memo_size_pt(None, inline(540.)), 13.);
    assert_eq!(memo_size_pt(None, inline(1080.)), 7., "a big zoom: 13 px = 6.5 pt, rounded");
    assert_eq!(memo_size_pt(None, inline(2160.)), MIN_TEXT_SIZE_PT, "clamped to the range on a bigger zoom (13 px would be 3.25 pt)");
    assert_eq!(memo_size_pt(None, inline(90.)), 72.);
    assert_eq!(memo_size_pt(None, inline(0.)), DEFAULT_MEMO_TEXT_SIZE_PT, "nothing measured yet");
    // The bottom sheet renders screen points: 13 px = 9.75 → 10 pt.
    assert_eq!(memo_size_pt(None, Some(MemoShown::Sheet)), 10.);
    assert_eq!(memo_size_pt(None, None), DEFAULT_MEMO_TEXT_SIZE_PT);
}

#[test]
fn the_three_fonts_sans_is_the_app_font_mono_the_apps_mono_serif_a_korean_capable_stack() {
    assert_eq!(TEXT_FONTS, [TextFont::Sans, TextFont::Serif, TextFont::Mono]);
    // isTextFont: what the wire accepts.
    assert_eq!(serde_json::from_str::<TextFont>("\"serif\"").ok(), Some(TextFont::Serif));
    assert!(serde_json::from_str::<TextFont>("\"comic\"").is_err());
    assert_eq!(font_family_of(None), FontFamily::App);
    assert_eq!(font_family_of(Some(TextFont::Sans)), FontFamily::App);
    assert_eq!(font_family_of(Some(TextFont::Mono)), FontFamily::AppMono);
    let FontFamily::Stack(serif) = font_family_of(Some(TextFont::Serif)) else { panic!("serif is a stack") };
    assert_eq!(serif.first(), Some(&"Noto Serif KR"));
    assert_eq!(serif.last(), Some(&"Georgia"));
}

#[test]
fn text_box_size_font_and_weight_bold_is_700() {
    // The web client's textBoxVars, as numbers.
    assert_eq!((text_size_of(None), font_family_of(None), font_weight_of(None)), (DEFAULT_TEXT_SIZE, FontFamily::App, 400));
    assert_eq!(
        (text_size_of(Some(pt_to_size(24.))), font_family_of(Some(TextFont::Mono)), font_weight_of(Some(true))),
        (pt_to_size(24.), FontFamily::AppMono, 700)
    );
    assert_eq!(font_weight_of(Some(false)), 400);
    assert_eq!(text_font_px(None, 540.), DEFAULT_TEXT_SIZE * 540.);
    assert_eq!(text_font_px(Some(pt_to_size(24.)), 1080.), pt_to_size(24.) * 1080.);
}
