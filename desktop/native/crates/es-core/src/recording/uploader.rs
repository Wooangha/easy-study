//! The upload side of a live recording (web/src/lib/recording/uploader.ts LiveUploader; DESIGN §22, the protocol
//! spike's uploader adapted to the contract).
//!
//! The recording is ONE append-only byte stream (PCM s16le 16 kHz mono). Everything past the server's acknowledged
//! offset lives in the local store; each POST says where its bytes go (`?offset=N`), so a retry is always safe: the
//! server skips bytes it already has, answers 409 `{offset}` for a gap and never appends twice. One request in flight;
//! after an outage the backlog goes in batches of up to 512 KiB. Slide-view events, pause / resume and the final stop
//! travel through the same loop, in order.
//!
//! The web client awaited its HTTP calls, waits and login in a loop; here the loop is a state machine the app drives:
//! `next` says what to do (send a request, wait, wait for the login, or the end), `answer` / `authed` say what came
//! of it, and the store is read and written in between (RecordingStore).

use serde_json::Value;

use super::events::whole;
use super::pcm::BYTES_PER_SECOND;
use super::store::{LocalPatch, LocalRecording, RecordingStore, StoreError, StoredSlideEvent};
use crate::ink::js_round;
use crate::js_number::js_number_string;
use crate::types::RecordingInfo;

/// The largest audio batch (a 413 halves it, down to MIN_BATCH_FLOOR).
pub const DEFAULT_MAX_BATCH_BYTES: u64 = 512 * 1024;
pub const MIN_BATCH_FLOOR: u64 = 32 * 1024;
/// Slide-view events per request.
pub const EVENTS_PER_REQUEST: usize = 200;

/// Exponential backoff (nextBackoff): 250 ms, 500, 1 s, 2 s, 4 s, 4 s, … with min 250 and max 4000.
pub fn next_backoff(previous: u64, min: u64, max: u64) -> u64 {
    if previous == 0 { min } else { previous.saturating_mul(2).min(max) }
}

/// ±25 % jitter (jitter): Math.round(ms × (0.75 + random × 0.5)), `random` in [0, 1).
pub fn jitter(ms: u64, random: f64) -> u64 {
    js_round(ms as f64 * (0.75 + random * 0.5)).max(0.) as u64
}

/// The `{offset}` of an audio answer (200, or a 409 gap): a non-negative integer, or None (offsetOf).
pub fn offset_of(json: &Value) -> Option<u64> {
    whole(json.as_object()?.get("offset")?)
}

/// A refused request: its status and the server's `error`, if it gave one (errorText).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpError {
    pub status: u16,
    pub error: Option<String>,
}

impl HttpError {
    /// The status of an answer and the `error` string of its body (none when absent or empty).
    pub fn of(status: u16, json: &Value) -> Self {
        let error = json.as_object().and_then(|o| o.get("error")).and_then(Value::as_str).filter(|s| !s.is_empty());
        HttpError { status, error: error.map(str::to_string) }
    }

    /// "HTTP 502: <error>" or "HTTP 502" (errorText; the same in every language).
    pub fn text(&self) -> String {
        match &self.error {
            Some(e) => format!("HTTP {}: {e}", self.status),
            None => format!("HTTP {}", self.status),
        }
    }
}

/// Why the uploader gave up for good (UploaderFatal; the text is es_i18n recording.uploader.*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploaderFatal {
    /// The recording no longer exists on the server (deleted): uploader.gone.
    Gone,
    /// The server lost audio it had acknowledged and this device no longer has it: uploader.dataLostAt(at) when the
    /// bytes at the acknowledged offset are gone, uploader.dataLost when older ones are.
    DataLost { at: Option<u64> },
    /// The server has more audio (`offset` bytes) than this device ever captured: uploader.serverAhead.
    ServerAhead { offset: u64 },
    /// The recording was stopped elsewhere (another device, or the server finished it): uploader.notLive.
    NotLive,
    /// The local state disappeared (storage cleared): uploader.localMissing.
    LocalMissing,
}

impl UploaderFatal {
    /// The web client's reason: "gone", "data-lost", "server-ahead", "not-live", "local-missing".
    pub fn reason(self) -> &'static str {
        match self {
            UploaderFatal::Gone => "gone",
            UploaderFatal::DataLost { .. } => "data-lost",
            UploaderFatal::ServerAhead { .. } => "server-ahead",
            UploaderFatal::NotLive => "not-live",
            UploaderFatal::LocalMissing => "local-missing",
        }
    }
}

/// Why the last attempt failed (UploaderStatus.error).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadError {
    /// No answer in time: uploader.timeout.
    Timeout,
    /// The request did not reach the server: common.api.cannotConnect.
    CannotConnect,
    /// A refusal or a server error (HttpError::text).
    Http(HttpError),
    /// 409s the server's own state did not explain: uploader.outOfSync.
    OutOfSync,
    /// The local store failed (its message).
    Store(StoreError),
    /// The uploader gave up.
    Fatal(UploaderFatal),
}

/// How a request ended without an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendFailure {
    /// It timed out (or was aborted).
    Timeout,
    /// A network error.
    Network,
}

/// An answer (HttpResult).
#[derive(Clone, Debug, PartialEq)]
pub struct HttpResult {
    pub status: u16,
    /// The parsed JSON body, or Null.
    pub json: Value,
    /// Retry-After in seconds (0 when absent).
    pub retry_after: u64,
}

impl HttpResult {
    pub fn new(status: u16, json: Value) -> Self {
        HttpResult { status, json, retry_after: 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadBody {
    None,
    /// application/json.
    Json(String),
    /// application/octet-stream: PCM s16le.
    Audio(Vec<u8>),
}

/// One request to send (UploaderHttp's arguments).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadRequest {
    pub method: Method,
    /// From /api on: `/api/docs/<doc>/recordings/<rid>`, then `/audio?offset=N`, `/slides`, `/pause`, `/resume`, `/stop`
    /// or nothing (GET the recording).
    pub path: String,
    pub body: UploadBody,
    /// The base timeout plus 1 s per 64 KB of body (≥ 512 kbit/s uplink).
    pub timeout_ms: u64,
}

impl UploadRequest {
    pub fn content_type(&self) -> Option<&'static str> {
        match self.body {
            UploadBody::None => None,
            UploadBody::Json(_) => Some("application/json"),
            UploadBody::Audio(_) => Some("application/octet-stream"),
        }
    }
}

/// What the uploader reports (UploaderStatus).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploaderStatus {
    pub acked: u64,
    pub captured: u64,
    /// The last request reached the server.
    pub online: bool,
    /// The last failure while retrying, else None.
    pub error: Option<UploadError>,
    /// Milliseconds until the next retry while backing off, else None.
    pub retry_in_ms: Option<u64>,
    /// Waiting for a login (remote mode, the session ended).
    pub auth_required: bool,
}

/// What happened, for the recorder (the web client's onStatus, onInfo and onEventsRefused hooks), in order.
#[derive(Clone, Debug, PartialEq)]
pub enum UploaderEvent {
    Status(UploaderStatus),
    /// The server answered with the recording (pause / resume / stop, or asked).
    Info(Box<RecordingInfo>),
    /// The server refused `count` slide-view events for good (a 4xx): they were dropped.
    EventsRefused { count: usize, detail: HttpError },
}

/// How the uploader ended.
#[derive(Clone, Debug, PartialEq)]
pub enum UploaderEnd {
    /// The stop was acknowledged now: everything is on the server (onDone, with the recording when it said).
    Done(Option<Box<RecordingInfo>>),
    /// The local state was already stopped and acknowledged: nothing to do (no onDone).
    AlreadyDone,
    /// It gave up (onFatal).
    Fatal(UploaderFatal),
    /// close() was called: the local state stays for a later uploader.
    Closed,
}

/// What the app does next.
#[derive(Clone, Debug, PartialEq)]
pub enum UploaderAction {
    /// Send this request, then call `answer` with what came of it.
    Send(UploadRequest),
    /// Wait `ms`, then call `next`. A `notify` (only when `wake_on_work`: an idle wait) or a `kick` that returns true
    /// ends the wait early.
    Wait { ms: u64, wake_on_work: bool },
    /// A 401: wait until requests can be sent again (the login was answered), then call `authed`.
    WaitForAuth,
    End(UploaderEnd),
}

/// The uploader's settings (UploaderOptions without the callbacks).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploaderOptions {
    pub doc_id: String,
    pub recording_id: String,
    /// Audio is sent once this much is waiting (1 s), or at once when flushing / pausing / stopping.
    pub min_batch_bytes: u64,
    pub max_batch_bytes: u64,
    /// The base timeout of a request; +1 s per 64 KB of body.
    pub timeout_ms: u64,
    pub backoff_min_ms: u64,
    pub backoff_max_ms: u64,
    /// The idle wait when there is nothing to send (new audio also ends it).
    pub idle_ms: u64,
}

impl UploaderOptions {
    pub fn new(doc_id: &str, recording_id: &str) -> Self {
        UploaderOptions {
            doc_id: doc_id.into(),
            recording_id: recording_id.into(),
            min_batch_bytes: BYTES_PER_SECOND,
            max_batch_bytes: DEFAULT_MAX_BATCH_BYTES,
            timeout_ms: 10_000,
            backoff_min_ms: 250,
            backoff_max_ms: 4000,
            idle_ms: 1000,
        }
    }
}

/// A wake-up of the one loop that waits on it, never lost (uploader.ts Signal): a fire while nobody waits is
/// remembered, and the next take says "already woken, do not wait".
#[derive(Clone, Copy, Debug, Default)]
struct Signal {
    fired: bool,
    waiting: bool,
}

impl Signal {
    /// True when it ends the wait.
    fn fire(&mut self) -> bool {
        if self.waiting {
            self.waiting = false;
            true
        } else {
            self.fired = true;
            false
        }
    }

    /// True when already fired (do not wait); otherwise the loop waits on it.
    fn take(&mut self) -> bool {
        if self.fired {
            self.fired = false;
            true
        } else {
            self.waiting = true;
            false
        }
    }

    fn release(&mut self) {
        self.waiting = false;
    }

    /// Forget a remembered fire (the loop is about to run anyway).
    fn clear(&mut self) {
        self.fired = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Pause,
    Resume,
}

/// The request in flight and what it was for.
#[derive(Clone, Debug)]
enum Pending {
    Slides { last_seq: u64, count: usize },
    Audio(LocalRecording),
    Control(Control),
    Stop,
    CheckLive,
}

enum Step {
    Send(UploadRequest),
    Work,
    Idle,
    Auth,
    Done(Option<Box<RecordingInfo>>),
    AlreadyDone,
}

enum Failure {
    Retry { error: UploadError, retry_after_ms: Option<u64> },
    Fatal(UploaderFatal),
}

fn retry(error: UploadError) -> Failure {
    Failure::Retry { error, retry_after_ms: None }
}

impl From<StoreError> for Failure {
    fn from(e: StoreError) -> Self {
        retry(UploadError::Store(e))
    }
}

type StepResult = Result<Step, Failure>;

/// isRecordingInfo: an object with a string `id` and `status`.
fn is_recording_info(json: &Value) -> bool {
    json.get("id").is_some_and(Value::is_string) && json.get("status").is_some_and(Value::is_string)
}

fn recording_info(json: &Value) -> Option<Box<RecordingInfo>> {
    if !is_recording_info(json) {
        return None;
    }
    serde_json::from_value(json.clone()).ok().map(Box::new)
}

fn status_is(json: &Value, status: &str) -> bool {
    json.get("status").and_then(Value::as_str) == Some(status)
}

fn ok(status: u16) -> bool {
    (200..300).contains(&status)
}

/// encodeURIComponent.
fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A number as JSON.stringify writes it (null when not finite).
fn json_number(x: f64) -> String {
    if x.is_finite() { js_number_string(x) } else { "null".into() }
}

/// The body of POST …/slides: `[{"t":…,"slide":…},…]`, as JSON.stringify writes it.
pub fn slides_body(events: &[StoredSlideEvent]) -> String {
    let items: Vec<String> = events.iter().map(|e| format!("{{\"t\":{},\"slide\":{}}}", json_number(e.t), e.slide)).collect();
    format!("[{}]", items.join(","))
}

/// The uploader of one live recording (LiveUploader).
pub struct LiveUploader {
    o: UploaderOptions,
    random: Box<dyn FnMut() -> f64 + Send>,
    max_batch: u64,
    backoff: u64,
    closed: bool,
    /// Wakes an idle wait: new local work.
    work: Signal,
    /// Wakes any wait, a backoff too: "try again now" (online again, the app in front, closing).
    kick_signal: Signal,
    flush_all: bool,
    prefer_events: bool,
    /// 409s without an offset in a row (a disagreement that asking the server did not settle backs off).
    conflicts: u32,
    status: UploaderStatus,
    pending: Option<Pending>,
    events: Vec<UploaderEvent>,
    /// Requests sent (tests: one in flight).
    pub requests: u64,
}

impl std::fmt::Debug for LiveUploader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveUploader").field("o", &self.o).field("status", &self.status).field("closed", &self.closed).finish()
    }
}

impl LiveUploader {
    /// `random`: in [0, 1), for the backoff's jitter (Math.random).
    pub fn new(options: UploaderOptions, random: Box<dyn FnMut() -> f64 + Send>) -> Self {
        LiveUploader {
            max_batch: options.max_batch_bytes,
            o: options,
            random,
            backoff: 0,
            closed: false,
            work: Signal::default(),
            kick_signal: Signal::default(),
            flush_all: false,
            prefer_events: false,
            conflicts: 0,
            status: UploaderStatus { acked: 0, captured: 0, online: true, error: None, retry_in_ms: None, auth_required: false },
            pending: None,
            events: Vec::new(),
            requests: 0,
        }
    }

    /// New local work (audio, an event, pause / stop): run now instead of after the idle wait. A backoff after a
    /// failure is not cut short (audio arrives every second; that would defeat it): see kick. True when it ends the
    /// current wait.
    pub fn notify(&mut self) -> bool {
        self.work.fire()
    }

    /// Try again now, even while backing off (online again, the app came to the front). True when it ends the wait.
    pub fn kick(&mut self) -> bool {
        let a = self.kick_signal.fire();
        let b = self.work.fire();
        a || b
    }

    /// Send a partial batch now (pause, stop, the app going away). True when it ends the wait.
    pub fn flush(&mut self) -> bool {
        self.flush_all = true;
        self.notify()
    }

    /// Stops after the current request (the local state stays; a later uploader continues). True when it ends the wait.
    pub fn close(&mut self) -> bool {
        self.closed = true;
        self.kick()
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn status(&self) -> &UploaderStatus {
        &self.status
    }

    /// What happened since the last call, in order.
    pub fn take_events(&mut self) -> Vec<UploaderEvent> {
        std::mem::take(&mut self.events)
    }

    /// Starts, or goes on after a wait: what to do next.
    pub fn next(&mut self, store: &mut impl RecordingStore) -> UploaderAction {
        self.kick_signal.release();
        self.work.release();
        self.run(store)
    }

    /// What came of the request `next` asked for.
    pub fn answer(&mut self, store: &mut impl RecordingStore, result: Result<HttpResult, SendFailure>) -> UploaderAction {
        let Some(pending) = self.pending.take() else { return self.run(store) };
        let out = self.handle(store, pending, result);
        match self.after(out) {
            Some(action) => action,
            None => self.run(store),
        }
    }

    /// The login was answered after WaitForAuth: go on where it was.
    pub fn authed(&mut self, store: &mut impl RecordingStore) -> UploaderAction {
        self.set_status(|s| s.auth_required = false);
        match self.after(Ok(Step::Work)) {
            Some(action) => action,
            None => self.run(store),
        }
    }

    fn set_status(&mut self, patch: impl FnOnce(&mut UploaderStatus)) {
        patch(&mut self.status);
        self.events.push(UploaderEvent::Status(self.status.clone()));
    }

    fn run(&mut self, store: &mut impl RecordingStore) -> UploaderAction {
        loop {
            if self.closed {
                return UploaderAction::End(UploaderEnd::Closed);
            }
            let out = self.step(store);
            if let Some(action) = self.after(out) {
                return action;
            }
        }
    }

    /// The loop around a step: None = run the next step at once.
    fn after(&mut self, out: StepResult) -> Option<UploaderAction> {
        let step = match out {
            Ok(Step::Send(request)) => return Some(UploaderAction::Send(request)),
            Ok(Step::Auth) => {
                self.set_status(|s| s.auth_required = true);
                return Some(UploaderAction::WaitForAuth);
            }
            Ok(step) => step,
            Err(Failure::Fatal(reason)) => {
                self.closed = true;
                self.set_status(|s| {
                    s.error = Some(UploadError::Fatal(reason));
                    s.retry_in_ms = None;
                });
                return Some(UploaderAction::End(UploaderEnd::Fatal(reason)));
            }
            Err(Failure::Retry { error, retry_after_ms }) => {
                self.backoff = next_backoff(self.backoff, self.o.backoff_min_ms, self.o.backoff_max_ms);
                let ms = retry_after_ms.unwrap_or_else(|| jitter(self.backoff, (self.random)()));
                self.set_status(|s| {
                    s.online = false;
                    s.error = Some(error);
                    s.retry_in_ms = Some(ms);
                });
                return self.wait(ms, true);
            }
        };
        if self.backoff != 0 || self.status.error.is_some() || !self.status.online {
            self.backoff = 0;
            self.set_status(|s| {
                s.online = true;
                s.error = None;
                s.retry_in_ms = None;
            });
        }
        match step {
            Step::Done(info) => Some(UploaderAction::End(UploaderEnd::Done(info))),
            Step::AlreadyDone => Some(UploaderAction::End(UploaderEnd::AlreadyDone)),
            Step::Idle => {
                self.conflicts = 0;
                self.wait(self.o.idle_ms, false)
            }
            _ => None,
        }
    }

    /// Waits `ms`, or less when woken: idle waits by new work or a kick, backoffs only by a kick. None when already
    /// woken (no wait).
    fn wait(&mut self, ms: u64, backoff: bool) -> Option<UploaderAction> {
        if self.kick_signal.take() {
            self.work.clear();
            return None;
        }
        if !backoff && self.work.take() {
            self.kick_signal.release();
            return None;
        }
        Some(UploaderAction::Wait { ms, wake_on_work: !backoff })
    }

    fn send(&mut self, pending: Pending, method: Method, suffix: &str, body: UploadBody) -> StepResult {
        let bytes = match &body {
            UploadBody::None => 0,
            // String.length: UTF-16 units.
            UploadBody::Json(s) => s.encode_utf16().count() as u64,
            UploadBody::Audio(b) => b.len() as u64,
        };
        let path = format!(
            "/api/docs/{}/recordings/{}{suffix}",
            encode_uri_component(&self.o.doc_id),
            encode_uri_component(&self.o.recording_id)
        );
        self.requests += 1;
        self.pending = Some(pending);
        Ok(Step::Send(UploadRequest { method, path, body, timeout_ms: self.o.timeout_ms + bytes.div_ceil(64) }))
    }

    /// One unit of work; Idle when there is nothing to send right now.
    fn step(&mut self, store: &mut impl RecordingStore) -> StepResult {
        let Some(st) = store.load()? else { return Err(Failure::Fatal(UploaderFatal::LocalMissing)) };
        if self.status.acked != st.acked || self.status.captured != st.captured {
            self.set_status(|s| {
                s.acked = st.acked;
                s.captured = st.captured;
            });
        }
        if st.stop_acked {
            return Ok(Step::AlreadyDone);
        }

        // 1. Resume before any new audio (the server segments at pauses). A stop while paused needs no resume.
        if !st.want_paused && st.server_paused {
            return self.control(Control::Resume);
        }

        // 2. Slide-view events, alternating with audio during a backlog.
        let backlog = st.captured.saturating_sub(st.acked);
        let urgent = self.flush_all || st.want_paused || st.stop_bytes.is_some();
        let send_audio = backlog > 0 && (backlog >= self.o.min_batch_bytes || urgent);
        let events = store.pending_events(EVENTS_PER_REQUEST)?;
        if let Some(last) = events.last()
            && (self.prefer_events || !send_audio)
        {
            self.prefer_events = false;
            let pending = Pending::Slides { last_seq: last.seq, count: events.len() };
            return self.send(pending, Method::Post, "/slides", UploadBody::Json(slides_body(&events)));
        }

        // 3. Audio from the acknowledged offset.
        if send_audio {
            self.prefer_events = !events.is_empty();
            let body = store.read(st.acked, backlog.min(self.max_batch))?;
            if body.is_empty() {
                return Err(Failure::Fatal(UploaderFatal::DataLost { at: Some(st.acked) }));
            }
            let suffix = format!("/audio?offset={}", st.acked);
            return self.send(Pending::Audio(st), Method::Post, &suffix, UploadBody::Audio(body));
        }

        // 4. Pause once everything before it is on the server.
        if st.want_paused && !st.server_paused && st.stop_bytes.is_none() && backlog == 0 {
            return self.control(Control::Pause);
        }

        // 5. Stop once all audio is there (`bytes`: everything captured; the server finishes once that much is stored).
        if let Some(stop) = st.stop_bytes
            && st.acked >= stop
        {
            return self.send(Pending::Stop, Method::Post, "/stop", UploadBody::Json(format!("{{\"bytes\":{stop}}}")));
        }
        Ok(Step::Idle)
    }

    fn control(&mut self, action: Control) -> StepResult {
        let suffix = if action == Control::Pause { "/pause" } else { "/resume" };
        self.send(Pending::Control(action), Method::Post, suffix, UploadBody::None)
    }

    /// A 409 without an offset: the recording may no longer be live (stopped on another device), or the server was told
    /// something twice (pause while paused). Ask the server which one it is.
    fn check_live(&mut self) -> StepResult {
        self.conflicts += 1;
        if self.conflicts > 2 {
            self.conflicts = 0;
            return Err(retry(UploadError::OutOfSync));
        }
        self.send(Pending::CheckLive, Method::Get, "", UploadBody::None)
    }

    fn handle(&mut self, store: &mut impl RecordingStore, pending: Pending, result: Result<HttpResult, SendFailure>) -> StepResult {
        let r = match result {
            Err(SendFailure::Timeout) => return Err(retry(UploadError::Timeout)),
            Err(SendFailure::Network) => return Err(retry(UploadError::CannotConnect)),
            Ok(r) => r,
        };
        let refused = || retry(UploadError::Http(HttpError::of(r.status, &r.json)));
        if r.status == 429 || r.status >= 500 {
            let retry_after_ms = (r.retry_after > 0).then(|| r.retry_after * 1000);
            return Err(Failure::Retry { error: UploadError::Http(HttpError::of(r.status, &r.json)), retry_after_ms });
        }
        if r.status == 401 {
            return Ok(Step::Auth);
        }
        if r.status == 404 {
            return Err(Failure::Fatal(UploaderFatal::Gone));
        }
        match pending {
            Pending::Slides { last_seq, count } => {
                if r.status == 409 {
                    return self.check_live();
                }
                if (400..500).contains(&r.status) {
                    // Refused for good (400: malformed or out of range). The events are only a hint for the alignment:
                    // drop them instead of retrying forever, which would hold back the pause and the stop behind them.
                    store.drop_events(last_seq)?;
                    self.events.push(UploaderEvent::EventsRefused { count, detail: HttpError::of(r.status, &r.json) });
                    return Ok(Step::Work);
                }
                if !ok(r.status) {
                    return Err(refused());
                }
                store.drop_events(last_seq)?;
                Ok(Step::Work)
            }
            Pending::Audio(st) => {
                if r.status == 413 {
                    self.max_batch = MIN_BATCH_FLOOR.max(self.max_batch / 2);
                    return Ok(Step::Work);
                }
                let offset = offset_of(&r.json);
                // A 409 with an offset other than ours is a gap (or a conflict): continue from the server's offset. With
                // our own offset it is a refusal (the recording was stopped): ask the server what the recording is now.
                if r.status == 409
                    && let Some(offset) = offset.filter(|&o| o != st.acked)
                {
                    self.reconcile(store, offset, &st)?;
                    return Ok(Step::Work);
                }
                if r.status == 409 {
                    return self.check_live();
                }
                let Some(offset) = offset.filter(|_| ok(r.status)) else { return Err(refused()) };
                self.reconcile(store, offset, &st)?;
                if offset >= st.captured {
                    self.flush_all = false;
                }
                Ok(Step::Work)
            }
            Pending::Control(action) => {
                if r.status == 409 {
                    return self.check_live();
                }
                if !ok(r.status) {
                    return Err(refused());
                }
                let paused = if is_recording_info(&r.json) { status_is(&r.json, "paused") } else { action == Control::Pause };
                store.update(&LocalPatch { server_paused: Some(paused), ..LocalPatch::default() })?;
                if let Some(info) = recording_info(&r.json) {
                    self.events.push(UploaderEvent::Info(info));
                }
                Ok(Step::Work)
            }
            Pending::Stop => {
                if r.status == 409 {
                    // Already stopped (a lost answer, or another device): nothing left to do.
                    store.update(&LocalPatch { stop_acked: Some(true), ..LocalPatch::default() })?;
                    return Ok(Step::Done(None));
                }
                if !ok(r.status) {
                    return Err(refused());
                }
                store.update(&LocalPatch { stop_acked: Some(true), ..LocalPatch::default() })?;
                let info = recording_info(&r.json);
                if let Some(info) = &info {
                    self.events.push(UploaderEvent::Info(info.clone()));
                }
                Ok(Step::Done(info))
            }
            Pending::CheckLive => {
                if !ok(r.status) || !is_recording_info(&r.json) {
                    return Err(refused());
                }
                if let Some(info) = recording_info(&r.json) {
                    self.events.push(UploaderEvent::Info(info));
                }
                if !status_is(&r.json, "recording") && !status_is(&r.json, "paused") {
                    return Err(Failure::Fatal(UploaderFatal::NotLive));
                }
                store.update(&LocalPatch { server_paused: Some(status_is(&r.json, "paused")), ..LocalPatch::default() })?;
                Ok(Step::Work)
            }
        }
    }

    /// The server's offset differs from ours: continue from its offset if the bytes are still here.
    fn reconcile(&mut self, store: &mut impl RecordingStore, server_offset: u64, st: &LocalRecording) -> Result<(), Failure> {
        if server_offset > st.captured {
            return Err(Failure::Fatal(UploaderFatal::ServerAhead { offset: server_offset }));
        }
        if server_offset < st.acked && store.read(server_offset, 1)?.is_empty() {
            // The server lost acknowledged audio (a torn write, a restored library) and the kept tail does not reach it.
            return Err(Failure::Fatal(UploaderFatal::DataLost { at: None }));
        }
        store.set_acked(server_offset)?;
        let captured = st.captured;
        self.set_status(|s| {
            s.acked = server_offset;
            s.captured = captured;
        });
        Ok(())
    }
}
