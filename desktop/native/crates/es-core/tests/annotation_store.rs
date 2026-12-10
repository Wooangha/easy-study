//! The annotations of one open lecture (es_core::annotation_store), the cases of web/tests/annotations-store.test.ts
//! and the store's `deck` cases of versions.test.ts. The web tests drive the store with a fake API and timers; here the
//! test is the app: it asks for `next_patch` and reports what came of it (`patched` / `failed`), hands over loads
//! (`fetched`) and stream events (`event`), and sends again when it is told to (`retry_later`, `waiting`).

use std::collections::BTreeSet;

use es_core::annotation_store::{
    AfterEvent, AfterFailure, DocAnnotations, Failure, KEEP_RADIUS, MAX_LOAD_RADIUS, NETWORK_RETRY_MS, Notice, Patch, Refusal, Step,
};
use es_core::annotations::{RECORDING_STAMP_BYTES, annotation_bytes, applied, empty_slide_annotations, item_bounds, stamp_room};
use es_core::ink::MAX_INK_POINTS;
use es_core::types::*;
use serde_json::json;

const NOW: &str = "2026-09-29T10:00:00.000Z";
const A: &str = "an-0000000000aa";
const B: &str = "an-0000000000bb";
const C: &str = "an-0000000000cc";
const D: &str = "an-0000000000dd";

fn item(id: &str, kind: ItemKind) -> AnnotationItem {
    AnnotationItem { id: id.into(), color: AnnotationColor::Yellow, created_at: NOW.into(), updated_at: NOW.into(), recorded_at: None, kind }
}

fn rect(id: &str) -> AnnotationItem {
    item(id, ItemKind::Rect { rect: RegionRect { x: 0.1, y: 0.1, w: 0.2, h: 0.1 } })
}

fn colored(item: AnnotationItem, color: AnnotationColor) -> AnnotationItem {
    AnnotationItem { color, ..item }
}

/// A 펜 stroke of `points` points (5 characters each).
fn ink(id: &str, points: usize) -> AnnotationItem {
    let kind = ItemKind::Ink { rect: RegionRect { x: 0.1, y: 0.1, w: 0.2, h: 0.1 }, width: 0.005, pts: "AAAAA".repeat(points) };
    colored(item(id, kind), AnnotationColor::Black)
}

/// `an-` + `i` in 12 hex: ids of one length, so every item of a kind has the same size.
fn id(i: usize) -> String {
    format!("an-{i:012x}")
}

fn doc(slide: u32, rev: u32, items: Vec<AnnotationItem>) -> SlideAnnotations {
    SlideAnnotations { rev, items, updated_at: NOW.into(), ..empty_slide_annotations(slide) }
}

fn add(item: AnnotationItem) -> AnnotationOp {
    AnnotationOp::Add { item }
}

fn update(id: &str, patch: serde_json::Value) -> AnnotationOp {
    let serde_json::Value::Object(patch) = patch else { panic!("a patch is an object") };
    AnnotationOp::Update { id: id.into(), patch }
}

fn remove(id: &str) -> AnnotationOp {
    AnnotationOp::Remove { id: id.into() }
}

fn slide_event(slide: u32, rev: u32, updated_at: &str, ops: Vec<AnnotationOp>) -> AnnotationEvent {
    AnnotationEvent::Slide { slide, rev, updated_at: updated_at.into(), ops }
}

fn reset_event(annotations: SlideAnnotations) -> AnnotationEvent {
    AnnotationEvent::SlideReset { annotations }
}

/// A store holding these slides, as loaded.
fn loaded(docs: impl IntoIterator<Item = SlideAnnotations>) -> DocAnnotations {
    let mut store = DocAnnotations::new();
    for d in docs {
        store.fetched(d.slide, d);
    }
    store
}

/// Where a ⌘Z / ⇧⌘Z step was (slide, item).
fn at(step: Step) -> (u32, Option<String>) {
    (step.slide, step.item)
}

fn held(store: &DocAnnotations, slide: u32) -> &SlideAnnotations {
    store.slide(slide).expect("the slide is held")
}

fn ids(store: &DocAnnotations, slide: u32) -> Vec<&str> {
    held(store, slide).items.iter().map(|it| it.id.as_str()).collect()
}

/// What the app does on an edit (the web store's mutate, which flushes): apply, then the PATCH that is due, if one.
fn edit(store: &mut DocAnnotations, slide: u32, ops: &[AnnotationOp]) -> Option<Patch> {
    assert_eq!(store.mutate(slide, ops, true, 0), Ok(()));
    store.next_patch(slide)
}

/// The server's answer to the request in flight: the slide as held now, at `rev`.
fn ack(store: &mut DocAnnotations, slide: u32, rev: u32) -> bool {
    let answer = SlideAnnotations { rev, ..held(store, slide).clone() };
    store.patched(slide, answer)
}

/// `op:id` of each op.
fn targets(ops: &[AnnotationOp]) -> Vec<String> {
    ops.iter()
        .map(|op| match op {
            AnnotationOp::Add { item } => format!("add:{}", item.id),
            AnnotationOp::Update { id, .. } => format!("update:{id}"),
            AnnotationOp::Remove { id } => format!("remove:{id}"),
            AnnotationOp::HideMarker { .. } => "hideMarker".into(),
            AnnotationOp::UnhideMarker { .. } => "unhideMarker".into(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Optimistic writes
// ---------------------------------------------------------------------------

#[test]
fn mutate_applies_at_once_and_the_answer_replaces_the_document() {
    let mut s = loaded([doc(3, 2, vec![])]);
    assert_eq!(s.mutate(3, &[add(rect(A))], true, 0), Ok(()));
    assert_eq!(held(&s, 3).items.len(), 1);
    assert_eq!(held(&s, 3).rev, 2, "the rev is the server's until it answers");
    assert_eq!(s.next_patch(3), Some(Patch { slide: 3, base_rev: 2, ops: vec![add(rect(A))] }));
    assert!(s.busy(3) && s.saving());
    let answered = AnnotationItem { updated_at: "server".into(), ..rect(A) };
    assert!(!s.patched(3, doc(3, 3, vec![answered])), "no event came meanwhile: nothing to load");
    assert_eq!(held(&s, 3).rev, 3);
    assert_eq!(held(&s, 3).items[0].updated_at, "server", "the server's normalised form wins");
    assert!(!s.busy(3) && !s.saving());
    assert_eq!(s.mutate(3, &[remove("an-0000000000zz")], true, 0), Err(Refusal::Unchanged), "nothing to change");
    assert_eq!(s.mutate(3, &[], true, 0), Err(Refusal::Unchanged));
    assert_eq!(s.next_patch(3), None, "nothing sent");
    assert_eq!(s.history.undo.len(), 1);
}

#[test]
fn one_request_in_flight_per_slide_the_ops_meanwhile_go_out_next_with_the_returned_rev() {
    let mut s = loaded([doc(3, 0, vec![]), doc(4, 0, vec![])]);
    assert!(edit(&mut s, 3, &[add(rect(A))]).is_some());
    assert_eq!(edit(&mut s, 3, &[add(rect(B))]), None);
    assert_eq!(edit(&mut s, 3, &[update(B, json!({ "color": "blue" }))]), None);
    assert_eq!(ids(&s, 3), [A, B], "both applied locally");
    assert_eq!(edit(&mut s, 4, &[add(rect(C))]).map(|p| p.slide), Some(4), "another slide has its own queue");
    assert!(!s.patched(3, doc(3, 1, vec![rect(A)])));
    let p = s.next_patch(3).expect("what waited");
    assert_eq!(p.base_rev, 1);
    assert_eq!(targets(&p.ops), [format!("add:{B}"), format!("update:{B}")]);
    assert_eq!(ids(&s, 3), [A, B], "the pending ops stay on top of the server's answer");
    assert_eq!(held(&s, 3).items[1].color, AnnotationColor::Blue);
    assert!(!s.patched(3, doc(3, 2, vec![rect(A), colored(rect(B), AnnotationColor::Blue)])));
    assert_eq!(s.next_patch(3), None);
    assert_eq!(held(&s, 3).rev, 2);
}

#[test]
fn a_group_action_on_more_items_than_a_patch_takes_goes_out_in_several_in_order_as_one_undo_step() {
    let items: Vec<AnnotationItem> = (0..150).map(|i| rect(&format!("an-{i:012}"))).collect();
    let item_ids: Vec<&str> = items.iter().map(|it| it.id.as_str()).collect();
    let mut s = loaded([doc(3, 1, items.clone())]);
    // 범위 선택 over all 150, 🗑 삭제: one mutation of 150 removes.
    let removes: Vec<AnnotationOp> = items.iter().map(|it| remove(&it.id)).collect();
    let p = edit(&mut s, 3, &removes).expect("sent");
    assert!(held(&s, 3).items.is_empty(), "applied at once");
    assert_eq!(s.history.undo.len(), 1, "one undo entry");
    assert_eq!(p.ops, removes[..MAX_ANNOTATION_OPS]);
    s.patched(3, doc(3, 2, items[MAX_ANNOTATION_OPS..].to_vec()));
    let p = s.next_patch(3).expect("the rest follows with the returned rev");
    assert_eq!(p.base_rev, 2);
    assert_eq!(p.ops, removes[MAX_ANNOTATION_OPS..]);
    s.patched(3, doc(3, 3, vec![]));
    assert_eq!(s.next_patch(3), None);
    assert_eq!(held(&s, 3).rev, 3);
    // ⌘Z: the 150 re-adds, in z-order, again in two PATCHes.
    assert_eq!(s.undo(0).map(at), Some((3, Some(item_ids[0].to_string()))));
    assert_eq!(ids(&s, 3), item_ids, "the original order");
    assert_eq!(s.next_patch(3).map(|p| p.ops.len()), Some(MAX_ANNOTATION_OPS));
    s.patched(3, doc(3, 4, items[..MAX_ANNOTATION_OPS].to_vec()));
    assert_eq!(ids(&s, 3), item_ids, "the re-adds not sent yet stay on top");
    assert_eq!(s.next_patch(3).map(|p| p.ops.len()), Some(50));
    s.patched(3, doc(3, 5, items.clone()));
    assert_eq!(held(&s, 3).rev, 5);
    assert_eq!(held(&s, 3).items.len(), 150);
    assert_eq!(s.next_patch(3), None);
}

#[test]
fn a_slide_not_loaded_yet_starts_from_an_empty_document_and_the_409_rebases_onto_the_servers() {
    let mut s = DocAnnotations::new();
    let p = edit(&mut s, 9, &[add(rect(A))]).expect("sent");
    assert_eq!(ids(&s, 9), [A]);
    assert_eq!(p.base_rev, 0);
    assert_eq!(s.failed(9, Failure::Conflict(doc(9, 4, vec![rect(C)]))), AfterFailure { flush: true, ..Default::default() });
    assert_eq!(s.next_patch(9).map(|p| p.base_rev), Some(4));
    assert_eq!(ids(&s, 9), [C, A]);
}

// ---------------------------------------------------------------------------
// Conflicts and failures
// ---------------------------------------------------------------------------

#[test]
fn a_409_is_rebased_and_retried_once_a_second_409_replaces_the_document() {
    let mut s = loaded([doc(3, 1, vec![rect(A)]), doc(4, 1, vec![])]);
    edit(&mut s, 4, &[add(rect(D))]).expect("sent");
    edit(&mut s, 3, &[update(A, json!({ "color": "blue" })), add(rect(B))]).expect("sent");
    assert_eq!(edit(&mut s, 3, &[update(B, json!({ "color": "pink" }))]), None, "pending behind the flight");
    // Meanwhile another device deleted A and added C.
    let after = s.failed(3, Failure::Conflict(doc(3, 2, vec![rect(C)])));
    assert_eq!(after, AfterFailure { flush: true, ..Default::default() }, "sent again, without a word");
    let p = s.next_patch(3).expect("the rebased write");
    assert_eq!(p.base_rev, 2);
    assert_eq!(
        targets(&p.ops),
        [format!("add:{B}"), format!("update:{B}")],
        "the update of the deleted A is dropped; our add and its pending update stay"
    );
    assert_eq!(ids(&s, 3), [C, B]);
    assert_eq!(held(&s, 3).items[1].color, AnnotationColor::Pink);
    // Twice in a row: theirs, and a word about it; the slide's undo entries are gone (not the other slide's).
    let theirs = doc(3, 3, vec![rect(C), rect(B)]);
    assert_eq!(s.failed(3, Failure::Conflict(theirs.clone())), AfterFailure { notice: Some(Notice::ConflictReloaded), ..Default::default() });
    assert_eq!(s.next_patch(3), None);
    assert_eq!(held(&s, 3), &theirs);
    assert_eq!(s.history.undo.iter().map(|e| e.slide).collect::<Vec<_>>(), [4]);
    // The next write starts clean (a 409 rebases again).
    assert_eq!(edit(&mut s, 3, &[remove(B)]).map(|p| p.base_rev), Some(3));
    assert!(s.failed(3, Failure::Conflict(doc(3, 4, vec![rect(B), rect(C)]))).flush);
    assert_eq!(s.next_patch(3).map(|p| (p.base_rev, p.ops)), Some((4, vec![remove(B)])));
}

#[test]
fn a_network_failure_keeps_the_local_state_retries_once_then_marks_the_slide_unsaved_until_a_write_succeeds() {
    assert_eq!(NETWORK_RETRY_MS, 2000);
    let mut s = loaded([doc(3, 1, vec![])]);
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    assert_eq!(edit(&mut s, 3, &[add(rect(B))]), None, "waits behind the flight");
    assert_eq!(s.failed(3, Failure::Network), AfterFailure { retry_later: true, ..Default::default() });
    assert_eq!(ids(&s, 3), [A, B], "the local state stays");
    assert!(s.unsaved.is_empty(), "not marked before the retry");
    // NETWORK_RETRY_MS later: the failed ops again, those behind them after them.
    let p = s.next_patch(3).expect("the retry");
    assert_eq!(p.base_rev, 1);
    assert_eq!(targets(&p.ops), [format!("add:{A}"), format!("add:{B}")]);
    assert_eq!(s.failed(3, Failure::Network), AfterFailure::default(), "no more retries by itself");
    assert_eq!(s.unsaved, BTreeSet::from([3]));
    assert!(s.busy(3) && s.saving(), "what failed still waits");
    // Back online (the web store's flushAll): what waits is sent, and retried once again; a success clears the mark.
    assert_eq!(s.waiting(), [3]);
    assert_eq!(s.next_patch(3).map(|p| p.ops.len()), Some(2));
    assert_eq!(s.waiting(), Vec::<u32>::new(), "in flight");
    assert!(s.failed(3, Failure::Network).retry_later);
    assert_eq!(s.unsaved, BTreeSet::from([3]), "still unsaved until a write succeeds");
    s.next_patch(3).expect("the retry");
    assert!(!s.patched(3, doc(3, 2, vec![rect(A), rect(B)])));
    assert!(s.unsaved.is_empty());
    assert!(!s.saving());
}

#[test]
fn a_refused_write_drops_its_ops_says_why_and_reloads_the_slide() {
    let mut s = loaded([doc(3, 1, vec![]), doc(4, 1, vec![])]);
    edit(&mut s, 4, &[add(rect(C))]).expect("sent");
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    assert_eq!(edit(&mut s, 3, &[add(rect(B))]), None, "waits behind the flight");
    let message = String::from("not an item the server takes");
    let after = s.failed(3, Failure::Refused { status: 400, message: message.clone() });
    assert_eq!(after, AfterFailure { refetch: true, notice: Some(Notice::SaveFailed(message)), ..Default::default() });
    assert_eq!(s.next_patch(3), None, "what waited behind it is dropped too");
    assert!(!s.busy(3));
    assert_eq!(s.history.undo.iter().map(|e| e.slide).collect::<Vec<_>>(), [4], "the slide's undo entries are gone");
    assert_eq!(ids(&s, 3), [A, B], "shown until the reload");
    s.fetched(3, doc(3, 1, vec![]));
    assert!(held(&s, 3).items.is_empty(), "reloaded from the server");
    // A 404 (the slide is gone) is refused the same way.
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    assert!(s.failed(3, Failure::Refused { status: 404, message: "gone".into() }).refetch);
}

#[test]
fn a_409_for_another_deck_is_not_rebased_the_writes_are_dropped_and_the_store_stops() {
    let mut s = DocAnnotations::new();
    edit(&mut s, 1, &[add(rect("an-0000000000d1"))]).expect("sent");
    assert_eq!(edit(&mut s, 1, &[add(rect("an-0000000000d2"))]), None, "queued behind the request in flight");
    let message = String::from("the lecture is at another deck");
    assert_eq!(s.failed(1, Failure::DeckChanged(message.clone())), AfterFailure { notice: Some(Notice::DeckChanged(message)), ..Default::default() });
    assert!(s.stopped);
    assert_eq!(s.next_patch(1), None, "not sent again (a rebase would); the queued ops are dropped");
    assert!(!s.saving());
    assert_eq!(s.mutate(1, &[remove("an-0000000000d1")], true, 0), Err(Refusal::Unchanged), "nothing more is written");
}

// ---------------------------------------------------------------------------
// The stream
// ---------------------------------------------------------------------------

#[test]
fn a_slide_event_with_the_next_rev_is_applied_an_older_rev_our_own_echo_is_ignored() {
    let mut s = loaded([doc(3, 1, vec![rect(A)])]);
    let ops = vec![update(A, json!({ "color": "green" })), add(rect(B))];
    assert_eq!(s.event(&slide_event(3, 2, "later", ops.clone())), AfterEvent::default());
    assert_eq!(held(&s, 3).rev, 2);
    assert_eq!(held(&s, 3).updated_at, "later");
    assert_eq!(held(&s, 3).items, applied(&doc(3, 1, vec![rect(A)]), &ops).items, "the same reducer");
    assert_eq!(s.event(&slide_event(3, 2, "x", vec![remove(A)])), AfterEvent::default());
    assert_eq!(s.event(&slide_event(3, 1, "x", vec![remove(A)])), AfterEvent::default());
    assert_eq!(ids(&s, 3), [A, B], "an old rev changes nothing");
    assert_eq!(held(&s, 3).updated_at, "later");
    // A slide not held: nothing to apply it to, nothing to load (it is loaded when it comes into view).
    assert_eq!(s.event(&slide_event(8, 5, "x", vec![add(rect(C))])), AfterEvent::default());
    assert!(s.slide(8).is_none());
}

#[test]
fn a_rev_gap_refetches_the_slide_an_event_during_a_flight_is_applied_by_a_refetch_after_it() {
    let mut s = loaded([doc(3, 1, vec![])]);
    assert_eq!(s.event(&slide_event(3, 5, "x", vec![add(rect(C))])), AfterEvent { refetch: Some(3), ..Default::default() });
    assert!(held(&s, 3).items.is_empty() && held(&s, 3).rev == 1, "not applied");
    s.fetched(3, doc(3, 5, vec![rect(C)]));
    assert_eq!(held(&s, 3).rev, 5);
    s.fetched(3, doc(3, 4, vec![]));
    assert_eq!(ids(&s, 3), [C], "a stale answer (an event applied meanwhile) is ignored");
    // During a flight: not applied now ...
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    assert_eq!(s.event(&slide_event(3, 6, "x", vec![add(rect(B))])), AfterEvent::default());
    assert_eq!(ids(&s, 3), [C, A]);
    // ... but by a refetch after it (once).
    assert!(s.patched(3, doc(3, 7, vec![rect(C), rect(B), rect(A)])), "refetched after the flight");
    edit(&mut s, 3, &[remove(B)]).expect("sent");
    assert!(!s.patched(3, doc(3, 8, vec![rect(C), rect(A)])));
    // A slide-reset during a flight too; a load meanwhile gets the ops in flight on top.
    edit(&mut s, 3, &[add(rect(D))]).expect("sent");
    assert_eq!(s.event(&reset_event(doc(3, 10, vec![rect(B)]))), AfterEvent::default());
    assert_eq!(ids(&s, 3), [C, A, D], "not applied during the flight");
    s.fetched(3, doc(3, 10, vec![rect(B)]));
    assert_eq!(ids(&s, 3), [B, D]);
    assert!(s.patched(3, doc(3, 11, vec![rect(B), rect(D)])));
}

#[test]
fn a_slide_reset_replaces_the_document_summary_events_are_the_apps_to_refetch() {
    let mut s = loaded([doc(3, 1, vec![rect(A)])]);
    assert_eq!(s.event(&reset_event(doc(3, 4, vec![rect(C)]))), AfterEvent::default());
    assert_eq!(ids(&s, 3), [C]);
    assert_eq!(held(&s, 3).rev, 4);
    // An older one, or one of a slide not held, changes nothing.
    s.event(&reset_event(doc(3, 4, vec![])));
    s.event(&reset_event(doc(5, 9, vec![rect(B)])));
    assert_eq!(ids(&s, 3), [C]);
    assert!(s.slide(5).is_none());
    // Ops waiting to be sent again (a network failure) stay on top of the new document.
    edit(&mut s, 3, &[add(rect(B))]).expect("sent");
    assert!(s.failed(3, Failure::Network).retry_later);
    s.event(&reset_event(doc(3, 5, vec![rect(A)])));
    assert_eq!(ids(&s, 3), [A, B]);
    assert_eq!(s.next_patch(3).map(|p| p.base_rev), Some(5));
    // `summary`: the app refetches it (debounced); `qa` and `ping` are not the store's.
    assert_eq!(s.event(&AnnotationEvent::Summary), AfterEvent { summary: true, ..Default::default() });
    assert_eq!(s.event(&AnnotationEvent::Qa { session_id: "s1".into(), updated_at: Some(NOW.into()) }), AfterEvent::default());
    assert_eq!(s.event(&AnnotationEvent::Qa { session_id: "s2".into(), updated_at: None }), AfterEvent::default());
    assert_eq!(s.event(&AnnotationEvent::Ping), AfterEvent::default());
}

#[test]
fn a_deck_event_stops_the_store_no_writes_loads_or_events_after_it() {
    let mut s = loaded([doc(1, 1, vec![]), doc(2, 1, vec![rect(A)])]);
    edit(&mut s, 1, &[add(rect(B))]).expect("sent");
    assert_eq!(edit(&mut s, 1, &[add(rect(C))]), None, "waits behind the flight");
    let deck = AnnotationEvent::Deck { rev: 3, kind: "apply".into(), old_to_new: vec![Some(1), None, Some(2)] };
    assert_eq!(s.event(&deck), AfterEvent { deck: true, ..Default::default() });
    assert!(s.stopped);
    assert_eq!(s.mutate(2, &[add(rect(D))], true, 0), Err(Refusal::Unchanged));
    assert_eq!(s.next_patch(1), None, "what waited is dropped (numbered in the old deck)");
    assert_eq!(s.set_window(2, 1., 3), Vec::<u32>::new(), "nothing is loaded into the old store");
    s.fetched(3, doc(3, 1, vec![rect(D)]));
    assert!(s.slide(3).is_none());
    assert_eq!(s.event(&slide_event(2, 2, "x", vec![remove(A)])), AfterEvent::default());
    assert_eq!(ids(&s, 2), [A]);
    assert_eq!(s.event(&AnnotationEvent::Summary), AfterEvent::default());
    assert_eq!(s.event(&deck), AfterEvent::default(), "told once");
    // What the request in flight comes back with changes nothing: not rebased, not marked.
    assert_eq!(s.failed(1, Failure::Conflict(doc(1, 2, vec![rect(D)]))), AfterFailure::default());
    assert_eq!(held(&s, 1).rev, 1);
    assert!(!s.saving());
}

// ---------------------------------------------------------------------------
// Undo / redo, the window
// ---------------------------------------------------------------------------

#[test]
fn undo_sends_the_inverse_ops_redo_the_ops_again_entries_whose_items_vanished_are_skipped() {
    let mut s = loaded([doc(3, 1, vec![])]);
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    s.patched(3, doc(3, 2, vec![rect(A)]));
    edit(&mut s, 3, &[update(A, json!({ "color": "blue" }))]).expect("sent");
    s.patched(3, doc(3, 3, vec![colored(rect(A), AnnotationColor::Blue)]));
    assert_eq!(s.undo(0).map(at), Some((3, Some(A.into()))));
    assert_eq!(held(&s, 3).items[0].color, AnnotationColor::Yellow);
    assert_eq!(s.next_patch(3).map(|p| p.ops), Some(vec![update(A, json!({ "color": "yellow" }))]));
    s.patched(3, doc(3, 4, vec![rect(A)]));
    assert_eq!(s.redo(0).map(at), Some((3, Some(A.into()))));
    assert_eq!(held(&s, 3).items[0].color, AnnotationColor::Blue);
    assert_eq!(s.next_patch(3).map(|p| p.ops), Some(vec![update(A, json!({ "color": "blue" }))]));
    s.patched(3, doc(3, 5, vec![colored(rect(A), AnnotationColor::Blue)]));
    assert!(!s.history.can_redo());
    // Another device removes A: the remaining entries about it no longer apply and are dropped.
    s.event(&slide_event(3, 6, "x", vec![remove(A)]));
    assert_eq!(s.undo(0).map(at), None);
    assert!(!s.history.can_undo() && !s.history.can_redo());
    assert_eq!(s.next_patch(3), None);
}

#[test]
fn undo_is_of_the_whole_lecture_an_entry_of_a_slide_no_longer_held_is_skipped() {
    let mut s = loaded([doc(3, 1, vec![]), doc(40, 1, vec![])]);
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    ack(&mut s, 3, 2);
    edit(&mut s, 40, &[add(rect(B))]).expect("sent");
    ack(&mut s, 40, 2);
    // ⌘Z undoes the most recent edit wherever it is.
    assert_eq!(s.undo(0).map(at), Some((40, Some(B.into()))));
    s.next_patch(40).expect("sent");
    ack(&mut s, 40, 3);
    assert_eq!(s.redo(0).map(at), Some((40, Some(B.into()))));
    s.next_patch(40).expect("sent");
    ack(&mut s, 40, 4);
    // Far from the focus, slide 40 is dropped: its entry is skipped, the one before it is undone.
    s.set_window(3, 1., 60);
    assert!(s.slide(40).is_none());
    assert_eq!(s.undo(0).map(at), Some((3, Some(A.into()))));
    assert!(held(&s, 3).items.is_empty());
    assert!(!s.history.can_undo());
    assert_eq!(s.history.redo.iter().map(|e| e.slide).collect::<Vec<_>>(), [3]);
}

#[test]
fn can_undo_and_can_redo_follow_the_history() {
    let mut s = loaded([doc(3, 1, vec![])]);
    let state = |s: &DocAnnotations| (s.history.can_undo(), s.history.can_redo());
    assert_eq!(state(&s), (false, false));
    edit(&mut s, 3, &[add(rect(A))]).expect("sent");
    assert_eq!(state(&s), (true, false));
    ack(&mut s, 3, 2);
    assert!(s.undo(0).is_some());
    assert_eq!(state(&s), (false, true));
    s.next_patch(3).expect("sent");
    ack(&mut s, 3, 3);
    assert!(s.redo(0).is_some());
    assert_eq!(state(&s), (true, false));
    s.next_patch(3).expect("sent");
    ack(&mut s, 3, 4);
    // An edit that is not undoable is not recorded; an undoable one clears what could be redone.
    assert_eq!(s.mutate(3, &[update(A, json!({ "color": "pink" }))], false, 0), Ok(()));
    assert_eq!(s.history.undo.len(), 1);
    assert!(s.undo(0).is_some());
    assert_eq!(state(&s), (false, true));
    assert_eq!(s.mutate(3, &[add(rect(B))], true, 0), Ok(()));
    assert_eq!(state(&s), (true, false));
}

#[test]
fn set_window_loads_the_slides_around_the_focus_more_at_a_small_zoom_and_drops_those_far_away() {
    let mut s = DocAnnotations::new();
    assert_eq!(s.set_window(10, 1., 60), (7..=13).collect::<Vec<u32>>());
    for n in 7..=13 {
        s.fetched(n, doc(n, 0, vec![]));
    }
    assert_eq!(s.set_window(10, 1., 60), Vec::<u32>::new(), "all held");
    assert_eq!(s.set_window(10, 0.5, 60), [4, 5, 6, 14, 15, 16]);
    for n in [4, 5, 6, 14, 15, 16] {
        s.fetched(n, doc(n, 0, vec![]));
    }
    // At most MAX_LOAD_RADIUS around the focus, however small the zoom; the edges of the deck clamp.
    let radius = MAX_LOAD_RADIUS;
    assert_eq!(DocAnnotations::new().set_window(30, 0.1, 60), (30 - radius..=30 + radius).collect::<Vec<u32>>());
    assert_eq!(DocAnnotations::new().set_window(30, 0., 60).len(), 2 * radius as usize + 1);
    assert_eq!(DocAnnotations::new().set_window(30, 3., 60), [29, 30, 31]);
    assert_eq!(DocAnnotations::new().set_window(1, 1., 60), [1, 2, 3, 4]);
    assert_eq!(DocAnnotations::new().set_window(60, 1., 60), [57, 58, 59, 60]);
    assert_eq!(DocAnnotations::new().set_window(2, 1., 3), [1, 2, 3]);
    // Farther than KEEP_RADIUS: dropped, unless a write of it is not acknowledged yet.
    s.mutate(5, &[add(rect(A))], true, 0).expect("applied");
    let focus = 16 + KEEP_RADIUS;
    assert_eq!(s.set_window(focus, 1., 60), (focus - 3..=focus + 3).collect::<Vec<u32>>());
    let mut kept: Vec<u32> = s.slides.keys().copied().collect();
    kept.sort_unstable();
    assert_eq!(kept, [5, 16], "16 is KEEP_RADIUS away; 5 is being written");
    s.next_patch(5).expect("sent");
    s.set_window(focus, 1., 60);
    assert!(s.slide(5).is_some(), "in flight");
    ack(&mut s, 5, 1);
    s.set_window(focus, 1., 60);
    assert!(s.slide(5).is_none(), "acknowledged: dropped");
}

// ---------------------------------------------------------------------------
// The caps 펜 strokes fill (DESIGN §29)
// ---------------------------------------------------------------------------

#[test]
fn strokes_are_counted_apart_a_slide_full_of_other_items_still_takes_a_stroke_but_not_another_item() {
    let rects: Vec<AnnotationItem> = (0..MAX_ANNOTATION_ITEMS).map(|i| rect(&id(i))).collect();
    let mut s = loaded([doc(3, 1, rects)]);
    assert_eq!(s.mutate(3, &[add(ink(&id(1000), 1))], true, 0), Ok(()));
    assert_eq!(s.mutate(3, &[add(rect(&id(1001)))], true, 0), Err(Refusal::TooManyItems));
    assert_eq!(held(&s, 3).items.len(), MAX_ANNOTATION_ITEMS + 1);
}

#[test]
fn max_ink_strokes_strokes_take_no_more_nothing_sent_another_item_still_fits() {
    let strokes: Vec<AnnotationItem> = (0..MAX_INK_STROKES).map(|i| ink(&id(i), 1)).collect();
    let mut s = loaded([doc(3, 1, strokes)]);
    assert_eq!(s.mutate(3, &[add(ink(&id(MAX_INK_STROKES), 1))], true, 0), Err(Refusal::TooMuchOnSlide));
    assert_eq!(s.next_patch(3), None);
    assert_eq!(held(&s, 3).items.len(), MAX_INK_STROKES);
    assert!(!s.history.can_undo());
    assert_eq!(s.mutate(3, &[add(rect(&id(MAX_INK_STROKES + 1)))], true, 0), Ok(()));
}

#[test]
fn a_write_that_would_pass_max_slide_annotation_bytes_is_refused_before_it_is_sent_a_remove_still_goes() {
    // As many of the longest strokes as fit: one more would pass the cap.
    let big = |i: usize| ink(&id(i), MAX_INK_POINTS);
    let one = annotation_bytes(&doc(3, 1, vec![big(0)]));
    let per = annotation_bytes(&doc(3, 1, vec![big(0), big(1)])) - one;
    let n = (MAX_SLIDE_ANNOTATION_BYTES - (one - per)) / per;
    let strokes: Vec<AnnotationItem> = (0..n).map(big).collect();
    assert!(annotation_bytes(&doc(3, 1, strokes.clone())) <= MAX_SLIDE_ANNOTATION_BYTES);
    let mut s = loaded([doc(3, 1, strokes)]);
    assert_eq!(s.mutate(3, &[add(big(n))], true, 0), Err(Refusal::TooMuchOnSlide));
    assert_eq!(s.next_patch(3), None);
    assert_eq!(s.mutate(3, &[remove(&id(0))], true, 0), Ok(()));
    assert_eq!(s.mutate(3, &[add(big(n))], true, 0), Ok(()), "room again");
}

#[test]
fn a_slide_with_max_hidden_markers_hides_no_more_showing_one_again_still_goes() {
    let key = |i: usize| MarkerKey { session_id: "s1".into(), message_id: format!("m{i}"), attachment_id: format!("a{i}") };
    let hidden_markers: Vec<MarkerKey> = (0..MAX_HIDDEN_MARKERS).map(key).collect();
    let mut s = loaded([SlideAnnotations { hidden_markers, ..doc(3, 1, vec![]) }]);
    assert_eq!(s.mutate(3, &[AnnotationOp::HideMarker { key: key(MAX_HIDDEN_MARKERS) }], true, 0), Err(Refusal::TooManyHidden));
    assert_eq!(s.next_patch(3), None);
    assert_eq!(s.mutate(3, &[AnnotationOp::UnhideMarker { key: key(0) }], true, 0), Ok(()));
    assert_eq!(s.mutate(3, &[AnnotationOp::HideMarker { key: key(MAX_HIDDEN_MARKERS) }], true, 0), Ok(()));
}

#[test]
fn an_undo_the_caps_refuse_moves_to_the_redo_stack_and_undoes_nothing_else_in_its_place() {
    let rects: Vec<AnnotationItem> = (0..MAX_ANNOTATION_ITEMS).map(|i| rect(&id(i))).collect();
    let mut s = loaded([doc(3, 1, rects)]);
    edit(&mut s, 3, &[update(&id(0), json!({ "color": "blue" }))]).expect("sent");
    ack(&mut s, 3, 2);
    edit(&mut s, 3, &[remove(&id(1))]).expect("sent");
    ack(&mut s, 3, 3);
    // Another device fills the slide again: putting the removed rect back would pass MAX_ANNOTATION_ITEMS.
    s.event(&slide_event(3, 4, "x", vec![add(rect(&id(999)))]));
    let step = s.undo(0).expect("a step");
    assert_eq!((step.slide, step.item.as_deref(), step.refused), (3, Some(id(1).as_str()), Some(Refusal::TooManyItems)), "the app shows where and why");
    assert_eq!(held(&s, 3).items.len(), MAX_ANNOTATION_ITEMS);
    assert_eq!(s.next_patch(3), None, "nothing sent");
    assert_eq!(held(&s, 3).items[0].color, AnnotationColor::Blue, "the older edit is not undone in its place");
    assert_eq!((s.history.undo.len(), s.history.redo.len()), (1, 1));
    // The next ⌘Z is the older edit.
    assert_eq!(s.undo(0).map(at), Some((3, Some(id(0)))));
    assert_eq!(held(&s, 3).items[0].color, AnnotationColor::Yellow);
}

// ---------------------------------------------------------------------------
// Room for the server's recording stamps, and an add refused for a full slide (DESIGN §29)
// ---------------------------------------------------------------------------

const S: &str = "an-0000000000e1";
const T: &str = "an-0000000000e2";
const F: &str = "an-0000000000f0";

fn stroke(id: &str, recorded_at: Option<RecordedAt>) -> AnnotationItem {
    AnnotationItem { recorded_at, ..ink(id, 40) }
}

fn filler(chars: usize) -> AnnotationItem {
    let rect = RegionRect { x: 0., y: 0., w: 0.1, h: 0.1 };
    item(F, ItemKind::Text { rect, text: "x".repeat(chars), size: None, font: None, bold: None, auto_width: None })
}

/// Slide 3 filled so that `free` bytes are left once `adds` are applied.
fn filled(free: usize, adds: &[AnnotationOp]) -> SlideAnnotations {
    let bare = applied(&doc(3, 1, vec![filler(0)]), adds);
    doc(3, 1, vec![filler(MAX_SLIDE_ANNOTATION_BYTES - annotation_bytes(&bare) - free)])
}

#[test]
fn an_add_without_its_own_recorded_at_leaves_room_for_the_stamp_the_server_adds() {
    let unstamped = add(stroke(S, None));
    assert_eq!(stamp_room(&applied(&doc(3, 1, vec![]), std::slice::from_ref(&unstamped)), std::slice::from_ref(&unstamped)), RECORDING_STAMP_BYTES);
    let mut s = loaded([filled(RECORDING_STAMP_BYTES - 10, std::slice::from_ref(&unstamped))]);
    assert_eq!(s.mutate(3, std::slice::from_ref(&unstamped), true, 0), Err(Refusal::TooMuchOnSlide), "it fits only without the stamp");
    assert_eq!(s.next_patch(3), None);
    // Stamped here (this device records): no room needed.
    let stamped = add(stroke(S, Some(RecordedAt { rid: "rec-20261002-100000-abcd".into(), t: 12.5 })));
    let mut u = loaded([filled(5, std::slice::from_ref(&stamped))]);
    assert_eq!(u.mutate(3, &[stamped], true, 0), Ok(()));
}

#[test]
fn the_room_counts_the_adds_still_in_flight_and_waiting_not_only_the_new_one() {
    let first = add(stroke(S, None));
    let second = add(stroke(T, None));
    // Room for both strokes and one stamp, not two.
    let mut s = loaded([filled(RECORDING_STAMP_BYTES + 30, &[first.clone(), second.clone()])]);
    // Alone, the first one has room for its stamp (the second's bytes are free still).
    assert!(edit(&mut s, 3, &[first]).is_some(), "in flight");
    assert_eq!(s.mutate(3, &[second], true, 0), Err(Refusal::TooMuchOnSlide), "the stamp of the one in flight counts too");
}

#[test]
fn a_write_that_only_adds_refused_because_the_slide_is_full_drops_just_those_items_what_waits_and_the_history_stay() {
    let mut s = loaded([filled(4000, &[])]);
    edit(&mut s, 3, &[update(F, json!({ "color": "blue" }))]).expect("sent");
    ack(&mut s, 3, 2);
    edit(&mut s, 3, &[add(stroke(S, None))]).expect("sent");
    // Waiting behind it: a recolor of that stroke and another item.
    assert_eq!(edit(&mut s, 3, &[update(S, json!({ "color": "red" }))]), None);
    assert_eq!(edit(&mut s, 3, &[add(rect(A))]), None);
    let after = s.failed(3, Failure::Refused { status: 400, message: "too much on this slide".into() });
    assert_eq!(after, AfterFailure { flush: true, notice: Some(Notice::TooMuchOnSlide), ..Default::default() }, "not reloaded");
    assert_eq!(ids(&s, 3), [F, A], "the refused stroke is gone, the rest stays");
    assert_eq!(held(&s, 3).items[0].color, AnnotationColor::Blue);
    let p = s.next_patch(3).expect("what waited is sent");
    assert_eq!(p.ops, [add(rect(A))], "without the recolor of the refused stroke");
    assert_eq!(p.base_rev, 2);
    // The history keeps the slide's other entries: ⌘Z takes back the rect, then (past the recolor of the stroke that
    // is gone) the filler's color.
    s.patched(3, doc(3, 3, vec![held(&s, 3).items[0].clone(), rect(A)]));
    assert_eq!(s.undo(0).map(at), Some((3, Some(A.into()))));
    assert_eq!(ids(&s, 3), [F]);
    s.next_patch(3).expect("sent");
    ack(&mut s, 3, 4);
    assert_eq!(s.undo(0).map(at), Some((3, Some(F.into()))));
    assert_eq!(held(&s, 3).items[0].color, AnnotationColor::Yellow);
}

// ---------------------------------------------------------------------------
// Documents from the server (the web store also keeps the held item objects; here items are values)
// ---------------------------------------------------------------------------

#[test]
fn a_writes_answer_a_slide_reset_and_a_409_are_taken_with_the_ops_not_acknowledged_on_top() {
    let ink_at = |id: &str, x: f64| {
        let kind = ItemKind::Ink { rect: RegionRect { x, y: 0.1, w: 0.2, h: 0.1 }, width: 0.005, pts: "AAAAAgggg_____".into() };
        colored(item(id, kind), AnnotationColor::Black)
    };
    let server_c = AnnotationItem { updated_at: "server".into(), ..ink_at(C, 0.5) };
    let mut s = loaded([doc(3, 1, vec![ink_at(A, 0.1), rect(B)])]);
    // A stroke written: the answer brings the new one with the server's updatedAt.
    edit(&mut s, 3, &[add(ink_at(C, 0.5))]).expect("sent");
    s.patched(3, doc(3, 2, vec![ink_at(A, 0.1), rect(B), server_c.clone()]));
    assert_eq!(held(&s, 3).items[2].updated_at, "server", "the server's updatedAt is kept");
    // Another device moved A (slide-reset): A is new, the rest stays.
    s.event(&reset_event(doc(3, 3, vec![ink_at(A, 0.3), rect(B), server_c.clone()])));
    assert_eq!(item_bounds(&held(&s, 3).items[0]).x, 0.3);
    assert_eq!(held(&s, 3).items[2], server_c);
    // A 409: their document (D added) with our remove on top.
    edit(&mut s, 3, &[remove(B)]).expect("sent");
    s.failed(3, Failure::Conflict(doc(3, 4, vec![ink_at(A, 0.3), rect(B), server_c.clone(), rect(D)])));
    assert_eq!(ids(&s, 3), [A, C, D]);
    s.next_patch(3).expect("sent again");
    // Twice in a row: theirs is taken.
    let theirs = doc(3, 5, vec![ink_at(A, 0.3), server_c]);
    s.failed(3, Failure::Conflict(theirs.clone()));
    assert_eq!(held(&s, 3), &theirs);
}
