//! Slide annotations (DESIGN §25), the pure part — web/tests/annotations-geometry.test.ts and
//! annotation-history.test.ts: the ops reducer, rebasing, bounds, drag → item, 형광펜 snapping, resizing, tags, the
//! replay predicate, undo / redo.

use std::collections::HashMap;

use es_core::annotations::*;
use es_core::history::{History, MAX_HISTORY, TEXT_COALESCE_MS, entry_item_id};
use es_core::types::*;
use serde_json::json;

const NOW: &str = "2026-09-29T10:00:00.000Z";

fn r(x: f64, y: f64, w: f64, h: f64) -> RegionRect {
    RegionRect { x, y, w, h }
}

fn p(x: f64, y: f64) -> ImagePoint {
    ImagePoint { x, y }
}

fn seed(id: &str, color: AnnotationColor) -> ItemSeed {
    ItemSeed { id: id.into(), color, created_at: NOW.into(), recorded_at: None }
}

fn rect(id: &str, x: f64, y: f64, w: f64, h: f64) -> AnnotationItem {
    new_item(seed(id, AnnotationColor::Yellow), ItemKind::Rect { rect: r(x, y, w, h) })
}

fn memo(id: &str, at: ImagePoint, text: &str) -> AnnotationItem {
    let mut m = new_memo(seed(id, AnnotationColor::Pink), at);
    if let ItemKind::Memo { text: t, .. } = &mut m.kind {
        *t = text.into();
    }
    m
}

fn doc(items: Vec<AnnotationItem>) -> SlideAnnotations {
    SlideAnnotations { rev: 3, items, ..empty_slide_annotations(7) }
}

fn key(n: u32) -> MarkerKey {
    MarkerKey { session_id: "s1".into(), message_id: format!("m{n}"), attachment_id: format!("a{n}") }
}

fn update(id: &str, patch: serde_json::Value) -> AnnotationOp {
    let serde_json::Value::Object(patch) = patch else { panic!() };
    AnnotationOp::Update { id: id.into(), patch }
}

fn rect_of(item: &AnnotationItem) -> RegionRect {
    item_bounds(item)
}

#[test]
fn apply_ops_as_the_server_does() {
    let mut d = doc(vec![]);
    assert!(apply_ops(&mut d, &[AnnotationOp::Add { item: rect("an-000000000001", 0.1, 0.1, 0.2, 0.1) }]));
    assert_eq!((d.items.len(), d.rev), (1, 3));
    assert!(apply_ops(&mut d, &[update("an-000000000001", json!({ "color": "blue", "rect": { "x": 0.2, "y": 0.2, "w": 0.1, "h": 0.1 } }))]));
    assert_eq!(d.items[0].color, AnnotationColor::Blue);
    assert_eq!(rect_of(&d.items[0]), r(0.2, 0.2, 0.1, 0.1));
    // A memo field on a rect is not applied: nothing changes.
    assert!(!apply_ops(&mut d, &[update("an-000000000001", json!({ "tags": ["x"] }))]));
    assert!(apply_ops(&mut d, &[AnnotationOp::HideMarker { key: key(1) }, AnnotationOp::HideMarker { key: key(1) }, AnnotationOp::HideMarker { key: key(2) }]));
    assert_eq!(d.hidden_markers.len(), 2);
    apply_ops(&mut d, &[AnnotationOp::UnhideMarker { key: key(1) }, AnnotationOp::UnhideMarker { key: key(9) }]);
    assert_eq!(d.hidden_markers, vec![key(2)]);
    assert!(apply_ops(&mut d, &[AnnotationOp::Remove { id: "an-000000000001".into() }]));
    assert!(d.items.is_empty());
    assert!(!apply_ops(&mut d, &[AnnotationOp::Remove { id: "an-000000000001".into() }]), "remove is idempotent");

    let mut d = doc(vec![rect("an-000000000001", 0.1, 0.1, 0.2, 0.1)]);
    assert!(!apply_ops(&mut d, &[AnnotationOp::Add { item: rect("an-000000000001", 0.5, 0.1, 0.2, 0.1) }]));
    assert!(!apply_ops(&mut d, &[update("an-000000000009", json!({ "color": "blue" }))]));
    assert!(!apply_ops(&mut d, &[update("an-000000000001", json!({ "color": "yellow" }))]));
    assert!(!apply_ops(&mut d, &[update("an-000000000001", json!({ "rect": { "x": 0.1, "y": 0.1, "w": 0.2, "h": 0.1 } }))]), "the same rect");
    assert!(!apply_ops(&mut d, &[]));

    // id / type / createdAt / recordedAt are never patched.
    apply_ops(&mut d, &[update("an-000000000001", json!({ "id": "an-000000000002", "type": "memo", "createdAt": "x", "recordedAt": { "rid": "r", "t": 1 }, "color": "green" }))]);
    let it = &d.items[0];
    assert_eq!((it.id.as_str(), it.kind.name(), it.created_at.as_str(), &it.recorded_at, it.color), ("an-000000000001", "rect", NOW, &None, AnnotationColor::Green));
}

#[test]
fn the_item_cap_counts_the_ops() {
    let many: Vec<_> = (0..MAX_ANNOTATION_ITEMS).map(|i| rect(&format!("an-{i:012}"), 0.1, 0.1, 0.2, 0.1)).collect();
    let first = many[0].id.clone();
    let full = doc(many);
    let add = AnnotationOp::Add { item: rect("an-ffffffffffff", 0.1, 0.1, 0.2, 0.1) };
    assert!(!can_add_items(&full, std::slice::from_ref(&add)));
    assert!(can_add_items(&full, &[AnnotationOp::Remove { id: first }, add.clone()]));
    assert!(can_add_items(&doc(vec![]), &[add]));
}

#[test]
fn the_text_look_patches_and_null_removes() {
    let text = new_text_box(seed("an-000000000009", AnnotationColor::Yellow), r(0.1, 0.1, 0.2, 0.1), "가".into(), false);
    let shape = rect("an-000000000008", 0.1, 0.1, 0.2, 0.1);
    let mut d = doc(vec![text, shape]);
    assert!(apply_ops(&mut d, &[update("an-000000000009", json!({ "size": 0.05, "font": "serif", "bold": true }))]));
    let ItemKind::Text { size, font, bold, .. } = &d.items[0].kind else { panic!() };
    assert_eq!((*size, *font, *bold), (Some(0.05), Some(TextFont::Serif), Some(true)));
    assert!(!apply_ops(&mut d, &[update("an-000000000008", json!({ "size": 0.05 }))]), "a rect ignores the text fields");
    assert!(apply_ops(&mut d, &[update("an-000000000009", json!({ "size": null, "bold": null }))]));
    let ItemKind::Text { size, font, bold, .. } = &d.items[0].kind else { panic!() };
    assert_eq!((*size, *font, *bold), (None, Some(TextFont::Serif), None));
    assert!(!apply_ops(&mut d, &[update("an-000000000009", json!({ "size": null }))]), "removing an absent field changes nothing");
    // A required field patched away is refused (the server answers 400 for it).
    assert!(!apply_ops(&mut d, &[update("an-000000000009", json!({ "text": null }))]));
}

#[test]
fn rebase_drops_what_the_server_already_settled() {
    let current = doc(vec![rect("an-000000000001", 0.1, 0.1, 0.2, 0.1), rect("an-000000000003", 0.1, 0.1, 0.2, 0.1)]);
    let ops = vec![
        AnnotationOp::Add { item: rect("an-000000000001", 0.1, 0.1, 0.2, 0.1) },
        AnnotationOp::Add { item: rect("an-000000000002", 0.1, 0.1, 0.2, 0.1) },
        update("an-000000000002", json!({ "color": "blue" })),
        update("an-000000000004", json!({ "color": "blue" })),
        AnnotationOp::Remove { id: "an-000000000003".into() },
        AnnotationOp::Remove { id: "an-000000000003".into() },
        AnnotationOp::HideMarker { key: key(1) },
    ];
    let names: Vec<String> = rebase_ops(&current, &ops)
        .iter()
        .map(|op| match op {
            AnnotationOp::Add { item } => format!("add:{}", item.id),
            AnnotationOp::Update { id, .. } => format!("update:{id}"),
            AnnotationOp::Remove { id } => format!("remove:{id}"),
            _ => "hideMarker:key".into(),
        })
        .collect();
    assert_eq!(names, ["add:an-000000000002", "update:an-000000000002", "remove:an-000000000003", "hideMarker:key"]);
}

#[test]
fn bounds_and_drags() {
    assert_eq!(item_bounds(&rect("an-000000000001", 0.1, 0.2, 0.3, 0.4)), r(0.1, 0.2, 0.3, 0.4));
    assert_eq!(union_rects(&[r(0.1, 0.1, 0.5, 0.03), r(0.1, 0.14, 0.3, 0.03)]), r(0.1, 0.1, 0.5, 0.07));
    assert_eq!(item_bounds(&memo("an-000000000001", p(0.5, 0.5), "")), r(0.5, 0.5, 0.12, 0.08));
    let corner = item_bounds(&memo("an-000000000001", p(0.97, 0.98), ""));
    assert!(corner.x + corner.w <= 1. && corner.y + corner.h <= 1.);

    assert_eq!(rect_from_points(p(0.6, 0.7), p(0.2, 0.3), 0.01), r(0.2, 0.3, 0.4, 0.4));
    let tiny = rect_from_points(p(0.5, 0.5), p(0.501, 0.5), 0.01);
    assert!(tiny.w >= 0.01 && tiny.h >= 0.01);
    assert_eq!(text_box_from_drag(p(0.3, 0.3), p(0.305, 0.3)), r(0.3, 0.3, 0.18, 0.06));
    let edge = text_box_from_drag(p(0.95, 0.99), p(0.95, 0.99));
    assert!(edge.x + edge.w <= 1. && edge.y + edge.h <= 1.);
    assert_eq!(text_box_from_drag(p(0.1, 0.1), p(0.5, 0.4)), r(0.1, 0.1, 0.4, 0.3));
    assert!(text_box_is_click(p(0.3, 0.3), p(0.305, 0.31)));
    assert!(!text_box_is_click(p(0.3, 0.3), p(0.33, 0.3)));
    assert!(!text_box_is_click(p(0.3, 0.3), p(0.3, 0.25)));
    let auto = new_text_box(seed("an-000000000009", AnnotationColor::Yellow), r(0., 0., 0.18, 0.06), String::new(), true);
    assert!(matches!(auto.kind, ItemKind::Text { auto_width: Some(true), .. }));
    let plain = serde_json::to_value(new_text_box(seed("an-000000000009", AnnotationColor::Yellow), r(0., 0., 0.18, 0.06), String::new(), false)).unwrap();
    assert!(plain.get("autoWidth").is_none() && plain.get("size").is_none());
    assert_eq!(memo_at(p(0.99999, 0.3)), p(0.98, 0.3));

    assert_eq!(move_rect(r(0.8, 0.8, 0.3, 0.3), 0.5, -1.), r(0.7, 0., 0.3, 0.3));
    let box_ = r(0.2, 0.2, 0.2, 0.2);
    assert_eq!(resize_rect(box_, Handle::Se, 0.1, 0.1, 0.005), r(0.2, 0.2, 0.3, 0.3));
    assert_eq!(resize_rect(box_, Handle::Nw, 0.1, 0.1, 0.005), r(0.3, 0.3, 0.1, 0.1));
    let collapsed = resize_rect(box_, Handle::E, -0.5, 0., 0.005);
    assert!(collapsed.w >= 0.005 && collapsed.x == 0.2);
    assert_eq!(resize_rect(box_, Handle::N, 0., -1., 0.005), r(0.2, 0., 0.2, 0.4));
    assert_eq!(band_handles(&r(0., 0., 0.5, 0.03)), &[Handle::W, Handle::E]);
    assert_eq!(band_handles(&r(0., 0., 0.03, 0.5)), &[Handle::N, Handle::S]);
}

#[test]
fn a_group_moves_by_one_common_delta() {
    let right = rect("an-000000000001", 0.7, 0.2, 0.2, 0.1);
    let left = rect("an-000000000002", 0.2, 0.5, 0.2, 0.1);
    let m = new_memo(seed("an-000000000003", AnnotationColor::Yellow), p(0.5, 0.9));
    let words = new_item(
        seed("an-000000000004", AnnotationColor::Yellow),
        ItemKind::TextHighlight { rects: vec![r(0., 0., 0.01, 0.01)], chars: (0, 1), engine: "e".into(), text: "t".into() },
    );
    assert_eq!(group_delta([&right, &left, &m], 0.4, 0.), (0.1, 0.));
    let moved: HashMap<String, ItemMove> = move_items(&[&right, &left, &m], 0.4, 0.).into_iter().collect();
    assert_eq!(moved[&right.id], ItemMove::Rect(r(0.8, 0.2, 0.2, 0.1)));
    assert_eq!(moved[&left.id], ItemMove::Rect(r(0.3, 0.5, 0.2, 0.1)));
    assert_eq!(moved[&m.id], ItemMove::At(p(0.6, 0.9)));
    assert_eq!(group_delta([&right, &left, &m], 0., 0.5), (0., round4(MEMO_ANCHOR_MAX - 0.9)));
    assert_eq!(group_delta([&right, &left, &m], -1., -1.), (-0.2, -0.2));
    assert_eq!(move_items(&[&right], 0.5, -1.)[0].1, ItemMove::Rect(move_rect(item_bounds(&right), 0.5, -1.)));
    let ids: Vec<String> = move_items(&[&left, &words], 0.5, 0.).into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, std::slice::from_ref(&left.id));
    assert_eq!(group_delta([&left, &words], 0.9, 0.), (0.6, 0.));
    assert_eq!(group_delta([], 0.3, 0.3), (0.3, 0.3));
    assert_eq!(group_delta([&rect("an-000000000005", 0., 0.1, 1.2, 0.1)], 0.3, 0.3), (0., 0.3));
}

fn layout() -> SlideTextLayout {
    serde_json::from_value(json!({
        "version": 1,
        "engine": "pdfium-3",
        "lines": [
            { "r": [0.1, 0.2, 0.6, 0.04], "dir": "h", "words": [{ "r": [0.1, 0.2, 0.2, 0.04], "t": "Hello", "c": [0, 5] }, { "r": [0.32, 0.2, 0.38, 0.04], "t": "world", "c": [6, 11] }] },
            { "r": [0.1, 0.26, 0.3, 0.04], "dir": "h", "words": [{ "r": [0.1, 0.26, 0.3, 0.04], "t": "second", "c": [12, 18] }] },
            { "r": [0.8, 0.1, 0.03, 0.5], "dir": "v", "words": [{ "r": [0.8, 0.1, 0.03, 0.5], "t": "Rotated", "c": [19, 26] }] },
        ],
    }))
    .unwrap()
}

#[test]
fn highlighter_snaps_to_text_lines() {
    let layout = layout();
    let l = Some(&layout);
    let word = |at: ImagePoint| line_at(l, at).map(|line| line.words[0].t.clone());
    assert_eq!(word(p(0.3, 0.22)).as_deref(), Some("Hello"));
    assert_eq!(snap_band(p(0.3, 0.22), p(0.5, 0.5), l), r(0.3, 0.2, 0.2, 0.04));
    assert_eq!(snap_band(p(0.2, 0.21), p(0.95, 0.21), l), r(0.2, 0.2, 0.505, 0.04));
    assert_eq!(word(p(0.3, 0.245)).as_deref(), Some("Hello"));
    assert_eq!(word(p(0.2, 0.258)).as_deref(), Some("second"));
    assert_eq!(word(p(0.75, 0.22)), None);
    assert_eq!(snap_band(p(0.81, 0.2), p(0.5, 0.4), l), r(0.8, 0.2, 0.03, 0.2));
    assert_eq!(snap_band(p(0.3, 0.7), p(0.6, 0.75), l), r(0.3, 0.686, 0.3, HIGHLIGHT_BAND_H));
    assert!(snap_band(p(0.3, 0.7), p(0.3, 0.7), None).w >= 0.01);
    let bottom = snap_band(p(0.3, 0.999), p(0.6, 0.999), None);
    assert!(bottom.y + bottom.h <= 1.);
}

#[test]
fn items_tags_links() {
    assert_eq!(new_annotation_id([0xab; 6]), "an-abababababab");
    let stamped = ItemSeed { recorded_at: Some(RecordedAt { rid: "rec-1".into(), t: 754.25 }), ..seed("an-000000000001", AnnotationColor::Green) };
    let m = new_memo(stamped.clone(), p(0.3, 0.4));
    let ItemKind::Memo { links, tutor, .. } = &m.kind else { panic!() };
    assert_eq!(links, &vec![MemoLink::Recording { rid: "rec-1".into(), t: 754.25 }]);
    assert!(*tutor);
    let e = new_item(stamped.clone(), ItemKind::Ellipse { rect: r(0., 0., 0.1, 0.1) });
    assert_eq!(e.recorded_at, stamped.recorded_at);

    assert_eq!(normalize_tag("  #시험   범위 ").as_deref(), Some("시험 범위"));
    assert_eq!(normalize_tag("##"), None);
    assert_eq!(normalize_tag("#a\u{1}b\u{7f}\u{202e}c\u{200f}").as_deref(), Some("abc"));
    assert_eq!(normalize_tag(&"a".repeat(40)).map(|t| t.len()), Some(30));
    assert_eq!(normalize_tags(&["예제", "#예제", " 시험", ""]), ["예제", "시험"]);
    assert_eq!(normalize_tags(&(0..20).map(|i| format!("t{i}")).collect::<Vec<_>>()).len(), MAX_MEMO_TAGS);

    let links = with_link(&[], MemoLink::Slide { slide: 3 }).unwrap();
    assert_eq!(with_link(&links, MemoLink::Slide { slide: 3 }), Some(links.clone()));
    let full: Vec<_> = (1..=MAX_MEMO_LINKS as u32).map(|slide| MemoLink::Slide { slide }).collect();
    assert_eq!(with_link(&full, MemoLink::Recording { rid: "r".into(), t: 1. }), None);

    let candidates: Vec<TagCount> = [("시험", 5), ("시험범위", 2), ("중간시험", 9), ("예제", 4)].iter().map(|&(t, c)| TagCount { tag: t.into(), count: c }).collect();
    assert_eq!(suggest_tags("시", &candidates, &[], 8), ["시험", "시험범위", "중간시험"]);
    assert_eq!(suggest_tags("", &candidates, &["시험".into()], 8), ["중간시험", "예제", "시험범위"]);
    assert!(suggest_tags("zzz", &candidates, &[], 8).is_empty());
    // A tie in counts goes by localeCompare: case-insensitive, lower case first.
    let mixed: Vec<TagCount> = ["OS", "b", "os", "A"].iter().map(|&t| TagCount { tag: t.into(), count: 1 }).collect();
    assert_eq!(suggest_tags("", &mixed, &[], 8), ["A", "b", "os", "OS"]);

    assert_eq!(memo_preview("  첫 줄\n둘째 줄", 24), "첫 줄");
    assert_eq!(memo_preview(&"가".repeat(30), 24), format!("{}…", "가".repeat(23)));
    assert_eq!(memo_preview("  \n", 24), "");

    let with = new_item(ItemSeed { recorded_at: Some(RecordedAt { rid: "rec-1".into(), t: 100. }), ..seed("an-1", AnnotationColor::Yellow) }, ItemKind::Rect { rect: r(0., 0., 0.1, 0.1) });
    let without = rect("an-2", 0., 0., 0.1, 0.1);
    assert!(replay_visible(&with, None) && replay_visible(&without, None));
    assert!(replay_visible(&with, Some(("rec-1", 99.6))));
    assert!(!replay_visible(&with, Some(("rec-1", 99.4))));
    assert!(!replay_visible(&with, Some(("rec-2", 500.))));
    assert!(!replay_visible(&without, Some(("rec-1", 500.))));
}

#[test]
fn the_wire_format_round_trips() {
    let text = r#"{"version":1,"slide":4,"rev":2,"updatedAt":"x","items":[
        {"id":"an-000000000001","type":"text","color":"blue","createdAt":"a","updatedAt":"b","rect":{"x":0.1,"y":0.2,"w":0.3,"h":0.04},"text":"t","size":0.03,"autoWidth":true},
        {"id":"an-000000000002","type":"memo","color":"pink","createdAt":"a","updatedAt":"b","at":{"x":0.5,"y":0.5},"text":"m","tags":["x"],"collapsed":false,"tutor":true,"links":[{"kind":"doc","docId":"d","slide":2},{"kind":"recording","rid":"r","t":3.5}]},
        {"id":"an-000000000003","type":"hologram","color":"pink","createdAt":"a","updatedAt":"b"},
        {"id":"an-000000000004","type":"ink","color":"black","createdAt":"a","updatedAt":"b","recordedAt":{"rid":"r","t":1},"rect":{"x":0,"y":0,"w":0.1,"h":0.1},"width":0.0032,"pts":"AAAAA"}
    ],"hiddenMarkers":[{"sessionId":"s","messageId":"m","attachmentId":"a"}]}"#;
    let doc: SlideAnnotations = serde_json::from_str(text).unwrap();
    assert_eq!(doc.items.len(), 3, "an unknown item type is skipped");
    let back = serde_json::to_value(&doc).unwrap();
    assert_eq!(back["items"][0]["autoWidth"], json!(true));
    assert_eq!(back["items"][1]["links"][0], json!({ "kind": "doc", "docId": "d", "slide": 2 }));
    assert_eq!(back["items"][2]["recordedAt"], json!({ "rid": "r", "t": 1.0 }));
    let event: AnnotationEvent = serde_json::from_str(r#"{"type":"slide","slide":4,"rev":3,"updatedAt":"u","ops":[{"op":"remove","id":"an-000000000001"},{"op":"update","id":"an-000000000002","patch":{"text":"n","updatedAt":"u"}}]}"#).unwrap();
    assert!(matches!(event, AnnotationEvent::Slide { rev: 3, ref ops, .. } if ops.len() == 2));
    let deck: AnnotationEvent = serde_json::from_str(r#"{"type":"deck","rev":2,"kind":"apply","oldToNew":[1,null,2]}"#).unwrap();
    assert_eq!(deck, AnnotationEvent::Deck { rev: 2, kind: "apply".into(), old_to_new: vec![Some(1), None, Some(2)] });
    assert_eq!(serde_json::from_str::<AnnotationEvent>(r#"{"type":"slide-reset","annotations":{"version":1,"slide":1,"rev":1,"updatedAt":"u","items":[],"hiddenMarkers":[]}}"#).unwrap(), AnnotationEvent::SlideReset { annotations: SlideAnnotations { rev: 1, updated_at: "u".into(), ..empty_slide_annotations(1) } });
}

// --- Undo / redo (annotation-history.test.ts) ----------------------------------------------------------------------

fn hdoc(items: Vec<AnnotationItem>) -> SlideAnnotations {
    SlideAnnotations { rev: 1, items, ..empty_slide_annotations(2) }
}

#[test]
fn inverse_ops_undo_what_they_did() {
    let a = rect("an-000000000001", 0.1, 0.1, 0.2, 0.1);
    let start = hdoc(vec![a.clone(), memo("an-000000000002", p(0.5, 0.5), "x")]);
    let ops = vec![
        AnnotationOp::Add { item: rect("an-000000000003", 0.3, 0.1, 0.2, 0.1) },
        update("an-000000000002", json!({ "text": "y", "updatedAt": "later" })),
        AnnotationOp::Remove { id: a.id.clone() },
        AnnotationOp::HideMarker { key: key(1) },
    ];
    let undo = es_core::history::inverse_ops(&start, &ops);
    let mut d = applied(&start, &ops);
    apply_ops(&mut d, &undo);
    assert_eq!(d.items.iter().map(|it| it.id.as_str()).collect::<Vec<_>>(), ["an-000000000002", "an-000000000001"]);
    let ItemKind::Memo { text, .. } = &d.items[0].kind else { panic!() };
    assert_eq!(text, "x");
    assert!(d.hidden_markers.is_empty());
    assert!(es_core::history::inverse_ops(&start, &[AnnotationOp::Remove { id: "an-000000000009".into() }, update("an-000000000009", json!({ "color": "blue" }))]).is_empty());
}

#[test]
fn the_global_stack() {
    let mut h = History::default();
    h.record(1, &hdoc(vec![]), &[AnnotationOp::Remove { id: "an-000000000009".into() }], 0);
    assert!(!h.can_undo(), "nothing is recorded for ops that change nothing");

    // Text edits of one item within 2 s are one entry; a pause starts a new one; another field does not coalesce.
    let mut d = hdoc(vec![memo("an-000000000001", p(0.5, 0.5), "")]);
    let typed = |h: &mut History, d: &mut SlideAnnotations, text: &str, at: u64| {
        let ops = [update("an-000000000001", json!({ "text": text }))];
        h.record(2, d, &ops, at);
        apply_ops(d, &ops);
    };
    typed(&mut h, &mut d, "가", 1000);
    typed(&mut h, &mut d, "가나", 1600);
    typed(&mut h, &mut d, "가나다", 2500);
    assert_eq!(h.undo.len(), 1);
    assert_eq!(h.undo[0].undo, vec![update("an-000000000001", json!({ "text": "" }))]);
    assert_eq!(h.undo[0].redo, vec![update("an-000000000001", json!({ "text": "가나다" }))]);
    typed(&mut h, &mut d, "가나다라", 2500 + TEXT_COALESCE_MS + 1);
    assert_eq!(h.undo.len(), 2);
    h.record(2, &d, &[update("an-000000000001", json!({ "color": "blue" }))], 4600);
    assert_eq!(h.undo.len(), 3);

    // Undo moves to redo and back; a new edit clears the redo stack.
    let entry = h.pop_undo().unwrap();
    assert_eq!(entry_item_id(&entry), Some("an-000000000001"));
    assert!(h.can_redo());
    h.pop_redo().unwrap();
    assert!(!h.can_redo());
    h.pop_undo();
    h.record(2, &d, &[AnnotationOp::Add { item: rect("an-000000000002", 0.1, 0.1, 0.2, 0.1) }], 5000);
    assert!(!h.can_redo());
}

#[test]
fn a_group_action_is_one_entry_and_undoes_whole() {
    let a = rect("an-000000000001", 0.1, 0.1, 0.2, 0.1);
    let b = rect("an-000000000002", 0.3, 0.1, 0.2, 0.1);
    let m = memo("an-000000000003", p(0.5, 0.5), "메모");
    let mut h = History::default();
    let mut d = hdoc(vec![a.clone(), b.clone(), m.clone()]);
    let mv = vec![
        update(&a.id, json!({ "rect": { "x": 0.2, "y": 0.1, "w": 0.2, "h": 0.1 } })),
        update(&b.id, json!({ "rect": { "x": 0.4, "y": 0.1, "w": 0.2, "h": 0.1 } })),
        update(&m.id, json!({ "at": { "x": 0.6, "y": 0.5 } })),
    ];
    h.record(2, &d, &mv, 1000);
    apply_ops(&mut d, &mv);
    assert_eq!(h.undo[0].field_of, None);
    let color: Vec<_> = [&a, &b, &m].iter().map(|it| update(&it.id, json!({ "color": "blue" }))).collect();
    h.record(2, &d, &color, 2000);
    apply_ops(&mut d, &color);
    let remove: Vec<_> = [&a, &b, &m].iter().map(|it| AnnotationOp::Remove { id: it.id.clone() }).collect();
    h.record(2, &d, &remove, 3000);
    apply_ops(&mut d, &remove);
    assert_eq!(h.undo.len(), 3);
    assert!(d.items.is_empty());
    apply_ops(&mut d, &h.pop_undo().unwrap().undo);
    assert_eq!(d.items.iter().map(|it| it.id.clone()).collect::<Vec<_>>(), [a.id.clone(), b.id.clone(), m.id.clone()]);
    assert!(d.items.iter().all(|it| it.color == AnnotationColor::Blue));
    apply_ops(&mut d, &h.pop_undo().unwrap().undo);
    assert_eq!(d.items.iter().map(|it| it.color).collect::<Vec<_>>(), [AnnotationColor::Yellow, AnnotationColor::Yellow, AnnotationColor::Pink]);
    apply_ops(&mut d, &h.pop_undo().unwrap().undo);
    assert_eq!(d.items, vec![a, b, m]);
    assert!(h.pop_undo().is_none());
    apply_ops(&mut d, &h.pop_redo().unwrap().redo);
    let xs: Vec<f64> = d.items.iter().map(|it| if let ItemKind::Memo { at, .. } = &it.kind { at.x } else { item_bounds(it).x }).collect();
    assert_eq!(xs, [0.2, 0.4, 0.6]);
}

#[test]
fn size_edits_coalesce_and_the_first_size_undoes_to_none() {
    let mut h = History::default();
    let mut d = hdoc(vec![new_text_box(seed("an-000000000001", AnnotationColor::Yellow), r(0.1, 0.1, 0.2, 0.1), "가".into(), false)]);
    let set = |h: &mut History, d: &mut SlideAnnotations, patch: serde_json::Value, at: u64| {
        let ops = [update("an-000000000001", patch)];
        h.record(2, d, &ops, at);
        apply_ops(d, &ops);
    };
    set(&mut h, &mut d, json!({ "size": 0.03 }), 1000);
    set(&mut h, &mut d, json!({ "size": 0.04 }), 1300);
    set(&mut h, &mut d, json!({ "size": 0.05 }), 1900);
    assert_eq!(h.undo.len(), 1);
    assert_eq!(h.undo[0].field_of.as_deref(), Some("an-000000000001/size"));
    assert_eq!(h.undo[0].undo, vec![update("an-000000000001", json!({ "size": null }))]);
    let back = applied(&d, &h.undo[0].undo);
    assert!(matches!(back.items[0].kind, ItemKind::Text { size: None, .. }), "undone: no size again");
    set(&mut h, &mut d, json!({ "text": "가나" }), 2000);
    assert_eq!(h.undo.len(), 2);
    set(&mut h, &mut d, json!({ "bold": true }), 2100);
    set(&mut h, &mut d, json!({ "bold": false }), 2200);
    assert_eq!(h.undo.len(), 4);
}

#[test]
fn the_cap_and_pruning() {
    let mut h = History::default();
    for i in 0..MAX_HISTORY as u64 + 5 {
        h.record(1, &hdoc(vec![]), &[AnnotationOp::Add { item: rect(&format!("an-{i:012}"), 0.1, 0.1, 0.2, 0.1) }], i);
    }
    assert_eq!(h.undo.len(), MAX_HISTORY);
    assert_eq!(h.undo[0].at, 5);

    let mut h = History::default();
    h.record(1, &hdoc(vec![]), &[AnnotationOp::Add { item: rect("an-000000000001", 0.1, 0.1, 0.2, 0.1) }], 1);
    h.record(2, &hdoc(vec![]), &[AnnotationOp::Add { item: rect("an-000000000002", 0.1, 0.1, 0.2, 0.1) }], 2);
    h.record(1, &hdoc(vec![]), &[AnnotationOp::Add { item: rect("an-000000000003", 0.1, 0.1, 0.2, 0.1) }], 3);
    h.pop_undo();
    h.prune_slide(1);
    assert_eq!(h.undo.iter().map(|e| e.slide).collect::<Vec<_>>(), [2]);
    assert!(h.redo.is_empty());
    let ids = ["an-000000000002".to_string()].into_iter().collect();
    h.drop_adds(2, &ids);
    assert!(h.undo.is_empty());
}
