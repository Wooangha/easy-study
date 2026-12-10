//! Live recording, client side (web/tests/recording-upload.test.ts; DESIGN §22): the PCM chunker, the local store, the
//! persister and the offset uploader (resend from the acknowledged offset, 409 gap healing, backoff, login wait,
//! pause/resume/stop order), driven against a fake server that implements the contract. The uploader is a state
//! machine here: the harness sends its requests to the fake server and runs its waits at once, so one request is in
//! flight by construction.

use std::collections::VecDeque;

use es_core::recording::persister::{ChunkPersister, Persisted};
use es_core::recording::pcm::{
    BYTES_PER_SECOND, CHUNK_BYTES, PcmChunker, PcmError, bytes_to_seconds, concat_bytes, level_of, meter_fraction, samples_of,
    seconds_to_bytes,
};
use es_core::recording::store::{
    Block, KEEP_ACKED_BYTES, LocalPatch, LocalRecording, LocalRecordingInit, MemoryRecordingDb, MemoryRecordingStore, RecordingStore,
    StoreError, StoredSlideEvent, read_blocks,
};
use es_core::recording::uploader::{
    HttpError, HttpResult, LiveUploader, Method, SendFailure, UploadBody, UploadError, UploadRequest, UploaderAction, UploaderEnd,
    UploaderEvent, UploaderFatal, UploaderOptions, jitter, next_backoff, offset_of, slides_body,
};
use es_core::types::{
    AlignmentKind, RecordingInfo, RecordingLanguage, RecordingSource, RecordingStatus, SlideViewEvent, TranscriptStatus,
};
use serde_json::{Value, json};

/// Deterministic "audio": byte i of the stream is (i × 7 + 3) & 0xff.
fn audio(from: u64, length: u64) -> Vec<u8> {
    (from..from + length).map(|i| ((i * 7 + 3) & 0xff) as u8).collect()
}

const SECOND: u64 = BYTES_PER_SECOND;

// ---------------------------------------------------------------------------
// PcmChunker
// ---------------------------------------------------------------------------

#[test]
fn collects_100_ms_blocks_into_exact_1_s_chunks_flush_gives_the_rest() {
    let mut chunker = PcmChunker::default();
    assert_eq!(chunker.chunk_bytes(), CHUNK_BYTES);
    let block = SECOND / 10; // 3200 B = 100 ms
    let mut chunks = Vec::new();
    for i in 0..25 {
        chunks.extend(chunker.push(&audio(i * block, block)).unwrap());
    }
    assert_eq!(chunks.len(), 2);
    assert!(chunks.iter().all(|c| c.len() == CHUNK_BYTES));
    assert_eq!(chunker.pending_bytes() as u64, 5 * block);
    let rest = chunker.flush().unwrap();
    assert_eq!(rest.len() as u64, 5 * block);
    assert_eq!(chunker.flush(), None);
    chunks.push(rest);
    assert_eq!(concat_bytes(&chunks), audio(0, 25 * block));
}

#[test]
fn a_block_larger_than_a_chunk_is_split_across_chunks() {
    let mut chunker = PcmChunker::new(8).unwrap();
    let chunks = chunker.push(&audio(0, 20)).unwrap();
    assert_eq!(chunks.iter().map(Vec::len).collect::<Vec<_>>(), [8, 8]);
    let mut all = chunks;
    all.push(chunker.flush().unwrap());
    assert_eq!(concat_bytes(&all), audio(0, 20));
}

#[test]
fn refuses_half_samples_and_odd_chunk_sizes() {
    assert_eq!(PcmChunker::new(7).err(), Some(PcmError::ChunkSize(7)));
    assert!(PcmChunker::new(0).is_err());
    assert_eq!(PcmChunker::default().push(&[0; 3]).err(), Some(PcmError::HalfSample));
}

#[test]
fn reset_drops_what_is_held() {
    let mut chunker = PcmChunker::new(8).unwrap();
    chunker.push(&audio(0, 6)).unwrap();
    chunker.reset();
    assert_eq!(chunker.pending_bytes(), 0);
    assert_eq!(chunker.flush(), None);
}

#[test]
fn bytes_and_seconds() {
    assert_eq!(SECOND, 32000);
    assert_eq!(bytes_to_seconds(64000), 2.);
    assert_eq!(seconds_to_bytes(1.5), 48000);
    assert_eq!(seconds_to_bytes(0.00003), 0); // whole samples only
    assert_eq!(seconds_to_bytes(-1.), 0);
    assert_eq!(seconds_to_bytes(f64::NAN), 0);
}

#[test]
fn level_silence_is_minus_100_db_full_scale_about_0_db_the_meter_maps_minus_60_to_0() {
    let silence = level_of(&[0; 160]);
    assert_eq!((silence.rms_db, silence.peak_db), (-100., -100.));
    let square: Vec<i16> = (0..160).map(|i| if i % 2 == 1 { 32767 } else { -32768 }).collect();
    let loud = level_of(&square);
    assert!(loud.rms_db > -0.01 && loud.rms_db <= 0.0001, "{}", loud.rms_db);
    let quiet = level_of(&[328; 160]); // ≈ −40 dBFS
    assert!((quiet.rms_db + 40.).abs() < 0.1, "{}", quiet.rms_db);
    assert_eq!(meter_fraction(-100.), 0.);
    assert_eq!(meter_fraction(0.), 1.);
    assert_eq!(meter_fraction(-30.), 0.5);
    assert_eq!(meter_fraction(f64::NAN), 0.);
}

#[test]
fn samples_of_reads_s16le() {
    assert_eq!(samples_of(&[0x34, 0x12, 0xff, 0x7f]), [0x1234, 0x7fff]);
    assert_eq!(samples_of(&[0x34, 0x12, 0xff]), [0x1234], "a trailing odd byte is left out");
}

// ---------------------------------------------------------------------------
// The local store
// ---------------------------------------------------------------------------

fn init(id: &str) -> LocalRecordingInit {
    LocalRecordingInit::new(id, "doc-1", "녹음", true)
}

#[test]
fn keeps_the_audio_past_the_acknowledged_offset_plus_a_60_s_tail_reads_stop_at_a_hole() {
    let mut db = MemoryRecordingDb::default();
    let mut store = db.create(&init("rec-1"), 0.);
    for i in 0..70 {
        store.append_audio(&audio(i * SECOND, SECOND), None).unwrap();
    }
    assert_eq!(store.load().unwrap().unwrap().captured, 70 * SECOND);
    store.set_acked(70 * SECOND).unwrap();
    assert_eq!(store.read(0, 10).unwrap().len(), 0);
    assert_eq!(store.read(10 * SECOND + 5, 100).unwrap(), audio(10 * SECOND + 5, 100));
    assert_eq!(store.read(69 * SECOND, 10 * SECOND).unwrap().len() as u64, SECOND); // only what exists
    // 10 s dropped, the last 60 s kept.
    assert_eq!(db.blocks("rec-1")[0].offset, 10 * SECOND);
    assert_eq!(KEEP_ACKED_BYTES, 60 * SECOND);
    let holey = [Block { offset: 0, bytes: audio(0, 4) }, Block { offset: 8, bytes: audio(8, 4) }];
    assert_eq!(read_blocks(&holey, 0, 100).len(), 4);
}

#[test]
fn events_get_increasing_seq_numbers_dropped_ones_are_gone() {
    let mut db = MemoryRecordingDb::default();
    let mut store = db.create(&init("r"), 0.);
    for (t, slide) in [(0., 1), (5., 2), (9., 3)] {
        store.add_event(SlideViewEvent { t, slide }).unwrap();
    }
    assert_eq!(store.pending_events(2).unwrap().iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2]);
    store.drop_events(2).unwrap();
    assert_eq!(store.pending_events(10).unwrap(), [StoredSlideEvent { seq: 3, t: 9., slide: 3 }]);
    store.destroy().unwrap();
    assert_eq!(store.load().unwrap(), None);
    assert!(db.list().is_empty());
}

#[test]
fn the_offset_makes_appends_exact_a_write_that_landed_is_not_stored_twice_a_hole_is_refused() {
    let mut db = MemoryRecordingDb::default();
    let mut store = db.create(&init("r"), 0.);
    assert_eq!(store.append_audio(&audio(0, 100), Some(0)), Ok(100));
    assert_eq!(store.append_audio(&audio(0, 100), Some(0)), Ok(100), "the same bytes again: already stored");
    assert_eq!(store.append_audio(&audio(300, 100), Some(300)), Err(StoreError::NotFollowing { at: 300, stored: 100 }));
    assert_eq!(store.append_audio(&audio(100, 50), None), Ok(150), "without an offset: at the end");
    assert_eq!(store.read(0, 1000).unwrap(), audio(0, 150));
}

#[test]
fn a_missing_recording_refuses_writes() {
    let mut db = MemoryRecordingDb::default();
    let mut store = db.open("nope", 0.);
    assert_eq!(store.load(), Ok(None));
    assert!(matches!(store.append_audio(&[0, 0], None), Err(StoreError::Missing(_))));
}

// ---------------------------------------------------------------------------
// The persister
// ---------------------------------------------------------------------------

/// A store whose writes fail while `failing` is set (a full disk), or land and then report a failure.
struct Flaky<'a> {
    inner: MemoryRecordingStore<'a>,
    failing: bool,
    land_then_fail: u32,
}

impl RecordingStore for Flaky<'_> {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn load(&self) -> Result<Option<LocalRecording>, StoreError> {
        self.inner.load()
    }
    fn append_audio(&mut self, bytes: &[u8], at: Option<u64>) -> Result<u64, StoreError> {
        if self.failing {
            return Err(StoreError::Full);
        }
        if self.land_then_fail > 0 {
            // The write lands, but the answer is lost.
            self.land_then_fail -= 1;
            self.inner.append_audio(bytes, at)?;
            return Err(StoreError::Io("connection to the database lost".into()));
        }
        self.inner.append_audio(bytes, at)
    }
    fn read(&self, offset: u64, max: u64) -> Result<Vec<u8>, StoreError> {
        self.inner.read(offset, max)
    }
    fn set_acked(&mut self, n: u64) -> Result<(), StoreError> {
        self.inner.set_acked(n)
    }
    fn update(&mut self, patch: &LocalPatch) -> Result<LocalRecording, StoreError> {
        self.inner.update(patch)
    }
    fn add_event(&mut self, event: SlideViewEvent) -> Result<StoredSlideEvent, StoreError> {
        self.inner.add_event(event)
    }
    fn pending_events(&self, max: usize) -> Result<Vec<StoredSlideEvent>, StoreError> {
        self.inner.pending_events(max)
    }
    fn drop_events(&mut self, seq: u64) -> Result<(), StoreError> {
        self.inner.drop_events(seq)
    }
    fn destroy(&mut self) -> Result<(), StoreError> {
        self.inner.destroy()
    }
}

#[test]
fn a_chunk_the_store_refuses_stays_queued_and_is_written_first_once_the_store_works_again() {
    let mut db = MemoryRecordingDb::default();
    let mut store = Flaky { inner: db.create(&init("r"), 0.), failing: false, land_then_fail: 0 };
    let mut p = ChunkPersister::new(0);
    assert_eq!(p.push(&mut store, audio(0, 1000)), Persisted::Saved { recovered: false });
    store.failing = true;
    assert_eq!(p.push(&mut store, audio(1000, 1000)), Persisted::Failed { error: StoreError::Full, unsaved_bytes: 1000, first: true });
    assert_eq!(p.push(&mut store, audio(2000, 500)), Persisted::Failed { error: StoreError::Full, unsaved_bytes: 1500, first: false });
    assert_eq!(p.unsaved_bytes, 1500);
    assert_eq!(store.load().unwrap().unwrap().captured, 1000, "nothing after the failure is stored out of order");
    store.failing = false;
    assert_eq!(p.push(&mut store, audio(2500, 500)), Persisted::Saved { recovered: true });
    assert_eq!(p.unsaved_bytes, 0);
    assert!(!p.failing);
    assert_eq!(store.read(0, 10_000).unwrap(), audio(0, 3000), "every byte once, in order, no hole");
}

#[test]
fn a_write_that_landed_although_it_reported_a_failure_is_not_stored_twice() {
    let mut db = MemoryRecordingDb::default();
    let mut store = Flaky { inner: db.create(&init("r"), 0.), failing: false, land_then_fail: 1 };
    let mut p = ChunkPersister::new(0);
    assert!(matches!(p.push(&mut store, audio(0, 800)), Persisted::Failed { unsaved_bytes: 800, first: true, .. }));
    assert_eq!(p.flush(&mut store), Persisted::Saved { recovered: true });
    assert_eq!(p.unsaved_bytes, 0);
    assert_eq!(store.read(0, 10_000).unwrap(), audio(0, 800));
    assert_eq!(store.load().unwrap().unwrap().captured, 800);
    assert_eq!(p.flush(&mut store), Persisted::Nothing);
}

#[test]
fn continues_a_recording_from_the_bytes_already_stored() {
    let mut db = MemoryRecordingDb::default();
    let mut inner = db.create(&init("r"), 0.);
    inner.append_audio(&audio(0, 400), None).unwrap();
    let mut store = Flaky { inner, failing: true, land_then_fail: 0 };
    let mut p = ChunkPersister::new(400);
    assert!(matches!(p.push(&mut store, audio(400, 100)), Persisted::Failed { .. }));
    store.failing = false;
    p.flush(&mut store);
    assert_eq!(store.read(0, 1000).unwrap(), audio(0, 500));
}

// ---------------------------------------------------------------------------
// Backoff
// ---------------------------------------------------------------------------

#[test]
fn backoff_250_ms_doubling_to_4_s_with_25_percent_jitter() {
    let mut seq = Vec::new();
    let mut b = 0;
    for _ in 0..7 {
        b = next_backoff(b, 250, 4000);
        seq.push(b);
    }
    assert_eq!(seq, [250, 500, 1000, 2000, 4000, 4000, 4000]);
    assert_eq!(jitter(1000, 0.), 750);
    assert_eq!(jitter(1000, 1.), 1250);
    assert_eq!(jitter(1000, 0.5), 1000);
    assert_eq!(offset_of(&json!({ "offset": 12 })), Some(12));
    assert_eq!(offset_of(&json!({ "offset": 12.0 })), Some(12));
    assert_eq!(offset_of(&json!({ "offset": -1 })), None);
    assert_eq!(offset_of(&json!({ "offset": 1.5 })), None);
    assert_eq!(offset_of(&json!(null)), None);
    assert_eq!(HttpError::of(400, &json!({ "error": "bad" })).text(), "HTTP 400: bad");
    assert_eq!(HttpError::of(502, &Value::Null).text(), "HTTP 502");
    let events = [StoredSlideEvent { seq: 1, t: 44.9, slide: 3 }, StoredSlideEvent { seq: 2, t: 1e21, slide: 1 }];
    assert_eq!(slides_body(&events), r#"[{"t":44.9,"slide":3},{"t":1e+21,"slide":1}]"#);
}

// ---------------------------------------------------------------------------
// A fake server implementing the contract (POST audio?offset, slides, pause, resume, stop; GET recording)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// The request never arrives.
    Network,
    /// The server handles it, the answer is lost.
    Lost,
    E502,
    E429,
    E401,
}

struct FakeServer {
    data: Vec<u8>,
    status: RecordingStatus,
    slides: Vec<(f64, u32)>,
    log: Vec<String>,
    faults: VecDeque<Fault>,
    deleted: bool,
    retry_after: u64,
    /// The largest body accepted (413 above).
    max_body: usize,
    /// Answers every pause with a 409 although it records.
    stubborn_pause: bool,
    pauses: u32,
    /// Refuses every slide-view event with a 400.
    strict_slides: bool,
}

impl FakeServer {
    fn new() -> Self {
        FakeServer {
            data: Vec::new(),
            status: RecordingStatus::Recording,
            slides: Vec::new(),
            log: Vec::new(),
            faults: VecDeque::new(),
            deleted: false,
            retry_after: 0,
            max_body: usize::MAX,
            stubborn_pause: false,
            pauses: 0,
            strict_slides: false,
        }
    }

    fn info(&self) -> Value {
        serde_json::to_value(RecordingInfo {
            id: "rec-1".into(),
            doc_id: "doc-1".into(),
            title: "녹음".into(),
            source: RecordingSource::Live,
            status: self.status,
            language: RecordingLanguage::Ko,
            detected_language: None,
            model: "m".into(),
            live_transcribe: true,
            created_at: "2026-09-27T00:00:00Z".into(),
            duration_sec: bytes_to_seconds(self.data.len() as u64),
            transcript_status: TranscriptStatus::Running,
            transcribed_sec: 0.,
            alignment: AlignmentKind::Timeline,
            has_manual_markers: false,
            error: None,
            playback: None,
        })
        .unwrap()
    }

    fn http(&mut self, req: &UploadRequest) -> Result<HttpResult, SendFailure> {
        if req.path.ends_with("/pause") && self.stubborn_pause {
            self.pauses += 1;
            return Ok(HttpResult::new(409, json!({ "error": "녹음 중이 아닙니다" })));
        }
        if req.path.ends_with("/slides") && self.strict_slides {
            self.log.push("POST /slides 400".into());
            return Ok(HttpResult::new(400, json!({ "error": "잘못된 슬라이드 이벤트입니다" })));
        }
        let fault = self.faults.pop_front();
        match fault {
            Some(Fault::Network) => return Err(SendFailure::Network),
            Some(Fault::E502) => return Ok(HttpResult::new(502, Value::Null)),
            Some(Fault::E429) => return Ok(HttpResult { status: 429, json: json!({ "error": "busy" }), retry_after: self.retry_after }),
            Some(Fault::E401) => return Ok(HttpResult::new(401, json!({ "error": "login required" }))),
            _ => {}
        }
        let res = self.handle(req);
        if fault == Some(Fault::Lost) {
            return Err(SendFailure::Timeout);
        }
        Ok(res)
    }

    fn handle(&mut self, req: &UploadRequest) -> HttpResult {
        let rest = req.path.strip_prefix("/api/docs/doc-1/recordings/rec-1").expect("unexpected path");
        let (route, offset) = match rest.split_once("?offset=") {
            Some((route, n)) => (route, Some(n.parse::<usize>().unwrap())),
            None => (rest, None),
        };
        let method = if req.method == Method::Get { "GET" } else { "POST" };
        self.log.push(match offset {
            Some(n) => format!("{method} {route} {n}"),
            None => format!("{method} {route}").trim().to_string(),
        });
        if self.deleted {
            return HttpResult::new(404, json!({ "error": "not found" }));
        }
        let live = matches!(self.status, RecordingStatus::Recording | RecordingStatus::Paused);
        let json_body = || match &req.body {
            UploadBody::Json(s) => serde_json::from_str::<Value>(s).unwrap(),
            other => panic!("not JSON: {other:?}"),
        };
        match (method, route) {
            ("GET", "") => HttpResult::new(200, self.info()),
            ("POST", "/audio") => {
                let UploadBody::Audio(body) = &req.body else { panic!("not audio") };
                assert_eq!(req.content_type(), Some("application/octet-stream"));
                if body.len() > self.max_body {
                    return HttpResult::new(413, json!({ "error": "too large" }));
                }
                // Stopped: like the server, 409 with its offset.
                if !live {
                    return HttpResult::new(409, json!({ "error": "녹음이 이미 끝났습니다", "offset": self.data.len() }));
                }
                let offset = offset.unwrap();
                let have = self.data.len();
                if offset > have {
                    return HttpResult::new(409, json!({ "error": "gap", "offset": have }));
                }
                // The overlap must match what is stored (a retry of the same bytes); only the tail is appended.
                let overlap = (have - offset).min(body.len());
                assert_eq!(body[..overlap], self.data[offset..offset + overlap]);
                self.data.extend_from_slice(&body[overlap..]);
                HttpResult::new(200, json!({ "offset": self.data.len() }))
            }
            ("POST", "/slides") => {
                for e in json_body().as_array().unwrap() {
                    self.slides.push((e["t"].as_f64().unwrap(), e["slide"].as_u64().unwrap() as u32));
                }
                HttpResult::new(204, Value::Null)
            }
            ("POST", "/pause" | "/resume") => {
                assert_eq!(req.body, UploadBody::None);
                if !live {
                    return HttpResult::new(409, json!({ "error": "not live" }));
                }
                self.status = if route == "/pause" { RecordingStatus::Paused } else { RecordingStatus::Recording };
                HttpResult::new(200, self.info())
            }
            ("POST", "/stop") => {
                assert_eq!(json_body(), json!({ "bytes": self.data.len() }));
                if !live {
                    return HttpResult::new(409, json!({ "error": "already stopped" }));
                }
                self.status = RecordingStatus::Ready;
                HttpResult::new(200, self.info())
            }
            _ => panic!("unexpected route {method} {route}"),
        }
    }
}

/// The uploader, its store and the fake server; every wait is recorded and ends at once.
struct Harness {
    server: FakeServer,
    db: MemoryRecordingDb,
    uploader: LiveUploader,
    waits: Vec<u64>,
    auth_calls: u32,
    events: Vec<UploaderEvent>,
}

impl Harness {
    fn new(max_batch_bytes: Option<u64>) -> Self {
        let mut db = MemoryRecordingDb::default();
        db.create(&init("rec-1"), 0.);
        let mut options = UploaderOptions::new("doc-1", "rec-1");
        if let Some(max) = max_batch_bytes {
            options.max_batch_bytes = max;
        }
        // Jitter factor exactly 1.
        let uploader = LiveUploader::new(options, Box::new(|| 0.5));
        Harness { server: FakeServer::new(), db, uploader, waits: Vec::new(), auth_calls: 0, events: Vec::new() }
    }

    fn store(&mut self) -> MemoryRecordingStore<'_> {
        self.db.open("rec-1", 0.)
    }

    fn load(&mut self) -> LocalRecording {
        self.store().load().unwrap().unwrap()
    }

    fn capture(&mut self, seconds: u64) {
        let mut store = self.store();
        let captured = store.load().unwrap().unwrap().captured;
        for i in 0..seconds {
            store.append_audio(&audio(captured + i * SECOND, SECOND), None).unwrap();
        }
    }

    fn update(&mut self, patch: LocalPatch) {
        self.store().update(&patch).unwrap();
    }

    fn stop_at(&mut self) {
        let captured = self.load().captured;
        self.update(LocalPatch { stop_bytes: Some(Some(captured)), ..LocalPatch::default() });
    }

    fn start(&mut self) -> UploaderAction {
        let mut store = self.db.open("rec-1", 0.);
        let action = self.uploader.next(&mut store);
        self.events.extend(self.uploader.take_events());
        action
    }

    /// Does what the uploader asked for, and gets its next action.
    fn step(&mut self, action: UploaderAction) -> UploaderAction {
        let next = match action {
            UploaderAction::Send(req) => {
                let result = self.server.http(&req);
                let mut store = self.db.open("rec-1", 0.);
                self.uploader.answer(&mut store, result)
            }
            UploaderAction::Wait { ms, .. } => {
                self.waits.push(ms);
                let mut store = self.db.open("rec-1", 0.);
                self.uploader.next(&mut store)
            }
            UploaderAction::WaitForAuth => {
                self.auth_calls += 1;
                let mut store = self.db.open("rec-1", 0.);
                self.uploader.authed(&mut store)
            }
            UploaderAction::End(end) => panic!("already ended: {end:?}"),
        };
        self.events.extend(self.uploader.take_events());
        next
    }

    /// Runs until the uploader ends.
    fn finish(&mut self, mut action: UploaderAction) -> UploaderEnd {
        for _ in 0..10_000 {
            if let UploaderAction::End(end) = action {
                return end;
            }
            action = self.step(action);
        }
        panic!("the uploader did not end")
    }

    /// Runs the requests until the uploader waits (or ends).
    fn settle(&mut self, mut action: UploaderAction) -> UploaderAction {
        while let UploaderAction::Send(_) = action {
            action = self.step(action);
        }
        action
    }

    /// Runs until `done` holds (checked before each action).
    fn until(&mut self, mut action: UploaderAction, mut done: impl FnMut(&mut Self) -> bool) -> UploaderAction {
        for _ in 0..10_000 {
            if done(self) {
                return action;
            }
            action = self.step(action);
        }
        panic!("the condition never held")
    }

    fn audio_posts(&self) -> Vec<String> {
        self.server.log.iter().filter(|l| l.starts_with("POST /audio")).cloned().collect()
    }

    fn statuses(&self) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|e| match e {
                UploaderEvent::Status(s) if s.online => Some("online".to_string()),
                UploaderEvent::Status(s) => Some(format!("offline:{}", s.retry_in_ms.map_or("-".into(), |ms| ms.to_string()))),
                _ => None,
            })
            .collect()
    }
}

fn status_of(end: &UploaderEnd) -> Option<RecordingStatus> {
    match end {
        UploaderEnd::Done(Some(info)) => Some(info.status),
        _ => None,
    }
}

#[test]
fn sends_the_audio_from_the_acknowledged_offset_then_stops() {
    let mut h = Harness::new(None);
    h.capture(5);
    h.stop_at();
    let a = h.start();
    let end = h.finish(a);
    assert_eq!(h.server.data, audio(0, 5 * SECOND));
    assert_eq!(h.server.log, ["POST /audio 0", "POST /stop"]); // the backlog goes in one batch
    assert_eq!(status_of(&end), Some(RecordingStatus::Ready));
    let st = h.load();
    assert_eq!(st.acked, 5 * SECOND);
    assert!(st.stop_acked);
    assert_eq!(h.uploader.requests, 2);
}

#[test]
fn audio_arriving_while_it_runs_is_sent_as_it_comes_in_order() {
    let mut h = Harness::new(None);
    let mut action = h.start();
    assert_eq!(action, UploaderAction::Wait { ms: 1000, wake_on_work: true }, "nothing to send: an idle wait");
    for _ in 0..4 {
        h.capture(1);
        assert!(h.uploader.notify(), "new work ends the idle wait");
        let next = h.step(action);
        action = h.settle(next);
        assert!(matches!(action, UploaderAction::Wait { wake_on_work: true, .. }));
    }
    h.stop_at();
    assert!(h.uploader.notify());
    let end = h.finish(action);
    assert!(matches!(end, UploaderEnd::Done(_)));
    assert_eq!(h.server.data, audio(0, 4 * SECOND));
    let offsets: Vec<u64> = h.audio_posts().iter().map(|l| l.rsplit(' ').next().unwrap().parse().unwrap()).collect();
    assert_eq!(offsets, [0, SECOND, 2 * SECOND, 3 * SECOND]);
    assert_eq!(h.server.log.last().unwrap(), "POST /stop");
}

#[test]
fn a_backoff_is_not_cut_short_by_new_audio_only_by_a_kick() {
    let mut h = Harness::new(None);
    h.capture(1);
    h.server.faults = [Fault::E502].into();
    let a = h.start();
    let a = h.step(a);
    assert_eq!(a, UploaderAction::Wait { ms: 250, wake_on_work: false });
    assert!(!h.uploader.notify(), "audio arrives every second: it would defeat the backoff");
    assert!(h.uploader.kick(), "online again");
    let a = h.step(a);
    assert!(matches!(a, UploaderAction::Send(_)));
    // The notify was remembered: the idle wait after this request is skipped once.
    let a = h.step(a);
    assert!(matches!(a, UploaderAction::Wait { wake_on_work: true, .. }));
    assert_eq!(h.server.data, audio(0, SECOND));
}

#[test]
fn a_lost_answer_is_resent_from_the_same_offset_and_absorbed_as_a_duplicate() {
    let mut h = Harness::new(None);
    h.capture(3);
    h.stop_at();
    h.server.faults = [Fault::Lost].into();
    let a = h.start();
    h.finish(a);
    assert_eq!(h.server.data, audio(0, 3 * SECOND)); // byte-exact, nothing appended twice
    assert_eq!(h.server.log, ["POST /audio 0", "POST /audio 0", "POST /stop"]);
    assert_eq!(h.waits[0], 250); // backed off once
}

#[test]
fn a_409_gap_moves_the_offset_back_to_the_servers_and_resends_the_bytes_kept_here() {
    let mut h = Harness::new(None);
    h.capture(3);
    h.uploader.flush();
    let a = h.start();
    // Wait for the first commit, then the server loses its last second (a torn write after a crash).
    let a = h.until(a, |h| h.load().acked >= 3 * SECOND);
    h.server.data.truncate(2 * SECOND as usize);
    h.capture(1);
    h.stop_at();
    h.uploader.notify();
    h.finish(a);
    assert_eq!(h.server.data, audio(0, 4 * SECOND));
    assert_eq!(h.audio_posts(), ["POST /audio 0".to_string(), format!("POST /audio {}", 3 * SECOND), format!("POST /audio {}", 2 * SECOND)]);
}

#[test]
fn acknowledged_audio_the_server_lost_and_this_device_no_longer_keeps_is_reported_not_skipped() {
    let mut h = Harness::new(None);
    h.capture(62); // more than the 60 s kept after the ack
    h.uploader.flush();
    let a = h.start();
    let a = h.until(a, |h| h.load().acked >= 62 * SECOND);
    h.server.data.clear(); // restored from an old backup
    h.capture(1);
    h.uploader.flush();
    let end = h.finish(a);
    assert_eq!(end, UploaderEnd::Fatal(UploaderFatal::DataLost { at: None }));
    assert_eq!(h.uploader.status().error, Some(UploadError::Fatal(UploaderFatal::DataLost { at: None })));
    assert!(h.uploader.is_closed());
}

#[test]
fn server_errors_and_network_errors_back_off_retry_after_is_honoured_success_resets_it() {
    let mut h = Harness::new(None);
    h.capture(1);
    h.stop_at();
    h.server.retry_after = 3;
    h.server.faults = [Fault::E502, Fault::Network, Fault::E502, Fault::E429].into();
    let a = h.start();
    h.finish(a);
    assert_eq!(h.waits[..4], [250, 500, 1000, 3000]);
    assert_eq!(h.server.data, audio(0, SECOND));
    let statuses = h.statuses();
    assert!(statuses.contains(&"offline:3000".to_string()));
    assert_eq!(statuses.last().unwrap(), "online");
    let errors: Vec<_> = h.events.iter().filter_map(|e| if let UploaderEvent::Status(s) = e { s.error.clone() } else { None }).collect();
    assert_eq!(errors[0], UploadError::Http(HttpError { status: 502, error: None }));
    assert_eq!(errors[1], UploadError::CannotConnect);
    assert!(errors.contains(&UploadError::Http(HttpError { status: 429, error: Some("busy".into()) })));
}

#[test]
fn a_401_waits_for_the_login_then_continues_where_it_was() {
    let mut h = Harness::new(None);
    h.capture(2);
    h.stop_at();
    h.server.faults = [Fault::E401].into();
    let a = h.start();
    let a = h.step(a);
    assert_eq!(a, UploaderAction::WaitForAuth);
    assert!(h.uploader.status().auth_required);
    assert!(h.server.data.is_empty()); // nothing sent meanwhile
    h.finish(a);
    assert_eq!(h.auth_calls, 1);
    assert!(!h.uploader.status().auth_required);
    assert_eq!(h.server.data, audio(0, 2 * SECOND));
}

#[test]
fn pause_goes_after_the_audio_before_it_resume_goes_before_the_audio_after_it() {
    let mut h = Harness::new(None);
    h.capture(2);
    h.update(LocalPatch { want_paused: Some(true), ..LocalPatch::default() });
    let a = h.start();
    let a = h.until(a, |h| h.server.status == RecordingStatus::Paused);
    assert_eq!(h.server.log, ["POST /audio 0", "POST /pause"]);
    assert!(h.load().server_paused);
    assert!(matches!(a, UploaderAction::Wait { wake_on_work: true, .. }), "paused: idle");
    h.update(LocalPatch { want_paused: Some(false), ..LocalPatch::default() });
    h.capture(1);
    h.stop_at();
    assert!(h.uploader.notify());
    h.finish(a);
    let resumed = format!("POST /audio {}", 2 * SECOND);
    assert_eq!(h.server.log, ["POST /audio 0", "POST /pause", "POST /resume", resumed.as_str(), "POST /stop"]);
    assert!(h.events.iter().any(|e| matches!(e, UploaderEvent::Info(i) if i.status == RecordingStatus::Paused)));
}

#[test]
fn slide_view_events_go_in_batches_of_200_alternating_with_a_long_audio_backlog_each_exactly_once() {
    let mut h = Harness::new(Some(4 * SECOND));
    h.capture(12);
    {
        let mut store = h.store();
        for i in 0..450u32 {
            store.add_event(SlideViewEvent { t: f64::from(i) / 10., slide: 1 + (i % 7) }).unwrap();
        }
    }
    h.stop_at();
    let a = h.start();
    h.finish(a);
    assert_eq!(h.server.slides.len(), 450);
    assert_eq!(h.server.slides[449], (44.9, 1 + (449 % 7)));
    let kinds: Vec<&str> = h
        .server
        .log
        .iter()
        .map(|l| if l.starts_with("POST /slides") { "S" } else if l.starts_with("POST /audio") { "A" } else { l.as_str() })
        .collect();
    assert_eq!(kinds, ["A", "S", "A", "S", "A", "S", "POST /stop"]);
    assert_eq!(h.server.data, audio(0, 12 * SECOND));
}

#[test]
fn a_recording_deleted_on_the_server_stops_the_uploader() {
    let mut h = Harness::new(None);
    h.capture(2);
    h.server.deleted = true;
    h.uploader.flush();
    let a = h.start();
    assert_eq!(h.finish(a), UploaderEnd::Fatal(UploaderFatal::Gone));
}

#[test]
fn a_recording_stopped_elsewhere_409_with_our_own_offset_then_get_says_it_is_not_live() {
    let mut h = Harness::new(None);
    h.capture(2);
    h.server.status = RecordingStatus::Ready;
    h.uploader.flush();
    let a = h.start();
    assert_eq!(h.finish(a), UploaderEnd::Fatal(UploaderFatal::NotLive));
    assert_eq!(h.server.log, ["POST /audio 0", "GET"]);
    assert!(h.events.iter().any(|e| matches!(e, UploaderEvent::Info(i) if i.status == RecordingStatus::Ready)));
}

#[test]
fn a_pause_refused_while_the_server_still_records_asks_then_backs_off_no_tight_loop() {
    let mut h = Harness::new(None);
    h.update(LocalPatch { want_paused: Some(true), ..LocalPatch::default() });
    h.server.stubborn_pause = true;
    let a = h.start();
    let a = h.until(a, |h| h.server.pauses >= 6);
    h.uploader.close();
    assert_eq!(h.finish(a), UploaderEnd::Closed);
    assert!(h.waits.iter().any(|&ms| ms >= 250), "backed off");
    assert!(h.server.log.iter().filter(|l| *l == "GET").count() as u32 <= h.server.pauses);
    let out_of_sync = h.events.iter().any(|e| matches!(e, UploaderEvent::Status(s) if s.error == Some(UploadError::OutOfSync)));
    assert!(out_of_sync);
}

#[test]
fn a_stop_answered_409_still_finishes() {
    let mut h = Harness::new(None);
    h.capture(1);
    h.stop_at();
    let a = h.start();
    h.finish(a);
    // A second uploader for the same local state after a restart before stopAcked was stored: nothing left.
    h.update(LocalPatch { stop_acked: Some(false), ..LocalPatch::default() });
    h.uploader = LiveUploader::new(UploaderOptions::new("doc-1", "rec-1"), Box::new(|| 0.5));
    let a = h.start();
    assert_eq!(h.finish(a), UploaderEnd::Done(None));
    assert!(h.load().stop_acked);
    // And a third finds it acknowledged: nothing to do.
    h.uploader = LiveUploader::new(UploaderOptions::new("doc-1", "rec-1"), Box::new(|| 0.5));
    assert_eq!(h.start(), UploaderAction::End(UploaderEnd::AlreadyDone));
}

#[test]
fn a_413_halves_the_batch_size_and_goes_on() {
    let mut h = Harness::new(None);
    h.capture(8);
    h.stop_at();
    h.server.max_body = 3 * SECOND as usize;
    let a = h.start();
    h.finish(a);
    assert_eq!(h.server.data, audio(0, 8 * SECOND));
    assert!(h.waits.is_empty(), "no backoff");
}

#[test]
fn slide_view_events_refused_for_good_are_dropped_and_reported_the_stop_behind_them_still_goes_out() {
    let mut h = Harness::new(None);
    h.server.strict_slides = true;
    h.capture(2);
    {
        let mut store = h.store();
        store.add_event(SlideViewEvent { t: 0., slide: 999 }).unwrap();
        store.add_event(SlideViewEvent { t: 1., slide: 998 }).unwrap();
    }
    h.stop_at();
    let a = h.start();
    let end = h.finish(a);
    let refused: Vec<_> = h
        .events
        .iter()
        .filter_map(|e| match e {
            UploaderEvent::EventsRefused { count, detail } => Some((*count, detail.text())),
            _ => None,
        })
        .collect();
    assert_eq!(refused, [(2, "HTTP 400: 잘못된 슬라이드 이벤트입니다".to_string())]);
    assert_eq!(h.server.log.iter().filter(|l| l.starts_with("POST /slides")).count(), 1, "not retried");
    assert_eq!(h.server.status, RecordingStatus::Ready);
    assert!(matches!(end, UploaderEnd::Done(Some(_))));
    assert!(h.store().pending_events(10).unwrap().is_empty());
    assert!(!h.waits.iter().any(|&ms| ms >= 250), "no backoff");
}

#[test]
fn close_ends_the_loop_and_keeps_the_local_state_for_a_later_uploader() {
    let mut h = Harness::new(None);
    h.capture(1);
    let a = h.start();
    let a = h.step(a); // the audio
    assert!(matches!(a, UploaderAction::Wait { .. }));
    assert!(h.uploader.close(), "closing ends the wait");
    assert_eq!(h.finish(a), UploaderEnd::Closed);
    assert!(!h.load().stop_acked);
    assert!(h.uploader.is_closed());
}

#[test]
fn requests_carry_the_path_the_type_and_a_timeout_growing_with_the_body() {
    let mut h = Harness::new(None);
    h.capture(2);
    h.uploader.flush();
    let UploaderAction::Send(req) = h.start() else { panic!("expected a request") };
    assert_eq!(req.method, Method::Post);
    assert_eq!(req.path, "/api/docs/doc-1/recordings/rec-1/audio?offset=0");
    assert_eq!(req.content_type(), Some("application/octet-stream"));
    assert_eq!(req.timeout_ms, 10_000 + (2 * SECOND).div_ceil(64));
    let mut db = MemoryRecordingDb::default();
    db.create(&LocalRecordingInit::new("r 1", "강의 1/2", "x", true), 0.);
    let mut up = LiveUploader::new(UploaderOptions::new("강의 1/2", "r 1"), Box::new(|| 0.5));
    let mut store = db.open("r 1", 0.);
    store.update(&LocalPatch { stop_bytes: Some(Some(0)), ..LocalPatch::default() }).unwrap();
    let UploaderAction::Send(req) = up.next(&mut store) else { panic!("expected the stop") };
    assert_eq!(req.path, "/api/docs/%EA%B0%95%EC%9D%98%201%2F2/recordings/r%201/stop");
    assert_eq!(req.body, UploadBody::Json(r#"{"bytes":0}"#.into()));
    assert_eq!(req.timeout_ms, 10_000 + 1);
}
