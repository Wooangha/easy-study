//! Recording events (web/tests/recording-events.test.ts; DESIGN §22): the SSE client's manual reconnect and ping
//! watchdog, segment de-duplication, the reducer that applies events, and the feed that shows one recording. The
//! client is a state machine here: a fake clock runs the timers it asks for and fake streams stand for the
//! connections it opens.

use es_core::recording::events::{
    ConnectionState, EventsClient, EventsEffect, EventsOptions, EventsTimer, FeedState, PING_INTERVAL_MS, WATCHDOG_MS,
    apply_recording_event, last_segment_id, parse_recording_event, segment_id_of,
};
use es_core::recording::feeds::{ALIGN_QUIET_MS, ALIGN_TIMEOUT_MS, Feed, FeedEffect, FeedTimer, Feeds, LINGER_MS};
use es_core::types::{
    AlignmentKind, RecordingEvent, RecordingInfo, RecordingLanguage, RecordingSource, RecordingStatus, RecordingTranscript, SlideUpdate,
    TranscriptSegment, TranscriptStatus,
};
use serde_json::json;

fn seg(id: u64, start: f64, slide: Option<u32>) -> TranscriptSegment {
    TranscriptSegment { id, start, end: start + 2., text: format!("s{id}"), slide }
}

fn info() -> RecordingInfo {
    RecordingInfo {
        id: "rec-1".into(),
        doc_id: "doc-1".into(),
        title: "녹음".into(),
        source: RecordingSource::Live,
        status: RecordingStatus::Recording,
        language: RecordingLanguage::Ko,
        detected_language: None,
        model: "m".into(),
        live_transcribe: true,
        created_at: "2026-09-27T00:00:00Z".into(),
        duration_sec: 10.,
        transcript_status: TranscriptStatus::Running,
        transcribed_sec: 4.,
        alignment: AlignmentKind::Timeline,
        has_manual_markers: false,
        error: None,
        playback: None,
    }
}

/// A stream the client asked for.
struct Source {
    conn: u64,
    url: String,
    closed: bool,
}

/// The client with a fake clock (FakeTimers) and fake streams (FakeEventSource).
struct Harness {
    client: EventsClient,
    now: u64,
    /// id → (timer, due), in the order they were set.
    timers: Vec<(u64, EventsTimer, u64)>,
    sources: Vec<Source>,
    events: Vec<RecordingEvent>,
    closed_by_server: Vec<u64>,
    states: Vec<ConnectionState>,
}

impl Harness {
    fn new(since: Option<u64>) -> Self {
        let client = EventsClient::new(EventsOptions { since, ..EventsOptions::default() }, Box::new(|| 0.5));
        Harness { client, now: 0, timers: Vec::new(), sources: Vec::new(), events: Vec::new(), closed_by_server: Vec::new(), states: Vec::new() }
    }

    /// Does what the client asked for.
    fn effects(&mut self) {
        for effect in self.client.take_effects() {
            match effect {
                EventsEffect::Open { conn, since } => {
                    let url = match since {
                        Some(s) => format!("/events?since={s}"),
                        None => "/events".into(),
                    };
                    self.sources.push(Source { conn, url, closed: false });
                }
                EventsEffect::Close { conn } => self.sources.iter_mut().filter(|s| s.conn == conn).for_each(|s| s.closed = true),
                EventsEffect::SetTimer { timer, id, ms } => {
                    self.timers.retain(|t| t.1 != timer);
                    self.timers.push((id, timer, self.now + ms));
                }
                EventsEffect::CancelTimer { timer } => self.timers.retain(|t| t.1 != timer),
                EventsEffect::State(s) => self.states.push(s),
                EventsEffect::ClosedByServer => self.closed_by_server.push(self.now),
            }
        }
    }

    fn start(&mut self) {
        self.client.start();
        self.effects();
    }

    fn stop(&mut self) {
        self.client.stop();
        self.effects();
    }

    fn reconnect_now(&mut self) {
        self.client.reconnect_now();
        self.effects();
    }

    /// Runs every timer due within `ms`, in time order.
    fn advance(&mut self, ms: u64) {
        let end = self.now + ms;
        loop {
            let mut due: Option<(u64, EventsTimer, u64)> = None;
            for &t in &self.timers {
                if t.2 <= end && due.is_none_or(|d| t.2 < d.2) {
                    due = Some(t);
                }
            }
            let Some((id, timer, at)) = due else { break };
            self.timers.retain(|t| t.0 != id);
            self.now = at;
            self.client.timer_fired(timer, id);
            self.effects();
        }
        self.now = end;
    }

    fn last(&self) -> u64 {
        self.sources.last().unwrap().conn
    }

    fn url(&self) -> &str {
        &self.sources.last().unwrap().url
    }

    fn open(&mut self, conn: u64) {
        self.client.opened(conn);
        self.effects();
    }

    /// A frame of stream `conn`: parsed as the app does, then delivered if the client says so.
    fn emit(&mut self, conn: u64, name: &str, data: serde_json::Value) {
        let event = parse_recording_event(name, &data.to_string());
        let deliver = self.client.frame(conn, event.as_ref().and_then(segment_id_of));
        self.effects();
        if let (true, Some(event)) = (deliver, event) {
            self.events.push(event);
        }
    }

    /// A non-200 answer (502, 401): closed for good.
    fn fail_closed(&mut self, conn: u64) {
        self.client.error(conn, true);
        self.effects();
    }

    /// A network error: the connection retries by itself.
    fn fail_retrying(&mut self, conn: u64) {
        self.client.error(conn, false);
        self.effects();
    }
}

fn segment_frame(s: &TranscriptSegment) -> serde_json::Value {
    json!({ "type": "segment", "segment": s })
}

fn kind(e: &RecordingEvent) -> &'static str {
    match e {
        RecordingEvent::Status { .. } => "status",
        RecordingEvent::Segment { .. } => "segment",
        RecordingEvent::Realigned { .. } => "realigned",
        RecordingEvent::Ping => "ping",
    }
}

#[test]
fn delivers_events_and_skips_segments_it_already_has() {
    let mut t = Harness::new(None);
    t.start();
    assert_eq!(t.url(), "/events");
    let c = t.last();
    t.open(c);
    t.emit(c, "status", json!({ "type": "status", "recording": info() }));
    t.emit(c, "segment", segment_frame(&seg(1, 0., Some(1))));
    t.emit(c, "segment", segment_frame(&seg(2, 3., Some(1))));
    t.emit(c, "segment", segment_frame(&seg(2, 3., Some(1)))); // replayed after a retry
    t.emit(c, "ping", json!({ "type": "ping" }));
    assert_eq!(t.events.iter().map(kind).collect::<Vec<_>>(), ["status", "segment", "segment", "ping"]);
    assert_eq!(t.client.last_segment_id, Some(2));
    assert_eq!(t.client.stats.duplicates, 1);
    assert_eq!(t.client.connection(), ConnectionState::Open);
    assert_eq!(t.states, [ConnectionState::Connecting, ConnectionState::Open]);
}

#[test]
fn a_stream_closed_by_the_server_is_reopened_by_hand_with_since_backing_off() {
    let mut t = Harness::new(None);
    t.start();
    let c = t.last();
    t.open(c);
    t.emit(c, "segment", segment_frame(&seg(7, 0., Some(1))));
    t.fail_closed(c);
    assert_eq!(t.closed_by_server, [0]); // e.g. check whether the login ended
    assert_eq!(t.sources.len(), 1);
    t.advance(999);
    assert_eq!(t.sources.len(), 1);
    t.advance(1);
    assert_eq!(t.sources.len(), 2);
    assert_eq!(t.url(), "/events?since=7");
    let c = t.last();
    t.fail_closed(c); // still down
    t.advance(2000);
    assert_eq!(t.sources.len(), 3);
    let c = t.last();
    t.fail_closed(c);
    t.advance(3999);
    assert_eq!(t.sources.len(), 3);
    t.advance(1);
    assert_eq!(t.sources.len(), 4);
    // Back: the next failure starts from 1 s again.
    let c = t.last();
    t.open(c);
    t.fail_closed(c);
    t.advance(1000);
    assert_eq!(t.sources.len(), 5);
    assert_eq!(t.client.stats.closed_by_server, 4);
}

#[test]
fn a_network_error_is_left_to_the_connections_own_retry() {
    let mut t = Harness::new(None);
    t.start();
    let c = t.last();
    t.open(c);
    t.fail_retrying(c);
    assert_eq!(t.client.connection(), ConnectionState::Retrying);
    t.advance(5000);
    assert_eq!(t.sources.len(), 1);
    assert!(t.closed_by_server.is_empty());
    t.open(c);
    assert_eq!(t.client.connection(), ConnectionState::Open);
}

#[test]
fn watchdog_silence_for_two_and_a_half_pings_reopens_the_stream_pings_keep_it_alive() {
    assert_eq!(WATCHDOG_MS * 2, 5 * PING_INTERVAL_MS);
    let mut t = Harness::new(Some(3));
    t.start();
    assert_eq!(t.url(), "/events?since=3");
    let c = t.last();
    t.open(c);
    for _ in 0..5 {
        t.advance(PING_INTERVAL_MS);
        t.emit(c, "ping", json!({ "type": "ping" }));
    }
    assert_eq!(t.sources.len(), 1);
    t.advance(WATCHDOG_MS - 1);
    assert_eq!(t.sources.len(), 1);
    t.advance(1); // half-open: nothing arrives any more
    assert_eq!(t.sources.len(), 2);
    assert!(t.sources[0].closed);
    assert_eq!(t.url(), "/events?since=3");
    assert_eq!(t.client.stats.watchdog_fires, 1);
}

#[test]
fn the_watchdog_also_covers_a_stream_that_never_opens() {
    let mut t = Harness::new(None);
    t.start();
    t.advance(WATCHDOG_MS);
    assert_eq!(t.sources.len(), 2);
}

#[test]
fn a_malformed_frame_still_proves_the_stream_alive() {
    let mut t = Harness::new(None);
    t.start();
    let c = t.last();
    t.open(c);
    t.advance(WATCHDOG_MS - 1);
    t.emit(c, "segment", json!({ "id": "x" }));
    t.advance(WATCHDOG_MS - 1);
    assert_eq!(t.sources.len(), 1);
    assert!(t.events.is_empty());
}

#[test]
fn events_of_a_replaced_stream_are_ignored_stop_closes_it_and_cancels_every_timer() {
    let mut t = Harness::new(None);
    t.start();
    let first = t.last();
    t.open(first);
    t.advance(WATCHDOG_MS); // reconnect
    t.emit(first, "segment", segment_frame(&seg(1, 0., Some(1))));
    assert!(t.events.is_empty());
    t.stop();
    assert!(t.sources.last().unwrap().closed);
    assert!(t.timers.is_empty());
    assert_eq!(t.client.connection(), ConnectionState::Stopped);
    t.advance(60_000);
    assert_eq!(t.sources.len(), 2);
}

#[test]
fn reconnect_now_skips_the_wait() {
    let mut t = Harness::new(None);
    t.start();
    let c = t.last();
    t.fail_closed(c);
    t.reconnect_now();
    assert_eq!(t.sources.len(), 2);
    t.advance(20_000);
    // The pending retry was cancelled: only the watchdog of the new stream runs.
    assert_eq!(t.sources.len(), 2);
}

#[test]
fn a_timer_replaced_or_cancelled_is_ignored_when_it_fires_anyway() {
    let mut t = Harness::new(None);
    t.start();
    let stale = t.timers[0];
    let c = t.last();
    t.open(c); // pets: a new watchdog
    t.client.timer_fired(stale.1, stale.0);
    t.effects();
    assert_eq!(t.sources.len(), 1);
}

// ---------------------------------------------------------------------------

#[test]
fn parse_the_event_object_with_its_type_or_the_bare_payload() {
    let s1 = seg(1, 0., Some(1));
    assert_eq!(
        parse_recording_event("segment", &json!({ "type": "segment", "segment": s1 }).to_string()),
        Some(RecordingEvent::Segment { segment: s1 })
    );
    let s2 = seg(2, 1., None);
    assert_eq!(parse_recording_event("segment", &serde_json::to_string(&s2).unwrap()), Some(RecordingEvent::Segment { segment: s2 }));
    let status = parse_recording_event("status", &serde_json::to_string(&info()).unwrap());
    assert!(matches!(status, Some(RecordingEvent::Status { .. })));
    assert_eq!(
        parse_recording_event("realigned", &json!([{ "id": 1, "slide": 4 }, { "bad": true }]).to_string()),
        Some(RecordingEvent::Realigned { segments: vec![SlideUpdate { id: 1, slide: Some(4) }] })
    );
    assert_eq!(parse_recording_event("ping", ""), Some(RecordingEvent::Ping));
    assert_eq!(parse_recording_event("message", &json!({ "type": "ping" }).to_string()), Some(RecordingEvent::Ping));
    assert_eq!(
        parse_recording_event("message", &json!({ "type": "realigned", "segments": [{ "id": 3, "slide": null }] }).to_string()),
        Some(RecordingEvent::Realigned { segments: vec![SlideUpdate { id: 3, slide: None }] })
    );
}

#[test]
fn malformed_data_is_dropped() {
    assert_eq!(parse_recording_event("segment", "{not json"), None);
    assert_eq!(parse_recording_event("segment", &json!({ "id": "x" }).to_string()), None);
    assert_eq!(parse_recording_event("status", "{}"), None);
    assert_eq!(parse_recording_event("whatever", "{}"), None);
    assert_eq!(parse_recording_event("realigned", "{}"), None);
}

#[test]
fn segments_are_kept_in_time_order_with_unique_ids() {
    let mut s = FeedState::default();
    for e in [seg(1, 0., Some(1)), seg(3, 10., Some(1)), seg(2, 5., Some(1))] {
        assert!(apply_recording_event(&mut s, &RecordingEvent::Segment { segment: e }));
    }
    let mut fixed = seg(3, 10., Some(2));
    fixed.text = "fixed".into();
    apply_recording_event(&mut s, &RecordingEvent::Segment { segment: fixed }); // replaced
    assert_eq!(s.segments.iter().map(|x| x.id).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(s.segments[2].text, "fixed");
    assert_eq!(last_segment_id(&s.segments), Some(3));
    assert_eq!(last_segment_id(&[]), None);
}

#[test]
fn realigned_changes_only_the_slides_it_names_unchanged_is_no_change() {
    let mut s = FeedState { info: None, segments: vec![seg(1, 0., Some(1)), seg(2, 5., Some(1)), seg(3, 9., Some(2))] };
    let before = s.clone();
    let same = RecordingEvent::Realigned { segments: vec![SlideUpdate { id: 1, slide: Some(1) }, SlideUpdate { id: 99, slide: Some(3) }] };
    assert!(!apply_recording_event(&mut s, &same));
    assert_eq!(s, before);
    let moved = RecordingEvent::Realigned { segments: vec![SlideUpdate { id: 2, slide: Some(2) }, SlideUpdate { id: 3, slide: None }] };
    assert!(apply_recording_event(&mut s, &moved));
    assert_eq!(s.segments.iter().map(|x| x.slide).collect::<Vec<_>>(), [Some(1), Some(2), None]);
    assert!(!apply_recording_event(&mut s, &RecordingEvent::Ping));
    assert!(!apply_recording_event(&mut s, &RecordingEvent::Realigned { segments: vec![] }));
}

#[test]
fn status_replaces_the_info() {
    let mut s = FeedState::default();
    let recording = RecordingInfo { status: RecordingStatus::Paused, ..info() };
    assert!(apply_recording_event(&mut s, &RecordingEvent::Status { recording: Box::new(recording) }));
    assert_eq!(s.info.unwrap().status, RecordingStatus::Paused);
}

// ---------------------------------------------------------------------------
// The live view of one recording (feeds.ts)
// ---------------------------------------------------------------------------

fn transcript(segments: Vec<TranscriptSegment>) -> RecordingTranscript {
    RecordingTranscript { recording_id: "rec-1".into(), segments, markers: None }
}

#[test]
fn a_feed_loads_once_then_streams_while_watched_and_lingers_after_the_last_viewer() {
    let mut feed = Feed::new("doc-1", "rec-1", Some(info()), false);
    feed.watch();
    assert_eq!(feed.take_effects(), [FeedEffect::CancelTimer(FeedTimer::Linger), FeedEffect::Load]);
    feed.watch(); // a second view: no second load
    assert_eq!(feed.take_effects(), [FeedEffect::CancelTimer(FeedTimer::Linger)]);
    feed.loaded(&transcript(vec![seg(5, 9., Some(1)), seg(4, 3., Some(1))]));
    assert_eq!(feed.snapshot().segments.iter().map(|s| s.id).collect::<Vec<_>>(), [4, 5]);
    assert_eq!(feed.take_effects(), [FeedEffect::StartStream { since: Some(5) }]);
    feed.unwatch();
    assert!(feed.take_effects().is_empty(), "another view still shows it");
    feed.unwatch();
    assert_eq!(
        feed.take_effects(),
        [FeedEffect::CancelTimer(FeedTimer::Linger), FeedEffect::SetTimer { timer: FeedTimer::Linger, ms: LINGER_MS }]
    );
    feed.timer_fired(FeedTimer::Linger);
    let effects = feed.take_effects();
    assert!(effects.contains(&FeedEffect::StopStream));
    assert_eq!(effects.last(), Some(&FeedEffect::Dispose));
}

#[test]
fn a_fresh_recording_has_nothing_to_load_a_failed_load_shows_no_error_while_it_runs() {
    let mut fresh = Feed::new("doc-1", "rec-1", Some(info()), true);
    fresh.watch();
    assert_eq!(fresh.take_effects(), [FeedEffect::CancelTimer(FeedTimer::Linger), FeedEffect::StartStream { since: None }]);
    let mut running = Feed::new("doc-1", "rec-1", Some(info()), false);
    running.watch();
    running.load_failed("HTTP 409".into());
    assert_eq!(running.snapshot().error, None);
    assert!(running.snapshot().loaded);
    let done = RecordingInfo { status: RecordingStatus::Ready, transcript_status: TranscriptStatus::Ready, ..info() };
    let mut ready = Feed::new("doc-1", "rec-1", Some(done), false);
    ready.watch();
    ready.load_failed("HTTP 500".into());
    assert_eq!(ready.snapshot().error.as_deref(), Some("HTTP 500"));
    ready.take_effects();
    ready.reload();
    assert_eq!(ready.take_effects(), [FeedEffect::Load]);
}

#[test]
fn an_ai_alignment_runs_until_a_new_error_a_quiet_spell_after_llm_labels_or_a_timeout() {
    let mut feed = Feed::new("doc-1", "rec-1", Some(info()), true);
    feed.watch();
    feed.event(&RecordingEvent::Segment { segment: seg(1, 0., Some(1)) });
    feed.take_effects();
    feed.start_aligning();
    assert!(feed.snapshot().aligning);
    assert!(feed.take_effects().contains(&FeedEffect::SetTimer { timer: FeedTimer::AlignTimeout, ms: ALIGN_TIMEOUT_MS }));
    // Labels arrive: the quiet timer restarts.
    assert!(feed.event(&RecordingEvent::Realigned { segments: vec![SlideUpdate { id: 1, slide: Some(2) }] }));
    assert!(feed.take_effects().contains(&FeedEffect::SetTimer { timer: FeedTimer::AlignQuiet, ms: ALIGN_QUIET_MS }));
    let llm = RecordingInfo { alignment: AlignmentKind::Llm, ..info() };
    feed.event(&RecordingEvent::Status { recording: Box::new(llm) });
    assert!(feed.take_effects().contains(&FeedEffect::SetTimer { timer: FeedTimer::AlignQuiet, ms: ALIGN_QUIET_MS }));
    feed.timer_fired(FeedTimer::AlignQuiet);
    assert!(!feed.snapshot().aligning);
    // A new error ends it at once.
    feed.start_aligning();
    let failed = RecordingInfo { error: Some("LLM 실패".into()), ..info() };
    feed.event(&RecordingEvent::Status { recording: Box::new(failed) });
    assert!(!feed.snapshot().aligning);
}

#[test]
fn the_feeds_of_a_lecture_reload_when_shown_and_go_away_otherwise() {
    let mut feeds = Feeds::default();
    feeds.feed("doc-1", "rec-1", None, true).watch();
    feeds.feed("doc-1", "rec-2", Some(&info()), true);
    assert!(feeds.peek("doc-1", "rec-1").unwrap().snapshot().info.is_none());
    feeds.feed("doc-1", "rec-1", Some(&info()), false);
    assert_eq!(feeds.peek("doc-1", "rec-1").unwrap().snapshot().info.as_ref().map(|i| i.id.as_str()), Some("rec-1"));
    let renamed = RecordingInfo { title: "새 이름".into(), ..info() };
    feeds.update_info(&renamed);
    assert_eq!(feeds.peek("doc-1", "rec-1").unwrap().snapshot().info.as_ref().unwrap().title, "새 이름");
    for f in feeds.iter_mut() {
        f.take_effects();
    }
    feeds.reload_doc("doc-1");
    assert_eq!(feeds.peek_mut("doc-1", "rec-1").unwrap().take_effects(), [FeedEffect::Load]);
    assert_eq!(feeds.peek_mut("doc-1", "rec-2").unwrap().take_effects().last(), Some(&FeedEffect::Dispose));
    assert!(feeds.remove("doc-1", "rec-2").is_some());
    assert!(feeds.peek("doc-1", "rec-2").is_none());
}
