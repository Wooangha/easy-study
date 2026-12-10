//! The spool (es_audio::spool): the live recording's files behave as the memory store does (es-core's
//! recording_upload tests), keep the audio across a restart, and mend what a crash can leave.

use std::fs::{self, OpenOptions};
use std::io::Write;

use es_audio::spool::Spool;
use es_core::recording::persister::{ChunkPersister, Persisted};
use es_core::recording::store::{LocalPatch, LocalRecordingInit, RecordingStore, StoreError, StoredSlideEvent};
use es_core::types::SlideViewEvent;

const SECOND: u64 = 32_000;

/// Recognisable audio: each byte from its offset.
fn audio(offset: u64, n: u64) -> Vec<u8> {
    (offset..offset + n).map(|i| (i % 251) as u8).collect()
}

fn init(id: &str) -> LocalRecordingInit {
    LocalRecordingInit::new(id, "doc-1", "녹음", true)
}

#[test]
fn appends_are_exact_a_write_that_landed_is_not_stored_twice_a_hole_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut store = spool.create(&init("r"), 0.).unwrap();
    assert_eq!(store.append_audio(&audio(0, 100), Some(0)), Ok(100));
    assert_eq!(store.append_audio(&audio(0, 100), Some(0)), Ok(100), "the same bytes again: already stored");
    assert_eq!(store.append_audio(&audio(300, 100), Some(300)), Err(StoreError::NotFollowing { at: 300, stored: 100 }));
    assert_eq!(store.append_audio(&audio(100, 50), None), Ok(150), "without an offset: at the end");
    assert_eq!(store.read(0, 1000).unwrap(), audio(0, 150));
    assert_eq!(store.read(140, 5).unwrap(), audio(140, 5));
    assert_eq!(store.read(150, 5).unwrap(), Vec::<u8>::new(), "nothing past the end");
}

#[test]
fn keeps_every_byte_and_the_state_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let spool = Spool::new(dir.path());
        let mut store = spool.create(&init("rec-1"), 1000.).unwrap();
        for i in 0..5 {
            store.append_audio(&audio(i * SECOND, SECOND), None).unwrap();
        }
        store.set_acked(4 * SECOND).unwrap();
        store.update(&LocalPatch { want_paused: Some(true), ..Default::default() }).unwrap();
        store.add_event(SlideViewEvent { t: 1.5, slide: 2 }).unwrap();
    }
    let spool = Spool::new(dir.path());
    let list = spool.list();
    assert_eq!(list.len(), 1);
    let rec = &list[0];
    assert_eq!((rec.captured, rec.acked, rec.want_paused, rec.next_seq), (5 * SECOND, 4 * SECOND, true, 2));
    assert_eq!((rec.doc_id.as_str(), rec.title.as_str(), rec.created_at), ("doc-1", "녹음", 1000.));
    let store = spool.open("rec-1", 2000.);
    // Acknowledged audio stays (a server that lost its last commit can be healed from any offset).
    assert_eq!(store.read(0, 10).unwrap(), audio(0, 10));
    assert_eq!(store.read(4 * SECOND, SECOND).unwrap(), audio(4 * SECOND, SECOND));
    assert_eq!(store.pending_events(10).unwrap(), [StoredSlideEvent { seq: 1, t: 1.5, slide: 2 }]);
}

#[test]
fn events_get_increasing_seq_numbers_dropped_ones_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut store = spool.create(&init("r"), 0.).unwrap();
    for (t, slide) in [(0., 1), (5., 2), (9., 3)] {
        store.add_event(SlideViewEvent { t, slide }).unwrap();
    }
    assert_eq!(store.pending_events(2).unwrap().iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2]);
    store.drop_events(2).unwrap();
    assert_eq!(store.pending_events(10).unwrap(), [StoredSlideEvent { seq: 3, t: 9., slide: 3 }]);
    assert_eq!(store.add_event(SlideViewEvent { t: 12., slide: 4 }).unwrap().seq, 4);
    store.destroy().unwrap();
    assert_eq!(store.load().unwrap(), None);
    assert!(spool.list().is_empty());
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none(), "nothing left on disk");
}

#[test]
fn a_missing_recording_refuses_writes_and_an_unsafe_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut store = spool.open("nope", 0.);
    assert_eq!(store.load(), Ok(None));
    assert!(matches!(store.append_audio(&[0, 0], None), Err(StoreError::Missing(_))));
    assert!(spool.create(&init("../escape"), 0.).is_err());
    assert!(spool.create(&init(""), 0.).is_err());
}

#[test]
fn creating_again_keeps_what_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    spool.create(&init("r"), 0.).unwrap().append_audio(&audio(0, 64), None).unwrap();
    let store = spool.create(&init("r"), 5.).unwrap();
    assert_eq!(store.load().unwrap().unwrap().captured, 64);
}

#[test]
fn a_recording_that_starts_past_zero_continues_from_there() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut i = init("r");
    i.acked = Some(3200);
    let mut store = spool.create(&i, 0.).unwrap();
    assert_eq!(store.append_audio(&audio(3200, 100), Some(3200)), Ok(3300));
    assert_eq!(store.read(3200, 100).unwrap(), audio(3200, 100));
}

#[test]
fn a_crash_after_the_audio_but_before_the_state_keeps_the_audio_in_whole_samples() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut store = spool.create(&init("r"), 0.).unwrap();
    store.append_audio(&audio(0, 100), None).unwrap();
    // The process died after appending 51 more bytes (a torn last sample) and before the state was written.
    OpenOptions::new().append(true).open(dir.path().join("r/audio.pcm")).unwrap().write_all(&audio(100, 51)).unwrap();
    let mut store = spool.open("r", 1.);
    assert_eq!(store.load().unwrap().unwrap().captured, 150);
    // The next chunk follows the whole samples; the torn byte is overwritten.
    assert_eq!(store.append_audio(&audio(150, 10), Some(150)), Ok(160));
    assert_eq!(store.read(0, 1000).unwrap(), audio(0, 160));
}

#[test]
fn a_crash_while_writing_events_loses_no_seq_and_a_torn_line_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut store = spool.create(&init("r"), 0.).unwrap();
    store.add_event(SlideViewEvent { t: 1., slide: 1 }).unwrap();
    // An event appended without its next_seq (the state write did not happen), then half a line.
    let mut f = OpenOptions::new().append(true).open(dir.path().join("r/events.jsonl")).unwrap();
    f.write_all(b"{\"seq\":2,\"t\":2.0,\"slide\":2}\n{\"seq\":3,\"t\"").unwrap();
    drop(f);
    let mut store = spool.open("r", 1.);
    assert_eq!(store.load().unwrap().unwrap().next_seq, 3);
    assert_eq!(store.pending_events(10).unwrap().len(), 2);
    assert_eq!(store.add_event(SlideViewEvent { t: 3., slide: 3 }).unwrap().seq, 3);
    assert_eq!(store.pending_events(10).unwrap().iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2, 3]);
}

#[test]
fn the_persister_writes_chunks_through_the_spool() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    let mut store = spool.create(&init("r"), 0.).unwrap();
    let mut p = ChunkPersister::new(0);
    for i in 0..3 {
        assert_eq!(p.push(&mut store, audio(i * SECOND, SECOND)), Persisted::Saved { recovered: false });
    }
    assert_eq!(store.read(0, 3 * SECOND).unwrap(), audio(0, 3 * SECOND));
}

#[test]
fn the_list_is_oldest_first_and_skips_foreign_folders() {
    let dir = tempfile::tempdir().unwrap();
    let spool = Spool::new(dir.path());
    spool.create(&init("b"), 20.).unwrap();
    spool.create(&init("a"), 10.).unwrap();
    fs::create_dir(dir.path().join("not a recording")).unwrap();
    fs::create_dir(dir.path().join("empty")).unwrap();
    fs::write(dir.path().join("stray.txt"), "x").unwrap();
    assert_eq!(spool.list().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
}
