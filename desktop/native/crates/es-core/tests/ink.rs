//! 펜 strokes (es_core::ink) against shared/ink.ts's answers (tests/golden/ink.json, scripts/native-golden.ts): the
//! rect, the point encoding both ways, simplification, the pieces of a long stroke, the outline path to the character,
//! distances and the eraser's touch test.

use es_core::ink::{InkPoint, decode_ink_points, encode_ink_points, ink_distance, ink_outline, ink_pieces, ink_rect, ink_touches, outline_svg, simplify_ink_indices};
use es_core::types::RegionRect;
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    points: Vec<[f64; 3]>,
    width: f64,
    aspect: f64,
    w: f64,
    h: f64,
    rect: RegionRect,
    pts: String,
    decoded: Vec<[f64; 3]>,
    kept: Vec<usize>,
    pieces: Vec<Piece>,
    outline: Option<String>,
    distances: Vec<[f64; 3]>,
    touches: Vec<(f64, f64, f64, f64, f64, bool)>,
}

#[derive(Deserialize)]
struct Piece {
    rect: RegionRect,
    pts: String,
}

fn points(list: &[[f64; 3]]) -> Vec<InkPoint> {
    list.iter().map(|&[x, y, p]| InkPoint { x, y, p }).collect()
}

#[test]
fn strokes_as_the_web_client_draws_them() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("golden/ink.json")).unwrap();
    assert!(cases.len() > 30);
    for (i, c) in cases.iter().enumerate() {
        let input = points(&c.points);
        assert_eq!(ink_rect(&input, c.width, c.aspect), c.rect, "case {i}: rect");
        assert_eq!(encode_ink_points(&input, &c.rect), c.pts, "case {i}: encoded");
        let decoded = decode_ink_points(&c.pts, &c.rect);
        assert_eq!(decoded, points(&c.decoded), "case {i}: decoded");
        assert_eq!(simplify_ink_indices(&input, c.aspect, 0.08), c.kept, "case {i}: simplified");
        let pieces = ink_pieces(&input, c.width, c.aspect);
        assert_eq!(pieces.len(), c.pieces.len(), "case {i}: pieces");
        for (k, ((rect, pts), want)) in pieces.iter().zip(&c.pieces).enumerate() {
            assert_eq!((rect, pts), (&want.rect, &want.pts), "case {i} piece {k}");
        }
        if let Some(outline) = &c.outline {
            assert_eq!(&outline_svg(&ink_outline(&decoded, c.width, c.w, c.h)), outline, "case {i}: outline");
        }
        for &[x, y, d] in &c.distances {
            assert_eq!(ink_distance(&decoded, x, y, c.w, c.h), d, "case {i}: distance to {x},{y}");
        }
        for &(ax, ay, bx, by, r, touches) in &c.touches {
            assert_eq!(ink_touches(&decoded, c.width, (ax, ay), (bx, by), c.w, c.h, r), touches, "case {i}: touch {ax},{ay} → {bx},{by}");
        }
    }
    assert!(cases.iter().any(|c| c.pieces.len() > 1), "a stroke split in pieces");
    assert!(cases.iter().any(|c| c.outline.as_deref().is_some_and(|o| o.matches('M').count() > 1 && o.contains('A'))), "a sharp turn's disc");
}

#[test]
fn bad_encodings_decode_to_nothing() {
    let rect = RegionRect { x: 0., y: 0., w: 1., h: 1. };
    assert!(decode_ink_points("", &rect).is_empty());
    assert!(decode_ink_points("AAAA", &rect).is_empty());
    assert!(decode_ink_points("AAAA*", &rect).is_empty());
    assert_eq!(decode_ink_points("AAAAA", &rect).len(), 1);
}
