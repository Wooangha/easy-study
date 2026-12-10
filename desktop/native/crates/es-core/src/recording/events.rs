//! Downstream of a recording (web/src/lib/recording/events.ts; DESIGN §22): GET …/recordings/:rid/events is SSE with
//! `status`, `segment` (id: = the segment id), `realigned` and `ping` (a real event every 10 s). Two things the protocol
//! spike found mandatory:
//! - manual reconnect: a stream the server ended or refused (502 while a proxy's server restarts, 401 after the login
//!   ended) is reopened by hand, with a backoff;
//! - a watchdog: a half-open stream (sleep, NAT, a dead backend behind a proxy) stays silent forever; no event for 2.5
//!   pings → close and reconnect with ?since=<last segment id>.
//!
//! Plus the reducer that applies events to what the client holds. The client is a state machine: the app opens and
//! closes the streams and runs the timers it asks for (EventsEffect), and tells it what happened. The annotation
//! stream (DESIGN §25) uses the same client with its own events.

use std::collections::HashMap;

use serde_json::Value;

use super::uploader::{jitter, next_backoff};
use crate::types::{RecordingEvent, RecordingInfo, SlideUpdate, TranscriptSegment};

/// The server's ping interval (DESIGN §22) and the watchdog: 2.5 pings without any event.
pub const PING_INTERVAL_MS: u64 = 10_000;
pub const WATCHDOG_MS: u64 = 25_000;
pub const RECONNECT_MIN_MS: u64 = 1000;
pub const RECONNECT_MAX_MS: u64 = 15_000;

/// The event names of a recording stream (the annotation stream has its own).
pub const RECORDING_EVENT_NAMES: [&str; 5] = ["status", "segment", "realigned", "ping", "message"];

/// The state of a subscription (ConnectionState).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConnectionState {
    Connecting,
    Open,
    Retrying,
    Stopped,
}

fn is_number(v: Option<&Value>) -> bool {
    v.is_some_and(Value::is_number)
}

/// A JSON number that is a whole number ≥ 0 (written 3 or 3.0).
pub(crate) fn whole(v: &Value) -> Option<u64> {
    if let Some(u) = v.as_u64() {
        return Some(u);
    }
    let f = v.as_f64()?;
    (f >= 0. && f.fract() == 0. && f < 18_446_744_073_709_551_616.).then_some(f as u64)
}

fn slide_of(v: &Value) -> Option<Option<u32>> {
    match v.get("slide")? {
        Value::Null => Some(None),
        n => Some(Some(u32::try_from(whole(n)?).ok()?)),
    }
}

/// isSegment, as the wire type: `id`, `start`, `end` numbers, `text` a string, `slide` null or a number. (An id or a
/// slide that is not a whole number, which the server never writes, drops the segment here; the web client kept it.)
fn segment_of(v: &Value) -> Option<TranscriptSegment> {
    if !(is_number(v.get("id")) && is_number(v.get("start")) && is_number(v.get("end"))) {
        return None;
    }
    Some(TranscriptSegment {
        id: whole(v.get("id")?)?,
        start: v.get("start")?.as_f64()?,
        end: v.get("end")?.as_f64()?,
        text: v.get("text")?.as_str()?.to_string(),
        slide: slide_of(v)?,
    })
}

/// isInfo (a string `id`, `status` and `docId`), read as the wire type (a RecordingInfo missing other fields, which the
/// web client passed on, is dropped here).
fn info_of(v: &Value) -> Option<RecordingInfo> {
    let s = |k: &str| v.get(k).is_some_and(Value::is_string);
    if !(s("id") && s("status") && s("docId")) {
        return None;
    }
    serde_json::from_value(v.clone()).ok()
}

/// isSlideUpdate.
fn slide_update_of(v: &Value) -> Option<SlideUpdate> {
    Some(SlideUpdate { id: whole(v.get("id")?)?, slide: slide_of(v)? })
}

/// A frame of the stream as a RecordingEvent (parseRecordingEvent). The data is the event object with its `type` (the
/// repo's SSE convention); the bare payload (a segment, a RecordingInfo, the realigned list) is accepted too, typed by
/// the frame's event name. None when malformed.
pub fn parse_recording_event(event_name: &str, data: &str) -> Option<RecordingEvent> {
    let v: Value = if data.is_empty() { Value::Object(Default::default()) } else { serde_json::from_str(data).ok()? };
    let kind = match v.get("type") {
        Some(Value::String(t)) => t.as_str(),
        _ => event_name,
    };
    match kind {
        "ping" => Some(RecordingEvent::Ping),
        "segment" => {
            let seg = if v.is_object() && v.get("segment").is_some() { &v["segment"] } else { &v };
            segment_of(seg).map(|segment| RecordingEvent::Segment { segment })
        }
        "status" => {
            let rec = if v.is_object() && v.get("recording").is_some() { &v["recording"] } else { &v };
            info_of(rec).map(|recording| RecordingEvent::Status { recording: Box::new(recording) })
        }
        "realigned" => {
            let list = if v.is_array() { Some(&v) } else { v.get("segments") };
            let list = list?.as_array()?;
            Some(RecordingEvent::Realigned { segments: list.iter().filter_map(slide_update_of).collect() })
        }
        _ => None,
    }
}

/// The segment id of an event (the de-duplication key and the resume point).
pub fn segment_id_of(event: &RecordingEvent) -> Option<u64> {
    match event {
        RecordingEvent::Segment { segment } => Some(segment.id),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// The subscription: manual reconnect, the watchdog, de-duplicated segments (RecordingEventsClient)
// ---------------------------------------------------------------------------

/// The client's two timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventsTimer {
    /// No event for watchdog_ms: the stream is half-open.
    Watchdog,
    /// The wait before reopening a stream the server ended.
    Retry,
}

/// What the app does for the client, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventsEffect {
    /// Open stream `conn`, resuming after segment `since` (the URL's ?since=; none: from the start).
    Open { conn: u64, since: Option<u64> },
    /// Close stream `conn` (its frames and errors no longer count).
    Close { conn: u64 },
    /// Call `timer_fired(timer, id)` in `ms`; it replaces that timer's earlier one.
    SetTimer { timer: EventsTimer, id: u64, ms: u64 },
    CancelTimer { timer: EventsTimer },
    /// The subscription's state changed (onState).
    State(ConnectionState),
    /// The server ended or refused the stream (onClosedByServer): e.g. check whether the login ended.
    ClosedByServer,
}

/// Diagnostics (the web client's stats).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventsStats {
    pub opens: u32,
    pub closed_by_server: u32,
    pub watchdog_fires: u32,
    pub reconnects: u32,
    pub duplicates: u32,
}

/// The client's settings (EventsClientOptions without the callbacks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventsOptions {
    /// The segment id to resume after (segments already held).
    pub since: Option<u64>,
    pub watchdog_ms: u64,
    pub reconnect_min_ms: u64,
    pub reconnect_max_ms: u64,
}

impl Default for EventsOptions {
    fn default() -> Self {
        EventsOptions { since: None, watchdog_ms: WATCHDOG_MS, reconnect_min_ms: RECONNECT_MIN_MS, reconnect_max_ms: RECONNECT_MAX_MS }
    }
}

/// One SSE subscription with manual reconnect, a watchdog and de-duplicated segments (RecordingEventsClient).
pub struct EventsClient {
    o: EventsOptions,
    random: Box<dyn FnMut() -> f64 + Send>,
    /// The stream open now.
    conn: Option<u64>,
    next_id: u64,
    timers: HashMap<EventsTimer, u64>,
    backoff: u64,
    stopped: bool,
    state: ConnectionState,
    effects: Vec<EventsEffect>,
    /// The id of the last segment received (the resume point).
    pub last_segment_id: Option<u64>,
    pub stats: EventsStats,
}

impl std::fmt::Debug for EventsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventsClient").field("conn", &self.conn).field("state", &self.state).field("stats", &self.stats).finish()
    }
}

impl EventsClient {
    /// `random`: in [0, 1), for the backoff's jitter (Math.random).
    pub fn new(options: EventsOptions, random: Box<dyn FnMut() -> f64 + Send>) -> Self {
        EventsClient {
            last_segment_id: options.since,
            o: options,
            random,
            conn: None,
            next_id: 0,
            timers: HashMap::new(),
            backoff: 0,
            stopped: true,
            state: ConnectionState::Stopped,
            effects: Vec::new(),
            stats: EventsStats::default(),
        }
    }

    pub fn connection(&self) -> ConnectionState {
        self.state
    }

    /// What the app has to do since the last call, in order.
    pub fn take_effects(&mut self) -> Vec<EventsEffect> {
        std::mem::take(&mut self.effects)
    }

    pub fn start(&mut self) {
        if !self.stopped {
            return;
        }
        self.stopped = false;
        self.connect();
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        self.clear_timer(EventsTimer::Watchdog);
        self.clear_timer(EventsTimer::Retry);
        if let Some(conn) = self.conn.take() {
            self.effects.push(EventsEffect::Close { conn });
        }
        self.set_state(ConnectionState::Stopped);
    }

    /// Reconnect now (the app came to the front, the network is back).
    pub fn reconnect_now(&mut self) {
        if self.stopped || self.state == ConnectionState::Open {
            return;
        }
        self.clear_timer(EventsTimer::Retry);
        self.backoff = 0;
        self.connect();
    }

    /// Stream `conn` opened.
    pub fn opened(&mut self, conn: u64) {
        if self.conn != Some(conn) {
            return;
        }
        self.stats.opens += 1;
        self.backoff = 0;
        self.set_state(ConnectionState::Open);
        self.pet();
    }

    /// A frame of stream `conn` arrived, parsed or not (any frame, a ping too, proves the stream alive), with its
    /// segment id when it is a segment. False when it is not to be delivered: a replaced stream's, or a segment
    /// already held (counted in stats.duplicates).
    pub fn frame(&mut self, conn: u64, segment_id: Option<u64>) -> bool {
        if self.conn != Some(conn) {
            return false;
        }
        self.pet();
        if let Some(id) = segment_id {
            if self.last_segment_id.is_some_and(|last| id <= last) {
                self.stats.duplicates += 1;
                return false;
            }
            self.last_segment_id = Some(id);
        }
        true
    }

    /// Stream `conn` failed: `closed` = for good (a non-200 answer, or the server ended it: reopened by hand after a
    /// backoff), else a network error the connection retries itself (the watchdog still runs).
    pub fn error(&mut self, conn: u64, closed: bool) {
        if self.conn != Some(conn) {
            return;
        }
        if closed {
            self.stats.closed_by_server += 1;
            self.effects.push(EventsEffect::Close { conn });
            self.conn = None;
            self.clear_timer(EventsTimer::Watchdog);
            self.effects.push(EventsEffect::ClosedByServer);
            self.schedule_reconnect();
        } else {
            self.set_state(ConnectionState::Retrying);
        }
    }

    /// A timer the client set ran out (an id of a replaced or cancelled one is ignored).
    pub fn timer_fired(&mut self, timer: EventsTimer, id: u64) {
        if self.timers.get(&timer) != Some(&id) {
            return;
        }
        self.timers.remove(&timer);
        if self.stopped {
            return;
        }
        if timer == EventsTimer::Watchdog {
            // Half-open: nothing for 2.5 pings. Reconnect at once (resuming after the last segment).
            self.stats.watchdog_fires += 1;
        }
        self.stats.reconnects += 1;
        self.connect();
    }

    fn set_state(&mut self, state: ConnectionState) {
        if self.state != state {
            self.state = state;
            self.effects.push(EventsEffect::State(state));
        }
    }

    fn connect(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.effects.push(EventsEffect::Close { conn });
        }
        let first = self.stats.opens == 0 && self.stats.reconnects == 0;
        self.set_state(if first { ConnectionState::Connecting } else { ConnectionState::Retrying });
        self.next_id += 1;
        self.conn = Some(self.next_id);
        self.effects.push(EventsEffect::Open { conn: self.next_id, since: self.last_segment_id });
        self.pet();
    }

    fn set_timer(&mut self, timer: EventsTimer, ms: u64) {
        self.next_id += 1;
        self.timers.insert(timer, self.next_id);
        self.effects.push(EventsEffect::SetTimer { timer, id: self.next_id, ms });
    }

    fn clear_timer(&mut self, timer: EventsTimer) {
        if self.timers.remove(&timer).is_some() {
            self.effects.push(EventsEffect::CancelTimer { timer });
        }
    }

    fn schedule_reconnect(&mut self) {
        if self.stopped {
            return;
        }
        self.set_state(ConnectionState::Retrying);
        self.backoff = next_backoff(self.backoff, self.o.reconnect_min_ms, self.o.reconnect_max_ms);
        let ms = jitter(self.backoff, (self.random)());
        self.set_timer(EventsTimer::Retry, ms);
    }

    /// Any event (a ping included) proves the stream alive.
    fn pet(&mut self) {
        self.clear_timer(EventsTimer::Watchdog);
        if !self.stopped {
            self.set_timer(EventsTimer::Watchdog, self.o.watchdog_ms);
        }
    }
}

// ---------------------------------------------------------------------------
// What the client holds about one recording, and how events change it
// ---------------------------------------------------------------------------

/// The info and the transcript of a recording (FeedState); segments in time order, unique ids.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedState {
    pub info: Option<RecordingInfo>,
    pub segments: Vec<TranscriptSegment>,
}

/// Time order: start, then id (sortSegments' comparator; a NaN start compares equal).
pub(crate) fn segment_order(a: &TranscriptSegment, b: &TranscriptSegment) -> std::cmp::Ordering {
    a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal).then(a.id.cmp(&b.id))
}

fn insert_segment(segments: &mut Vec<TranscriptSegment>, seg: &TranscriptSegment) {
    if let Some(at) = segments.iter().position(|s| s.id == seg.id) {
        segments[at] = seg.clone();
        return;
    }
    let after_last = segments.last().is_none_or(|last| last.start < seg.start || (last.start == seg.start && last.id < seg.id));
    segments.push(seg.clone());
    if !after_last {
        segments.sort_by(segment_order);
    }
}

/// Applies one event (applyRecordingEvent); false when nothing changed (the web client's "same object"): a ping, or a
/// realignment that moved no segment. A status or a segment always counts as a change.
pub fn apply_recording_event(state: &mut FeedState, event: &RecordingEvent) -> bool {
    match event {
        RecordingEvent::Ping => false,
        RecordingEvent::Status { recording } => {
            state.info = Some((**recording).clone());
            true
        }
        RecordingEvent::Segment { segment } => {
            insert_segment(&mut state.segments, segment);
            true
        }
        RecordingEvent::Realigned { segments } => {
            if segments.is_empty() {
                return false;
            }
            // The last update of an id wins (a Map built from the list).
            let by_id: HashMap<u64, Option<u32>> = segments.iter().map(|u| (u.id, u.slide)).collect();
            let mut changed = false;
            for s in &mut state.segments {
                if let Some(&slide) = by_id.get(&s.id)
                    && slide != s.slide
                {
                    s.slide = slide;
                    changed = true;
                }
            }
            changed
        }
    }
}

/// The last segment id held (the SSE resume point), or None (lastSegmentId).
pub fn last_segment_id(segments: &[TranscriptSegment]) -> Option<u64> {
    segments.iter().map(|s| s.id).max()
}
