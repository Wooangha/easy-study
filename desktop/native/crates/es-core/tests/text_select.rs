//! 텍스트 형광 (es_core::text_select), the cases of web/tests/textSelect.test.ts: the nearest words in reading order
//! (along a line's direction, 'h' or 'v'), the char range and one rect per line; re-anchoring by text after an engine
//! change.

use es_core::text_select::{WordPos, nearest_line, reanchor_text_highlight, text_highlight_from_drag, word_at};
use es_core::types::{ImagePoint, LayoutLine, LayoutWord, LineDir, RegionRect, SlideTextLayout};

fn p(x: f64, y: f64) -> ImagePoint {
    ImagePoint { x, y }
}

fn r(x: f64, y: f64, w: f64, h: f64) -> RegionRect {
    RegionRect { x, y, w, h }
}

fn word(r: [f64; 4], t: &str, c: (u32, u32)) -> LayoutWord {
    LayoutWord { r, t: t.into(), c }
}

fn layout() -> SlideTextLayout {
    SlideTextLayout {
        version: 1,
        engine: "pdfium-3".into(),
        lines: vec![
            LayoutLine {
                r: [0.1, 0.2, 0.6, 0.04],
                dir: LineDir::H,
                words: vec![
                    word([0.1, 0.2, 0.15, 0.04], "Parsing", (0, 7)),
                    word([0.27, 0.2, 0.1, 0.04], "is", (8, 10)),
                    word([0.39, 0.2, 0.31, 0.04], "analysis", (11, 19)),
                ],
            },
            LayoutLine {
                r: [0.1, 0.26, 0.4, 0.04],
                dir: LineDir::H,
                words: vec![word([0.1, 0.26, 0.12, 0.04], "of", (21, 23)), word([0.24, 0.26, 0.26, 0.04], "tokens", (24, 30))],
            },
        ],
    }
}

fn vertical() -> SlideTextLayout {
    SlideTextLayout {
        version: 1,
        engine: "pdfium-3".into(),
        lines: vec![LayoutLine {
            r: [0.8, 0.1, 0.04, 0.6],
            dir: LineDir::V,
            words: vec![
                word([0.8, 0.1, 0.04, 0.2], "top", (0, 3)),
                word([0.8, 0.32, 0.04, 0.18], "middle", (4, 10)),
                word([0.8, 0.52, 0.04, 0.18], "bottom", (11, 17)),
            ],
        }],
    }
}

#[test]
fn words_between_the_nearest_word_to_each_end_one_rect_per_line_chars_min_max() {
    let fit = text_highlight_from_drag(p(0.3, 0.22), p(0.15, 0.27), &layout()).unwrap();
    assert_eq!(fit.chars, (8, 23));
    assert_eq!(fit.text, "is analysis\nof");
    assert_eq!(fit.rects, vec![r(0.27, 0.2, 0.43, 0.04), r(0.1, 0.26, 0.12, 0.04)]);
    assert_eq!(fit.engine, "pdfium-3");
}

#[test]
fn a_drag_within_one_word_gives_that_word_either_direction_is_the_same() {
    let a = text_highlight_from_drag(p(0.12, 0.21), p(0.2, 0.21), &layout()).unwrap();
    let b = text_highlight_from_drag(p(0.2, 0.21), p(0.12, 0.21), &layout()).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.text, "Parsing");
    assert_eq!(a.chars, (0, 7));
}

#[test]
fn past_the_last_line_or_beyond_a_lines_end_the_nearest_line_its_last_word() {
    let layout = layout();
    assert_eq!(nearest_line(&layout, p(0.3, 0.9)), Some(1));
    assert_eq!(word_at(&layout, p(0.95, 0.21)), Some(WordPos { line: 0, word: 2 }));
    assert_eq!(word_at(&layout, p(0.0, 0.5)), Some(WordPos { line: 1, word: 0 }));
    let fit = text_highlight_from_drag(p(0.28, 0.21), p(0.3, 0.95), &layout).unwrap();
    assert_eq!(fit.text, "is analysis\nof tokens");
}

#[test]
fn a_vertical_line_orders_its_words_along_y() {
    let fit = text_highlight_from_drag(p(0.82, 0.55), p(0.82, 0.35), &vertical()).unwrap();
    assert_eq!(fit.text, "middle bottom");
    assert_eq!(fit.chars, (4, 17));
    assert_eq!(fit.rects, vec![r(0.8, 0.32, 0.04, 0.38)]);
}

#[test]
fn a_layout_without_words_gives_nothing() {
    let empty = SlideTextLayout { version: 1, engine: "pdfium-3".into(), lines: vec![] };
    assert_eq!(text_highlight_from_drag(p(0.1, 0.1), p(0.2, 0.2), &empty), None);
    // A line without words is skipped too.
    let wordless = SlideTextLayout { lines: vec![LayoutLine { r: [0.1, 0.1, 0.5, 0.04], dir: LineDir::H, words: vec![] }], ..empty };
    assert_eq!(nearest_line(&wordless, p(0.2, 0.12)), None);
}

const ITEM_TEXT: &str = "is analysis\nof";

#[test]
fn reanchor_the_same_engine_trusted_as_is() {
    assert_eq!(reanchor_text_highlight("pdfium-3", ITEM_TEXT, &layout()), None);
}

#[test]
fn reanchor_another_engine_the_words_are_searched_and_the_fit_recomputed_there() {
    let fit = reanchor_text_highlight("pdfium-2", ITEM_TEXT, &layout()).unwrap();
    assert_eq!(fit.chars, (8, 23));
    assert_eq!(fit.engine, "pdfium-3");
    assert_eq!(fit.rects.len(), 2);
}

#[test]
fn reanchor_words_not_found_unchanged() {
    assert_eq!(reanchor_text_highlight("pdfium-2", "nowhere at all", &layout()), None);
    assert_eq!(reanchor_text_highlight("pdfium-2", "  ", &layout()), None);
}
