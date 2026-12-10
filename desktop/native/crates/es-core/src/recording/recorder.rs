//! The page's live recorder, its decisions without the microphone (web/src/lib/recording/recorder.ts and actions.ts, the
//! hooks of useRecorder.ts, components/recording/RecorderBar.tsx and LectureSpeech.tsx; DESIGN §22): what the snapshot
//! holds, what a recording left in the store becomes, what a failure says, and what the top bar, the strip under it,
//! the composer chip and the 녹음 tab badge show. Capture (the microphone, the level, the clock) and the upload loop
//! are the app's: it feeds the results in here. The texts are es_i18n recording.recorder.*, .bar.*, .strip.*,
//! .speech.*, .status.*.

use serde_json::Value;

use crate::ink::js_round;
use crate::types::{LIVE_SPEECH_IDLE_MS, RecordedAt, RecordingInfo, TranscriptSegment};

use super::pcm::{BYTES_PER_SECOND, bytes_to_seconds, level_of, meter_fraction, samples_of};
use super::store::LocalRecording;
use super::timeline::{RECENT_MINUTES_CAP, Span, recent_minutes, span, transcript_lag};
use super::uploader::{UploadError, UploaderFatal, UploaderStatus};

/// Debounce of slide-view events (the viewer's focus while scrolling through slides).
pub const SLIDE_DEBOUNCE_MS: u64 = 300;
/// Warn once this much audio waits for the server (30 min ≈ 58 MB in the store).
pub const BACKLOG_WARN_BYTES: u64 = 30 * 60 * BYTES_PER_SECOND;
/// Audio the local store could not write is kept in memory (and written first once it can); past this much the
/// recording is paused with the reason, so the clock never runs ahead of the audio the server will get.
pub const MAX_UNSAVED_BYTES: u64 = 60 * BYTES_PER_SECOND;
/// The live strip's lines: the last 4, or the last one when collapsed.
pub const STRIP_LINES: usize = 4;
/// The live strip says "N behind" from this lag on (seconds), else "nearly live".
pub const STRIP_BEHIND_SEC: f64 = 5.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderPhase {
    Idle,
    Starting,
    Recording,
    Paused,
    Stopping,
}

/// A recording left unfinished by a reload / crash, waiting for "이어서 녹음" or "끝내기" (InterruptedRecording).
#[derive(Clone, Debug, PartialEq)]
pub struct InterruptedRecording {
    pub id: String,
    pub doc_id: String,
    pub title: String,
    /// Audio captured before the interruption (seconds).
    pub seconds: f64,
    /// Of that, not on the server yet (seconds).
    pub unsent_seconds: f64,
    pub live_transcribe: bool,
}

/// The list entry of a recording found in the store (addInterrupted).
pub fn interrupted_of(rec: &LocalRecording) -> InterruptedRecording {
    InterruptedRecording {
        id: rec.id.clone(),
        doc_id: rec.doc_id.clone(),
        title: rec.title.clone(),
        seconds: bytes_to_seconds(rec.captured),
        unsent_seconds: bytes_to_seconds(rec.captured.saturating_sub(rec.acked)),
        live_transcribe: rec.live_transcribe,
    }
}

/// Why the microphone part of a recording needs attention (micProblem).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicProblem {
    /// The microphone went away (unplugged, taken by the system): the recording was paused. recording.mic.disconnected.
    Disconnected,
    /// It delivers nothing (muted by the system): recording.mic.silent.
    Silent,
    /// The store refused too much audio: paused. recording.recorder.pausedStoreFailed(the reason).
    PausedStoreFailed(StoreFailure),
}

/// Why the local store refused audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreFailure {
    /// The disk is full: recording.recorder.storageFull (the toast: storeFailedQuota).
    Full,
    /// Another failure, with its message (the toast: storeFailed(message)).
    Other(String),
}

/// What the recorder shows (RecorderSnapshot).
#[derive(Clone, Debug, PartialEq)]
pub struct RecorderSnapshot {
    pub phase: RecorderPhase,
    pub doc_id: Option<String>,
    pub recording_id: Option<String>,
    pub title: String,
    /// The recording clock: seconds captured (whole seconds).
    pub seconds: f64,
    pub live_transcribe: bool,
    /// Audio captured but not acknowledged by the server yet (seconds, rounded).
    pub unsent_seconds: f64,
    /// The last upload request failed; retrying.
    pub offline: bool,
    pub upload_error: Option<UploadError>,
    /// Waiting for a login (remote mode); capture goes on.
    pub auth_required: bool,
    pub mic_problem: Option<MicProblem>,
    /// When the recording was paused (ms since the epoch; None unless paused).
    pub paused_at: Option<f64>,
    /// False when the store keeps nothing across a restart: the audio not uploaded yet is lost then.
    pub persistent: bool,
    pub interrupted: Vec<InterruptedRecording>,
    /// Recordings being finished in the background (their last audio is still uploading).
    pub finishing: u32,
}

impl Default for RecorderSnapshot {
    /// Not recording (IDLE).
    fn default() -> Self {
        RecorderSnapshot {
            phase: RecorderPhase::Idle,
            doc_id: None,
            recording_id: None,
            title: String::new(),
            seconds: 0.,
            live_transcribe: true,
            unsent_seconds: 0.,
            offline: false,
            upload_error: None,
            auth_required: false,
            mic_problem: None,
            paused_at: None,
            persistent: true,
            interrupted: Vec::new(),
            finishing: 0,
        }
    }
}

impl RecorderSnapshot {
    /// Back to "not recording": what survives is the kind of store, the interrupted and the finishing recordings (toIdle).
    pub fn to_idle(&self) -> Self {
        RecorderSnapshot {
            persistent: self.persistent,
            interrupted: self.interrupted.clone(),
            finishing: self.finishing,
            ..RecorderSnapshot::default()
        }
    }

    /// Recording or paused (the strip and the chip show it).
    pub fn is_live(&self) -> bool {
        matches!(self.phase, RecorderPhase::Recording | RecorderPhase::Paused)
    }

    /// This device records or keeps (interrupted) the recording `id` (recordedHere).
    pub fn recorded_here(&self, id: &str) -> bool {
        self.recording_id.as_deref() == Some(id) || self.interrupted.iter().any(|r| r.id == id)
    }

    /// Adds (or replaces) an interrupted recording, at the end.
    pub fn add_interrupted(&mut self, entry: InterruptedRecording) {
        self.interrupted.retain(|r| r.id != entry.id);
        self.interrupted.push(entry);
    }

    /// False when it was not there.
    pub fn drop_interrupted(&mut self, id: &str) -> bool {
        let before = self.interrupted.len();
        self.interrupted.retain(|r| r.id != id);
        self.interrupted.len() != before
    }

    /// An interrupted recording's uploader reported: its unsent seconds; false when nothing changed.
    pub fn interrupted_status(&mut self, id: &str, st: &UploaderStatus) -> bool {
        let unsent = bytes_to_seconds(st.captured.saturating_sub(st.acked));
        match self.interrupted.iter_mut().find(|r| r.id == id) {
            Some(r) if r.unsent_seconds != unsent => {
                r.unsent_seconds = unsent;
                true
            }
            _ => false,
        }
    }

    /// The session's uploader reported (onUploadStatus): false when nothing shown changed.
    pub fn upload_status(&mut self, st: &UploaderStatus) -> bool {
        let unsent = js_round(bytes_to_seconds(st.captured.saturating_sub(st.acked)));
        let changed = self.unsent_seconds != unsent
            || self.offline != !st.online
            || self.upload_error != st.error
            || self.auth_required != st.auth_required;
        if changed {
            self.unsent_seconds = unsent;
            self.offline = !st.online;
            self.upload_error = st.error.clone();
            self.auth_required = st.auth_required;
        }
        changed
    }
}

/// Once a session's backlog passes BACKLOG_WARN_BYTES: the toast recording.recorder.backlog(span) (once per session;
/// `warned` says whether it was shown).
pub fn backlog_warning(st: &UploaderStatus, warned: bool) -> Option<Span> {
    let unsent = st.captured.saturating_sub(st.acked);
    (unsent > BACKLOG_WARN_BYTES && !warned).then(|| span(bytes_to_seconds(unsent)))
}

/// What a recording found in the store at startup becomes (recoverWhenFree).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoverAction {
    /// The stop was acknowledged: delete the local copy.
    Destroy,
    /// It was being stopped: finish uploading in the background (then recording.recorder.allUploaded(title)).
    FinishInBackground,
    /// It comes back paused and asks: set want_paused, run its uploader in the background (it drains the audio and
    /// tells the server "pause"), and list it as interrupted.
    Interrupted,
}

pub fn recover_action(rec: &LocalRecording) -> RecoverAction {
    if rec.stop_acked {
        RecoverAction::Destroy
    } else if rec.stop_bytes.is_some() {
        RecoverAction::FinishInBackground
    } else {
        RecoverAction::Interrupted
    }
}

/// Why a start is refused at once (start / continueInterrupted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartRefusal {
    /// The last recording is still being saved: recording.recorder.stillSaving.
    StillSaving,
    /// recording.recorder.alreadyRecording.
    AlreadyRecording,
}

/// `continuing`: "이어서 녹음" (refused in any phase but idle, the stopping one included, as alreadyRecording).
pub fn start_refusal(phase: RecorderPhase, continuing: bool) -> Option<StartRefusal> {
    match phase {
        RecorderPhase::Idle => None,
        RecorderPhase::Stopping if !continuing => Some(StartRefusal::StillSaving),
        _ => Some(StartRefusal::AlreadyRecording),
    }
}

/// The live recording a 409 to "start recording" names (busyRecordingOf: its body's `recording` with a string `id`
/// and `docId`): the start fails with the server's message and recording.recorder.busy, and when another device made
/// it, "녹음 끝내기" is offered (recording.actions.finishElsewhere).
pub fn busy_recording_of(status: u16, body: &Value) -> Option<RecordingInfo> {
    if status != 409 {
        return None;
    }
    let r = body.get("recording")?;
    if !(r.get("id").is_some_and(Value::is_string) && r.get("docId").is_some_and(Value::is_string)) {
        return None;
    }
    serde_json::from_value(r.clone()).ok()
}

/// The level meter after a block of PCM (onBlock): it jumps up and falls back slowly. None when the change is too
/// small to draw (setLevel's 0.01).
pub fn next_level(level: f64, pcm: &[u8]) -> Option<f64> {
    if pcm.is_empty() {
        return None;
    }
    let rms_db = level_of(&samples_of(pcm)).rms_db;
    let target = meter_fraction(rms_db + 6.);
    let next = if target > level { target } else { level * 0.8 + target * 0.2 };
    ((next - level).abs() >= 0.01).then_some(next)
}

/// The recording clock in seconds: the frames before this capture and those of it (clockSeconds).
pub fn clock_seconds(base_frames: u64, capture_frames: u64) -> f64 {
    (base_frames + capture_frames) as f64 / (BYTES_PER_SECOND / 2) as f64
}

/// The time of a slide-view event: the clock to the millisecond (addSlideEvent).
pub fn slide_event_t(clock: f64) -> f64 {
    js_round(clock * 1000.) / 1000.
}

/// After "계속": a slide-view event when the viewer shows another slide of the lecture than the last one sent.
pub fn slide_event_on_resume(viewer: Option<(&str, u32)>, doc_id: &str, last_slide: Option<u32>) -> Option<u32> {
    let (doc, slide) = viewer?;
    (doc == doc_id && Some(slide) != last_slide).then_some(slide)
}

/// The store failed to write audio (onStoreError): the toast (only for the first failure in a row) and whether the
/// recording pauses (too much waits in memory while it records here).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreErrorAction {
    pub toast: Option<StoreFailure>,
    pub pause: bool,
}

pub fn store_error_action(failure: StoreFailure, unsaved_bytes: u64, first: bool, recording: bool) -> StoreErrorAction {
    StoreErrorAction { pause: unsaved_bytes > MAX_UNSAVED_BYTES && recording, toast: first.then_some(failure) }
}

/// "계속" needs the audio kept in memory written first: refused (recording.recorder.resumeStoreFailed) while more than
/// MAX_UNSAVED_BYTES still waits after a retry.
pub fn can_resume(unsaved_bytes: u64) -> bool {
    unsaved_bytes <= MAX_UNSAVED_BYTES
}

/// At "정지", audio the store never took is lost: recording.recorder.lastPartLost(span).
pub fn last_part_lost(unsaved_bytes: u64) -> Option<Span> {
    (unsaved_bytes > 0).then(|| span(bytes_to_seconds(unsaved_bytes)))
}

/// The toast once the stop was acknowledged (onStopped): recording.recorder.saved(title) when it was transcribed
/// live, else savedTranscribing(title).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedToast {
    Saved,
    SavedTranscribing,
}

pub fn saved_toast(live_transcribe: bool) -> SavedToast {
    if live_transcribe { SavedToast::Saved } else { SavedToast::SavedTranscribing }
}

/// What the uploader giving up says, and whether the local copy goes (onFatal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FatalNotice {
    pub reason: UploaderFatal,
    /// Delete the local copy (the server no longer wants it); otherwise it is kept, as nothing is deleted when the two
    /// sides disagree.
    pub destroy_store: bool,
    /// An error toast (else info).
    pub error: bool,
    pub toast_ms: u64,
}

/// recording.recorder.gone(title) / notLive(title) / localMissing(title) / cannotUpload(title, detail).
pub fn fatal_notice(reason: UploaderFatal) -> FatalNotice {
    let (destroy_store, error, toast_ms) = match reason {
        UploaderFatal::Gone | UploaderFatal::NotLive => (true, false, 8000),
        UploaderFatal::LocalMissing => (false, true, 10_000),
        UploaderFatal::DataLost { .. } | UploaderFatal::ServerAhead { .. } => (false, true, 12_000),
    };
    FatalNotice { reason, destroy_store, error, toast_ms }
}

// ---------------------------------------------------------------------------
// The top bar (RecordControl)
// ---------------------------------------------------------------------------

/// Why the running recording needs attention in the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarTrouble {
    /// recording.bar.loginToContinue.
    LoginToContinue,
    /// recording.bar.offline(span of the unsent audio).
    Offline(Span),
}

/// What the top bar's record control shows.
#[derive(Clone, Debug, PartialEq)]
pub enum RecordControl {
    /// No lecture open and nothing recorded: nothing.
    Hidden,
    /// The round microphone (recording.bar.start; its tooltip startTitle, or why recording is unavailable).
    Start,
    /// recording.bar.starting.
    Starting,
    /// recording.bar.saving, with the lecture recorded when another one is open.
    Stopping { other_doc: Option<String> },
    /// The running recording: timer, level meter (not while paused), pause / 계속, stop. A click on it opens the
    /// recorded lecture when another one is open (otherDocTitle), else the 녹음 tab (thisDocTitle).
    Running { paused: bool, other_doc: Option<String>, trouble: Option<BarTrouble> },
}

/// `open_doc`: the lecture open in the viewer; `other_doc` is the recorded lecture's id when it is not that one.
pub fn record_control(rec: &RecorderSnapshot, open_doc: Option<&str>) -> RecordControl {
    let other_doc = || rec.doc_id.clone().filter(|d| Some(d.as_str()) != open_doc);
    match rec.phase {
        RecorderPhase::Idle if open_doc.is_none() => RecordControl::Hidden,
        RecorderPhase::Idle => RecordControl::Start,
        RecorderPhase::Starting => RecordControl::Starting,
        RecorderPhase::Stopping => RecordControl::Stopping { other_doc: other_doc() },
        RecorderPhase::Recording | RecorderPhase::Paused => {
            let trouble = if rec.auth_required {
                Some(BarTrouble::LoginToContinue)
            } else if rec.offline {
                Some(BarTrouble::Offline(span(rec.unsent_seconds)))
            } else {
                None
            };
            RecordControl::Running { paused: rec.phase == RecorderPhase::Paused, other_doc: other_doc(), trouble }
        }
    }
}

// ---------------------------------------------------------------------------
// The strip under the bar (RecordingStrip)
// ---------------------------------------------------------------------------

/// An interrupted recording in the strip: recording.strip.interruptedSending(title, clock, span) while some of it is
/// not on the server, else interrupted(title, clock); buttons continue / finishHere.
#[derive(Clone, Debug, PartialEq)]
pub struct InterruptedRow<'a> {
    pub recording: &'a InterruptedRecording,
    pub unsent: Option<Span>,
}

/// The state line of the live transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveLine {
    /// recording.strip.waitingFirst.
    WaitingFirst,
    /// behind(span).
    Behind(Span),
    /// nearlyLive.
    NearlyLive,
    /// Not transcribed live: afterStop.
    AfterStop,
}

/// What the strip shows (RecordingStrip); None when nothing (not live, nothing interrupted).
#[derive(Clone, Debug, PartialEq)]
pub struct StripView<'a> {
    /// Only while idle.
    pub interrupted: Vec<InterruptedRow<'a>>,
    /// The live transcript (while recording or paused).
    pub live: Option<LiveStrip<'a>>,
    /// While live.
    pub mic_problem: Option<&'a MicProblem>,
    /// recording.strip.notPersistent.
    pub not_persistent: bool,
    /// recording.strip.iosKeepOpen.
    pub ios_keep_open: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveStrip<'a> {
    pub line: LiveLine,
    /// The last lines (none unless transcribed live), with their clocks.
    pub lines: &'a [TranscriptSegment],
    /// The expand / collapse button (only when transcribed live).
    pub can_collapse: bool,
}

/// `segments` / `transcribed_sec`: the live recording's feed; `collapsed`: the stored choice; `ios`: an iPhone or iPad.
pub fn strip_view<'a>(
    rec: &'a RecorderSnapshot,
    segments: &'a [TranscriptSegment],
    transcribed_sec: f64,
    collapsed: bool,
    ios: bool,
) -> Option<StripView<'a>> {
    let live = rec.is_live();
    let interrupted: &[InterruptedRecording] = if rec.phase == RecorderPhase::Idle { &rec.interrupted } else { &[] };
    if !live && interrupted.is_empty() {
        return None;
    }
    let rows = interrupted.iter().map(|r| InterruptedRow { recording: r, unsent: (r.unsent_seconds > 0.).then(|| span(r.unsent_seconds)) });
    let live_strip = live.then(|| {
        let lag = transcript_lag(rec.seconds, transcribed_sec);
        let line = if !rec.live_transcribe {
            LiveLine::AfterStop
        } else if segments.is_empty() {
            LiveLine::WaitingFirst
        } else if lag >= STRIP_BEHIND_SEC {
            LiveLine::Behind(span(lag))
        } else {
            LiveLine::NearlyLive
        };
        let keep = if collapsed { 1 } else { STRIP_LINES };
        let lines = if rec.live_transcribe { &segments[segments.len().saturating_sub(keep)..] } else { &[] };
        LiveStrip { line, lines, can_collapse: rec.live_transcribe }
    });
    Some(StripView {
        interrupted: rows.collect(),
        live: live_strip,
        mic_problem: rec.mic_problem.as_ref().filter(|_| live),
        not_persistent: live && !rec.persistent,
        ios_keep_open: live && ios,
    })
}

// ---------------------------------------------------------------------------
// The composer chip and the tab badge (LectureSpeech.tsx)
// ---------------------------------------------------------------------------

/// "최근 N분 포함" on the composer of a lecture being recorded (recording.speech.*; " · " recordingPaused while paused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeechChip {
    pub minutes: u32,
    pub paused: bool,
}

/// The minutes of recent speech the next question of `doc_id` includes (useSpeechMinutes), or None: not recording this
/// lecture, live transcription off, nothing transcribed yet (`segments`: the recording's feed holds some; the server
/// adds the recent speech only once there is some), or paused longer than the server counts a recording as live.
/// `now`: ms since the epoch.
pub fn speech_chip(rec: &RecorderSnapshot, doc_id: &str, has_segments: bool, now: f64) -> Option<SpeechChip> {
    if rec.doc_id.as_deref() != Some(doc_id) || !rec.is_live() || !rec.live_transcribe || rec.recording_id.is_none() || !has_segments {
        return None;
    }
    let paused_at = if rec.phase == RecorderPhase::Paused { rec.paused_at.unwrap_or(0.) } else { 0. };
    if paused_at != 0. && now - paused_at >= LIVE_SPEECH_IDLE_MS as f64 {
        return None;
    }
    Some(SpeechChip { minutes: recent_minutes(rec.seconds, RECENT_MINUTES_CAP), paused: paused_at != 0. })
}

/// When the chip goes stale during a pause (ms from `now`; the web client re-rendered 50 ms after it), or None.
pub fn speech_chip_expires_in(rec: &RecorderSnapshot, now: f64) -> Option<f64> {
    let paused_at = rec.paused_at.filter(|&p| rec.phase == RecorderPhase::Paused && p != 0.)?;
    let left = paused_at + LIVE_SPEECH_IDLE_MS as f64 - now;
    (left > 0.).then_some(left + 50.)
}

/// The `recordedAt` of a 필기 item made now on the lecture `doc_id` (recordedAtFor): while this device records it
/// (or has it paused), the recording and its `clock` (seconds, 3 decimals); otherwise none (a recording on another
/// device is stamped by the server).
pub fn recorded_at_for(rec: &RecorderSnapshot, clock: f64, doc_id: &str) -> Option<RecordedAt> {
    let rid = rec.recording_id.as_ref().filter(|_| rec.doc_id.as_deref() == Some(doc_id) && rec.is_live())?;
    if !clock.is_finite() || clock < 0. {
        return None;
    }
    Some(RecordedAt { rid: rid.clone(), t: js_round(clock * 1000.) / 1000. })
}

/// The 녹음 tab's badge (RecordingTabBadge).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabBadge {
    /// A red dot and REC (recording.status.rec) while this lecture is being recorded (or starting).
    Rec,
    /// Paused (recording.status.paused).
    Paused,
    /// The number of recordings.
    Count(u32),
}

pub fn tab_badge(rec: &RecorderSnapshot, doc_id: &str, count: Option<u32>) -> Option<TabBadge> {
    if rec.doc_id.as_deref() == Some(doc_id) {
        match rec.phase {
            RecorderPhase::Recording | RecorderPhase::Starting => return Some(TabBadge::Rec),
            RecorderPhase::Paused => return Some(TabBadge::Paused),
            _ => {}
        }
    }
    count.filter(|&n| n > 0).map(TabBadge::Count)
}
