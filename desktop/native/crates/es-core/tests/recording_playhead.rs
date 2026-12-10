//! The playhead (web/tests/recording-playhead.test.ts; DESIGN §25 "그때 필기 재생"): set / clear semantics. The web
//! store notified its subscribers; here a write says whether it changed anything.

use es_core::recording::playhead::{Playhead, PlayheadCell, same_playhead};

fn at(rid: &str, t: f64, playing: bool) -> Playhead {
    Playhead { doc_id: "doc-1".into(), rid: rid.into(), t, playing }
}

#[test]
fn set_notifies_on_a_change_only_clear_removes_the_playhead_of_that_recording_only() {
    let mut cell = PlayheadCell::default();
    let mut seen: Vec<Option<String>> = Vec::new();
    let mut note = |cell: &PlayheadCell, changed: bool| {
        if changed {
            seen.push(cell.get().map(|p| format!("{}@{}", p.rid, p.t)));
        }
    };
    assert_eq!(cell.get(), None);
    let c = cell.set(None);
    note(&cell, c);
    let c = cell.set(Some(at("rec-1", 12.5, true)));
    note(&cell, c);
    let c = cell.set(Some(at("rec-1", 12.5, true))); // the same values
    note(&cell, c);
    let c = cell.set(Some(at("rec-1", 13., true)));
    note(&cell, c);
    let c = cell.clear("rec-2");
    note(&cell, c);
    let c = cell.clear("rec-1");
    note(&cell, c);
    assert_eq!(seen, [Some("rec-1@12.5".to_string()), Some("rec-1@13".to_string()), None]);
}

#[test]
fn same_playhead_compares_every_field() {
    let a = Playhead { doc_id: "d".into(), rid: "r".into(), t: 1., playing: false };
    assert!(same_playhead(Some(&a), Some(&a.clone())));
    assert!(!same_playhead(Some(&a), Some(&Playhead { playing: true, ..a.clone() })));
    assert!(!same_playhead(Some(&a), Some(&Playhead { t: 2., ..a.clone() })));
    assert!(!same_playhead(Some(&a), Some(&Playhead { doc_id: "e".into(), ..a.clone() })));
    assert!(same_playhead(None, None));
    assert!(!same_playhead(Some(&a), None));
}
