//! The live view of one recording (web/src/lib/recording/feeds.ts; DESIGN §22), shared by everything that shows it
//! (the live transcript strip, the 녹음 tab): the transcript loaded once, then kept up to date by the SSE stream while
//! anyone shows the recording. One stream per recording, counted by its viewers; it closes a little after the last
//! one leaves. The web client ran its timers and its EventSource itself; here a feed says what to do (FeedEffect) and
//! is told what happened.

use std::collections::HashMap;

use crate::types::{AlignmentKind, AlignmentMarker, RecordingEvent, RecordingInfo, RecordingTranscript, TranscriptSegment};

use super::events::{ConnectionState, FeedState, apply_recording_event, last_segment_id};
use super::labels::is_in_progress;
use super::timeline::sort_segments;

/// How long a stream stays open after its last viewer left (switching tabs back and forth).
pub const LINGER_MS: u64 = 5000;
/// An AI alignment is no longer shown as running after this long…
pub const ALIGN_TIMEOUT_MS: u64 = 15 * 60_000;
/// …or this long after its last change (the LLM answers chunk by chunk).
pub const ALIGN_QUIET_MS: u64 = 60_000;

/// What a feed holds (FeedSnapshot).
#[derive(Clone, Debug, PartialEq)]
pub struct FeedSnapshot {
    pub info: Option<RecordingInfo>,
    /// In time order.
    pub segments: Vec<TranscriptSegment>,
    /// The transcript was loaded (or the recording is new: nothing to load).
    pub loaded: bool,
    /// Loading the transcript failed (the API's message), unless something still happens to the recording.
    pub error: Option<String>,
    pub connection: ConnectionState,
    /// An "AI 정밀 정렬" was started here and its result has not arrived yet.
    pub aligning: bool,
    /// The recording's markers as the server stores them (RecordingTranscript.markers); None when it did not say.
    pub markers: Option<Vec<AlignmentMarker>>,
}

/// A feed's timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedTimer {
    /// No viewer for LINGER_MS: the feed goes away.
    Linger,
    /// ALIGN_TIMEOUT_MS after an AI alignment started.
    AlignTimeout,
    /// ALIGN_QUIET_MS after its last change.
    AlignQuiet,
}

/// What the app does for a feed, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedEffect {
    /// GET the transcript, then call `loaded` or `load_failed`.
    Load,
    /// Open the recording's event stream (an EventsClient) resuming after segment `since`; its events go to `event`,
    /// its states to `set_connection`.
    StartStream { since: Option<u64> },
    StopStream,
    /// Call `timer_fired(timer)` in `ms` (replacing that timer's earlier one).
    SetTimer { timer: FeedTimer, ms: u64 },
    CancelTimer(FeedTimer),
    /// The feed is done (no viewer for a while): drop it.
    Dispose,
}

/// The live view of one recording (the web client's Feed).
#[derive(Clone, Debug)]
pub struct Feed {
    pub doc_id: String,
    pub rid: String,
    snapshot: FeedSnapshot,
    viewers: usize,
    loading: bool,
    streaming: bool,
    /// The recording's error when the AI alignment started: a new one ends it.
    align_error: Option<String>,
    effects: Vec<FeedEffect>,
}

impl Feed {
    /// `info`: what is already known; `fresh`: the recording was just created here, so there is no transcript to load.
    pub fn new(doc_id: &str, rid: &str, info: Option<RecordingInfo>, fresh: bool) -> Self {
        Feed {
            doc_id: doc_id.into(),
            rid: rid.into(),
            snapshot: FeedSnapshot {
                info,
                segments: Vec::new(),
                loaded: fresh,
                error: None,
                connection: ConnectionState::Stopped,
                aligning: false,
                markers: None,
            },
            viewers: 0,
            loading: false,
            streaming: false,
            align_error: None,
            effects: Vec::new(),
        }
    }

    pub fn snapshot(&self) -> &FeedSnapshot {
        &self.snapshot
    }

    /// What the app has to do since the last call, in order.
    pub fn take_effects(&mut self) -> Vec<FeedEffect> {
        std::mem::take(&mut self.effects)
    }

    /// Shown somewhere (a viewer).
    pub fn watched(&self) -> bool {
        self.viewers > 0
    }

    /// A view shows the recording (subscribe).
    pub fn watch(&mut self) {
        self.viewers += 1;
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::Linger));
        self.ensure();
    }

    /// A view no longer shows it (subscribe's cleanup): after the last one, the feed lingers LINGER_MS.
    pub fn unwatch(&mut self) {
        self.viewers = self.viewers.saturating_sub(1);
        if self.viewers == 0 {
            self.effects.push(FeedEffect::CancelTimer(FeedTimer::Linger));
            self.effects.push(FeedEffect::SetTimer { timer: FeedTimer::Linger, ms: LINGER_MS });
        }
    }

    /// Load the transcript if needed, then keep the stream open while anyone shows the recording.
    pub fn ensure(&mut self) {
        if !self.snapshot.loaded {
            self.load();
            return;
        }
        self.sync_stream();
    }

    fn load(&mut self) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.effects.push(FeedEffect::Load);
    }

    /// The transcript arrived.
    pub fn loaded(&mut self, transcript: &RecordingTranscript) {
        self.loading = false;
        self.set_transcript(transcript);
        self.sync_stream();
    }

    /// Loading it failed with `error` (the API's message). A recording without a transcript yet may answer 404 / 409:
    /// it starts from nothing and the stream fills it in, so while it is in progress no error is shown.
    pub fn load_failed(&mut self, error: String) {
        self.loading = false;
        self.snapshot.loaded = true;
        let in_progress = self.snapshot.info.as_ref().is_some_and(is_in_progress);
        self.snapshot.error = if in_progress { None } else { Some(error) };
        self.sync_stream();
    }

    /// Reload the transcript (retry after an error, or after the server re-aligned it).
    pub fn reload(&mut self) {
        self.snapshot.loaded = false;
        self.load();
    }

    /// The stream stays open while anyone shows the recording: new segments while it is recorded or transcribed,
    /// slides changed by an alignment (this device's AI alignment, markers set on another device), renames.
    fn sync_stream(&mut self) {
        if self.viewers > 0 {
            if !self.streaming {
                self.streaming = true;
                self.effects.push(FeedEffect::StartStream { since: last_segment_id(&self.snapshot.segments) });
            }
        } else if self.streaming {
            self.streaming = false;
            self.effects.push(FeedEffect::StopStream);
        }
    }

    /// The info changed (a list refresh, a rename, a pause…); false when it is the same.
    pub fn set_info(&mut self, info: &RecordingInfo) -> bool {
        if self.snapshot.info.as_ref() == Some(info) {
            return false;
        }
        self.snapshot.info = Some(info.clone());
        true
    }

    /// A transcript the server answered (e.g. to PUT …/markers).
    pub fn set_transcript(&mut self, t: &RecordingTranscript) {
        self.snapshot.segments = sort_segments(&t.segments);
        self.snapshot.loaded = true;
        self.snapshot.error = None;
        self.snapshot.markers = t.markers.clone();
    }

    /// The stream's state changed.
    pub fn set_connection(&mut self, connection: ConnectionState) {
        self.snapshot.connection = connection;
    }

    /// An event of the stream; false when nothing changed.
    pub fn event(&mut self, event: &RecordingEvent) -> bool {
        let mut state = FeedState { info: self.snapshot.info.take(), segments: std::mem::take(&mut self.snapshot.segments) };
        let changed = apply_recording_event(&mut state, event);
        self.snapshot.info = state.info;
        self.snapshot.segments = state.segments;
        if self.snapshot.aligning {
            self.align_progress(event, changed);
        }
        changed
    }

    /// An AI alignment was started here. The API does not say when it ends: the server applies the LLM's labels chunk by
    /// chunk (each a `realigned` + `status` event) and reports a failure in `error`. So "running" ends at a new error,
    /// after a quiet spell once the alignment is 'llm', or after a long timeout.
    pub fn start_aligning(&mut self) {
        self.align_error = self.snapshot.info.as_ref().and_then(|i| i.error.clone());
        self.snapshot.aligning = true;
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignTimeout));
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignQuiet));
        self.effects.push(FeedEffect::SetTimer { timer: FeedTimer::AlignTimeout, ms: ALIGN_TIMEOUT_MS });
        self.sync_stream();
    }

    fn align_progress(&mut self, event: &RecordingEvent, changed: bool) {
        let status = matches!(event, RecordingEvent::Status { .. });
        let info = self.snapshot.info.as_ref();
        if status
            && let Some(error) = info.and_then(|i| i.error.as_deref()).filter(|e| !e.is_empty())
            && Some(error) != self.align_error.as_deref()
        {
            self.finish_aligning();
            return;
        }
        let realigned = matches!(event, RecordingEvent::Realigned { .. });
        if (realigned && changed) || (status && info.is_some_and(|i| i.alignment == AlignmentKind::Llm)) {
            self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignQuiet));
            self.effects.push(FeedEffect::SetTimer { timer: FeedTimer::AlignQuiet, ms: ALIGN_QUIET_MS });
        }
    }

    fn finish_aligning(&mut self) {
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignTimeout));
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignQuiet));
        self.snapshot.aligning = false;
    }

    /// A timer the feed set ran out.
    pub fn timer_fired(&mut self, timer: FeedTimer) {
        match timer {
            FeedTimer::Linger => self.dispose(),
            FeedTimer::AlignTimeout | FeedTimer::AlignQuiet => self.finish_aligning(),
        }
    }

    /// Done unless someone shows it again: the stream stops, the timers go, and the app drops the feed.
    pub fn dispose(&mut self) {
        if self.viewers > 0 {
            return;
        }
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::Linger));
        if self.streaming {
            self.streaming = false;
            self.effects.push(FeedEffect::StopStream);
        }
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignTimeout));
        self.effects.push(FeedEffect::CancelTimer(FeedTimer::AlignQuiet));
        self.effects.push(FeedEffect::Dispose);
    }
}

/// The feeds of the recordings shown (the web client's module map), by lecture and recording.
#[derive(Clone, Debug, Default)]
pub struct Feeds {
    feeds: HashMap<(String, String), Feed>,
}

impl Feeds {
    /// The feed of a recording, created on first use (recordingFeed). A known `info` fills in a feed that has none.
    pub fn feed(&mut self, doc_id: &str, rid: &str, info: Option<&RecordingInfo>, fresh: bool) -> &mut Feed {
        let feed = self
            .feeds
            .entry((doc_id.to_string(), rid.to_string()))
            .or_insert_with(|| Feed::new(doc_id, rid, info.cloned(), fresh));
        if let Some(info) = info
            && feed.snapshot.info.is_none()
        {
            feed.set_info(info);
        }
        feed
    }

    /// The feed of a recording if one exists (peekRecordingFeed).
    pub fn peek(&self, doc_id: &str, rid: &str) -> Option<&Feed> {
        self.feeds.get(&(doc_id.to_string(), rid.to_string()))
    }

    pub fn peek_mut(&mut self, doc_id: &str, rid: &str) -> Option<&mut Feed> {
        self.feeds.get_mut(&(doc_id.to_string(), rid.to_string()))
    }

    /// Drop a feed (after its Dispose effect).
    pub fn remove(&mut self, doc_id: &str, rid: &str) -> Option<Feed> {
        self.feeds.remove(&(doc_id.to_string(), rid.to_string()))
    }

    /// A lecture's deck was swapped (DESIGN §28): the server renumbered its recordings' slides and markers. The feeds
    /// shown load their transcript again; the others are disposed (reloadRecordingFeeds).
    pub fn reload_doc(&mut self, doc_id: &str) {
        for feed in self.feeds.values_mut().filter(|f| f.doc_id == doc_id) {
            if feed.watched() { feed.reload() } else { feed.dispose() }
        }
    }

    /// The info of a recording changed: tell its feed, if one exists (updateFeedInfo).
    pub fn update_info(&mut self, info: &RecordingInfo) {
        if let Some(feed) = self.peek_mut(&info.doc_id, &info.id) {
            feed.set_info(info);
        }
    }

    /// Every feed, e.g. to reconnect their streams when the app comes back online or to the front.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Feed> {
        self.feeds.values_mut()
    }
}
