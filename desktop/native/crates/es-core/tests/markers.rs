//! 질문 표시 (es_core::annotations::markers): the cases of web/tests/annotation-markers.test.ts — a plain region, an
//! item-linked attachment that follows its item, the fallback to the attachment's rect, hidden keys, stacking, an
//! attachment on another slide than the question's, the setting off; where a region's "Q" label goes.

use std::collections::HashMap;

use es_core::annotations::markers::{RegionLabelPlace, derive_markers, questions_on_item, region_label_place, region_label_width};
use es_core::types::{MarkerKey, NotesResponse, RegionRect, SlideAnnotations};
use serde_json::{Value, json};

const R: RegionRect = RegionRect { x: 0.1, y: 0.2, w: 0.3, h: 0.1 };

fn region(id: &str, slide: u32, rect: RegionRect, annotation: Option<Value>) -> Value {
    let mut a = json!({ "id": id, "kind": "region", "slide": slide, "rect": rect, "width": 100, "height": 60, "text": "", "createdAt": "2026-09-29T09:00:00.000Z" });
    if let Some(x) = annotation {
        a["annotation"] = x;
    }
    a
}

fn question(id: &str, slide: u32, text: &str, created_at: &str, attachments: Vec<Value>) -> Value {
    json!({ "id": id, "role": "user", "text": text, "slide": slide, "kind": "question", "createdAt": created_at, "status": "complete", "attachments": attachments })
}

/// Notes of (session, question), grouped by the question's slide.
fn notes(entries: Vec<(&str, Value)>) -> NotesResponse {
    let mut slides: Vec<(u64, Vec<Value>)> = Vec::new();
    for (session, q) in entries {
        let slide = q["slide"].as_u64().unwrap();
        let entry = json!({ "sessionId": session, "sessionTitle": "S", "provider": "claude-code", "question": q, "answer": null });
        match slides.iter_mut().find(|(s, _)| *s == slide) {
            Some((_, list)) => list.push(entry),
            None => slides.push((slide, vec![entry])),
        }
    }
    slides.sort_by_key(|(s, _)| *s);
    let slides: Vec<Value> = slides.into_iter().map(|(slide, entries)| json!({ "slide": slide, "entries": entries })).collect();
    serde_json::from_value(json!({ "docId": "doc-1", "markdownPath": "/x/STUDY_NOTES.md", "slides": slides })).unwrap()
}

fn memo(id: &str, x: f64, y: f64) -> Value {
    json!({ "id": id, "type": "memo", "color": "pink", "createdAt": "2026-09-29T08:00:00.000Z", "updatedAt": "2026-09-29T08:00:00.000Z",
            "at": { "x": x, "y": y }, "text": "메모", "tags": [], "collapsed": false, "tutor": true, "links": [] })
}

/// The slide documents (items, hidden markers) of the loaded slides.
fn docs(map: Vec<(u32, Value, Value)>) -> HashMap<u32, SlideAnnotations> {
    map.into_iter()
        .map(|(slide, items, hidden)| {
            let doc = json!({ "version": 1, "slide": slide, "rev": 0, "updatedAt": "1970-01-01T00:00:00.000Z", "items": items, "hiddenMarkers": hidden });
            (slide, serde_json::from_value(doc).unwrap())
        })
        .collect()
}

fn loaded(slides: &[u32]) -> HashMap<u32, SlideAnnotations> {
    docs(slides.iter().map(|&s| (s, json!([]), json!([]))).collect())
}

fn key(s: &str, m: &str, a: &str) -> MarkerKey {
    MarkerKey { session_id: s.into(), message_id: m.into(), attachment_id: a.into() }
}

#[test]
fn a_plain_region_is_a_marker_at_its_rect_with_the_first_line_and_time() {
    let n = notes(vec![("s1", question("q1", 3, "이 부분이 뭐야?\n둘째 줄", "2026-09-29T10:00:00.000Z", vec![region("a1", 3, R, None)]))]);
    let d = loaded(&[3]);
    let markers = derive_markers(Some(&n), |s| d.get(&s), true);
    assert_eq!(markers.keys().copied().collect::<Vec<_>>(), [3]);
    let m = &markers[&3][0];
    assert_eq!(m.rect, R);
    assert_eq!(m.label.as_deref(), Some("이 부분이 뭐야?"));
    assert_eq!(m.key, key("s1", "q1", "a1"));
    assert_eq!(m.count(), 1);
    assert_eq!(m.item_id, None);
    assert_eq!(m.created_at, "2026-09-29T10:00:00.000Z");
}

#[test]
fn an_item_attachment_follows_its_item_then_falls_back_to_its_rect() {
    let annotation = json!({ "id": "an-000000000001", "type": "memo", "text": "메모" });
    let n = notes(vec![("s1", question("q1", 3, "메모 질문", "2026-09-29T10:00:00.000Z", vec![region("a1", 3, R, Some(annotation))]))]);
    let d = docs(vec![(3, json!([memo("an-000000000001", 0.6, 0.7)]), json!([]))]);
    let moved = derive_markers(Some(&n), |s| d.get(&s), true)[&3][0].clone();
    assert_eq!(moved.rect, RegionRect { x: 0.6, y: 0.7, w: 0.12, h: 0.08 });
    assert_eq!(moved.item_id.as_deref(), Some("an-000000000001"));
    assert_eq!(moved.item_type, Some("memo"), "a memo shows its dot on its card");
    let d = loaded(&[3]);
    let gone = derive_markers(Some(&n), |s| d.get(&s), true)[&3][0].clone();
    assert_eq!(gone.rect, R);
    assert_eq!((gone.item_id, gone.item_type), (None, None));
}

#[test]
fn hidden_keys_are_left_out_and_name_the_session_message_and_attachment() {
    let n = notes(vec![
        ("s1", question("q1", 3, "A", "2026-09-29T10:00:00.000Z", vec![region("a1", 3, R, None)])),
        ("s1", question("q2", 3, "B", "2026-09-29T11:00:00.000Z", vec![region("a2", 3, RegionRect { x: 0.5, y: 0.5, w: 0.1, h: 0.1 }, None)])),
    ]);
    let hidden = docs(vec![(3, json!([]), json!([{ "sessionId": "s1", "messageId": "q1", "attachmentId": "a1" }]))]);
    let markers = derive_markers(Some(&n), |s| hidden.get(&s), true)[&3].clone();
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].label.as_deref(), Some("B"));
    // The same key in another session is a different marker.
    let other = docs(vec![(3, json!([]), json!([{ "sessionId": "s9", "messageId": "q1", "attachmentId": "a1" }]))]);
    assert_eq!(derive_markers(Some(&n), |s| other.get(&s), true)[&3].len(), 2);
}

#[test]
fn questions_on_one_rect_stack_into_one_badge_newest_first() {
    let n = notes(vec![
        ("s1", question("q1", 3, "먼저", "2026-09-29T10:00:00.000Z", vec![region("a1", 3, R, None)])),
        ("s2", question("q2", 3, "나중에", "2026-09-29T12:00:00.000Z", vec![region("a2", 3, R, None)])),
        ("s1", question("q3", 3, "", "2026-09-29T11:00:00.000Z", vec![region("a3", 3, R, None)])),
    ]);
    let d = loaded(&[3]);
    let m = derive_markers(Some(&n), |s| d.get(&s), true)[&3][0].clone();
    assert_eq!(m.count(), 3);
    assert_eq!(m.label.as_deref(), Some("나중에"));
    assert_eq!(m.key.session_id, "s2");
    assert_eq!(m.questions.iter().map(|q| q.label.as_deref()).collect::<Vec<_>>(), [Some("나중에"), None, Some("먼저")]);
    assert_eq!(m.id(), "s2:q2:a2", "the id follows the newest question");
}

#[test]
fn the_marker_goes_on_the_attachments_slide_not_the_questions() {
    let n = notes(vec![("s1", question("q1", 3, "앞 슬라이드 그림", "2026-09-29T10:00:00.000Z", vec![region("a1", 2, R, None)]))]);
    let d = loaded(&[2, 3]);
    assert_eq!(derive_markers(Some(&n), |s| d.get(&s), true).keys().copied().collect::<Vec<_>>(), [2]);
}

#[test]
fn images_unloaded_slides_no_notes_and_the_setting_off_give_nothing() {
    let image = json!({ "id": "i1", "kind": "image", "width": 10, "height": 10, "createdAt": "2026-09-29T09:00:00.000Z" });
    let n = notes(vec![("s1", question("q1", 3, "x", "2026-09-29T10:00:00.000Z", vec![image, region("a1", 4, R, None)]))]);
    let (three, four) = (loaded(&[3]), loaded(&[4]));
    assert_eq!(derive_markers(Some(&n), |s| three.get(&s), true).len(), 0, "slide 4 not loaded");
    assert_eq!(derive_markers(Some(&n), |s| four.get(&s), true).len(), 1);
    assert_eq!(derive_markers(Some(&n), |s| four.get(&s), false).len(), 0);
    assert_eq!(derive_markers(None, |s| four.get(&s), true).len(), 0);
}

#[test]
fn questions_on_item_counts_the_questions_asked_with_an_item() {
    let annotation = json!({ "id": "an-000000000001", "type": "rect" });
    let n = notes(vec![
        ("s1", question("q1", 3, "a", "2026-09-29T10:00:00.000Z", vec![region("a1", 3, R, Some(annotation.clone()))])),
        ("s1", question("q2", 3, "b", "2026-09-29T11:00:00.000Z", vec![region("a2", 3, R, Some(annotation))])),
    ]);
    let item = json!({ "id": "an-000000000001", "type": "rect", "color": "yellow", "createdAt": "2026-09-29T08:00:00.000Z", "updatedAt": "2026-09-29T08:00:00.000Z", "rect": R });
    let d = docs(vec![(3, json!([item]), json!([]))]);
    let markers = derive_markers(Some(&n), |s| d.get(&s), true);
    let on3 = markers.get(&3).map(Vec::as_slice);
    assert_eq!(questions_on_item(on3, "an-000000000001"), 2);
    assert_eq!(questions_on_item(on3, "an-000000000002"), 0);
    assert_eq!(questions_on_item(None, "an-000000000001"), 0);
}

// An image 800 × 450 px.
const W: f64 = 800.;
const H: f64 = 450.;

fn r(x: f64, y: f64, w: f64, h: f64) -> RegionRect {
    RegionRect { x, y, w, h }
}

#[test]
fn the_label_goes_left_of_the_bar_when_the_region_leaves_room() {
    assert_eq!(region_label_place(&r(0.3, 0.4, 0.2, 0.1), 1, W, H), RegionLabelPlace::Left);
    // 8 px (bar + gaps) + the label + 2 px: exactly enough.
    let need = 8. + region_label_width(1) + 2.;
    assert_eq!(region_label_place(&r(need / W, 0.4, 0.2, 0.1), 1, W, H), RegionLabelPlace::Left);
    assert_eq!(region_label_place(&r((need - 1.) / W, 0.4, 0.2, 0.1), 1, W, H), RegionLabelPlace::Above);
}

#[test]
fn a_wider_label_needs_more_room_on_the_left() {
    let x = (8. + region_label_width(1) + 2.) / W;
    assert_eq!(region_label_place(&r(x, 0.4, 0.2, 0.1), 1, W, H), RegionLabelPlace::Left);
    assert_eq!(region_label_place(&r(x, 0.4, 0.2, 0.1), 3, W, H), RegionLabelPlace::Above);
    assert!(region_label_width(12) > region_label_width(3));
}

#[test]
fn above_at_the_left_edge_inside_at_the_top_left_corner() {
    assert_eq!(region_label_place(&r(0., 0.3, 0.5, 0.5), 1, W, H), RegionLabelPlace::Above);
    assert_eq!(region_label_place(&r(0., 20. / H, 0.5, 0.5), 1, W, H), RegionLabelPlace::Above);
    assert_eq!(region_label_place(&r(0., 19. / H, 0.5, 0.5), 1, W, H), RegionLabelPlace::Inside);
    assert_eq!(region_label_place(&r(0.01, 0., 0.98, 1.), 2, W, H), RegionLabelPlace::Inside);
}
