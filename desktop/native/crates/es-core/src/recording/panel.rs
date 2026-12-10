//! The 녹음 tab, its decisions without the DOM (components/recording/RecordingsPanel.tsx and Transcript.tsx, hooks
//! useRecordings.ts and useMarkers.ts; DESIGN §22): the list of the lecture's recordings and when to poll it, which
//! recording is selected, the player (its source, the line playing, "슬라이드 따라가기"), the detail's menu and
//! buttons, the transcript's groups, the marker list being edited, and the provider of "AI 정밀 정렬". The texts are
//! es_i18n recording.panel.*, .detail.*, .transcript.*, .aiAlign.*.

use crate::types::{AlignmentMarker, ProviderInfo, RecordingInfo, RecordingStatus, TranscriptSegment, TranscriptStatus};

use super::labels::{is_in_progress, is_live};
use super::markers::{
    MarkerAction, MarkerLabel, marker_at_segment, marker_label, markers_reducer, normalize_markers, parse_stored_markers, same_markers,
};
use super::recorder::{RecorderPhase, RecorderSnapshot};
use super::timeline::{TranscriptGroup, group_by_slide, groups_of_slide, past_loaded_end, segment_index_at, slide_at_time};

// ---------------------------------------------------------------------------
// The list (useRecordings)
// ---------------------------------------------------------------------------

/// The list is polled this often while a recording is in progress and the 녹음 tab is shown.
pub const POLL_MS: u64 = 3000;

/// The recordings of the open lecture: loaded with it, reloaded when something changes (a recording started / stopped
/// here, an upload finished), polled while one is in progress (useRecordings). Answers for another lecture, or older
/// than the last request, are dropped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecordingList {
    doc_id: Option<String>,
    loaded: Option<(String, Vec<RecordingInfo>)>,
    error: Option<(String, String)>,
    seq: u64,
}

impl RecordingList {
    /// The lecture shown changed (None: none).
    pub fn set_doc(&mut self, doc_id: Option<&str>) {
        self.doc_id = doc_id.map(str::to_string);
    }

    /// A refresh of `doc_id` starts: its sequence number, for `refreshed`.
    pub fn begin_refresh(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// The list of `doc_id` arrived for refresh `seq`: false when it is dropped (another lecture is shown now, or a
    /// newer refresh started). On true the app passes every info to the feeds (Feeds::update_info).
    pub fn refreshed(&mut self, doc_id: &str, seq: u64, list: Vec<RecordingInfo>) -> bool {
        if self.doc_id.as_deref() != Some(doc_id) || seq != self.seq {
            return false;
        }
        self.loaded = Some((doc_id.to_string(), list));
        self.error = None;
        true
    }

    /// Loading it failed (the API's message): shown while that lecture is.
    pub fn failed(&mut self, doc_id: &str, message: String) {
        if self.doc_id.as_deref() == Some(doc_id) {
            self.error = Some((doc_id.to_string(), message));
        }
    }

    /// The recordings of the lecture shown, newest first as the server lists them; None until loaded.
    pub fn list(&self) -> Option<&[RecordingInfo]> {
        match (&self.loaded, &self.doc_id) {
            (Some((doc, list)), Some(shown)) if doc == shown => Some(list),
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match (&self.error, &self.doc_id) {
            (Some((doc, message)), Some(shown)) if doc == shown => Some(message),
            _ => None,
        }
    }

    /// Poll every POLL_MS: the tab is shown and something still happens to a recording.
    pub fn should_poll(&self, tab_shown: bool) -> bool {
        tab_shown && self.list().is_some_and(|l| l.iter().any(is_in_progress))
    }

    /// Replace one recording (a rename, a status event).
    pub fn patch(&mut self, info: &RecordingInfo) {
        if let Some((doc, list)) = &mut self.loaded
            && *doc == info.doc_id
        {
            for r in list.iter_mut().filter(|r| r.id == info.id) {
                *r = info.clone();
            }
        }
    }

    /// A recording was deleted here.
    pub fn remove_locally(&mut self, rid: &str) {
        if let Some((_, list)) = &mut self.loaded {
            list.retain(|r| r.id != rid);
        }
    }
}

// ---------------------------------------------------------------------------
// The panel (RecordingsPanel)
// ---------------------------------------------------------------------------

/// The selected recording: the one picked (the one recorded here is picked when it starts, and a memo's "play this
/// moment" picks its own), else the newest.
pub fn selected_recording<'a>(list: &'a [RecordingInfo], picked: Option<&str>) -> Option<&'a RecordingInfo> {
    list.iter().find(|r| Some(r.id.as_str()) == picked).or_else(|| list.first())
}

/// The recording to pick when the panel's inputs change: the one recorded here wins over a play request.
pub fn pick_for(rec: &RecorderSnapshot, doc_id: &str, play_request: Option<&str>) -> Option<String> {
    let live_here = rec.recording_id.clone().filter(|_| rec.doc_id.as_deref() == Some(doc_id));
    live_here.or_else(|| play_request.map(str::to_string))
}

/// Where the toolbar's recorder state stands for this lecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderHere {
    /// Recording this lecture: the live chip (recording.panel.liveChipTitle).
    Here,
    /// Recording another lecture: the record button is disabled.
    Elsewhere,
    Idle,
}

pub fn recorder_here(rec: &RecorderSnapshot, doc_id: &str) -> RecorderHere {
    if rec.phase == RecorderPhase::Idle {
        RecorderHere::Idle
    } else if rec.doc_id.as_deref() == Some(doc_id) {
        RecorderHere::Here
    } else {
        RecorderHere::Elsewhere
    }
}

/// Uploading needs the file conversion (ffmpeg): disabled once the server said it has none.
pub fn upload_disabled(ffmpeg_available: Option<bool>) -> bool {
    ffmpeg_available == Some(false)
}

// ---------------------------------------------------------------------------
// The detail (RecordingDetail)
// ---------------------------------------------------------------------------

/// The audio's source: the playback URL, with `v=<epoch>` once a live recording's audio was reloaded to reach its
/// newest part.
pub fn playback_src(url: &str, epoch: u32) -> String {
    if epoch == 0 {
        return url.to_string();
    }
    format!("{url}{}v={epoch}", if url.contains('?') { '&' } else { '?' })
}

/// The player's length: what it loaded or what the server says, whichever is longer (`loaded_sec` NaN before known).
pub fn total_seconds(loaded_sec: f64, info: &RecordingInfo) -> f64 {
    let loaded = if loaded_sec.is_finite() { loaded_sec } else { 0. };
    loaded.max(info.duration_sec)
}

/// The line playing at `t` (highlighted, kept in view): the segment that started last, until 2 s after its end.
pub fn active_segment_id(segments: &[TranscriptSegment], t: f64) -> Option<u64> {
    let i = segment_index_at(segments, t)?;
    (t <= segments[i].end + 2.).then_some(segments[i].id)
}

/// "슬라이드 따라가기" while playing: the slide being discussed, remembered so each slide is followed once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlideFollower {
    followed: Option<u32>,
}

impl SlideFollower {
    /// The slide to show now, if any (only when it differs from the one the viewer shows).
    pub fn update(&mut self, follow: bool, playing: bool, segments: &[TranscriptSegment], t: f64, focused: u32) -> Option<u32> {
        if !follow || !playing {
            self.followed = None;
            return None;
        }
        let slide = slide_at_time(segments, t)?;
        if Some(slide) == self.followed {
            return None;
        }
        self.followed = Some(slide);
        (slide != focused).then_some(slide)
    }
}

/// A seek or a play from `t`: a live recording's player that has not loaded that far is reloaded first (the seek is
/// applied once the new length is known).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seek {
    /// Set the position (and play).
    At(f64),
    /// Reload the audio, then seek there.
    Reload(f64),
}

pub fn seek_to(live: bool, loaded_sec: f64, t: f64) -> Seek {
    let t = t.max(0.);
    if live && past_loaded_end(loaded_sec, t) { Seek::Reload(t) } else { Seek::At(t) }
}

/// Why the player could not play (recording.detail.audioErrors.*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioError {
    Format,
    Play,
    PressPlay,
    Load,
}

/// A renamed title to send (trimmed), or None: empty, or unchanged.
pub fn rename_title(typed: &str, current: &str) -> Option<String> {
    let t = super::js_trim(typed);
    (!t.is_empty() && t != current).then(|| t.to_string())
}

/// Markers can be edited: the recording has a transcript, the AI is not aligning it, and it did not fail.
pub fn can_mark(segments: &[TranscriptSegment], aligning: bool, info: &RecordingInfo) -> bool {
    !segments.is_empty() && !aligning && info.status != RecordingStatus::Error
}

/// The "AI 정밀 정렬" button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignButton {
    /// recording.detail.align (alignTitle).
    Ready,
    /// Disabled: aligning (aligningTitle).
    Aligning,
    /// Disabled until the transcript is done (alignAfterTranscript).
    AfterTranscript,
}

pub fn align_button(info: &RecordingInfo, aligning: bool) -> AlignButton {
    if aligning {
        AlignButton::Aligning
    } else if info.transcript_status != TranscriptStatus::Ready || is_live(info.status) {
        AlignButton::AfterTranscript
    } else {
        AlignButton::Ready
    }
}

/// An item of the detail's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailMenuItem {
    /// recording.detail.finish (finishHint): a live recording this device is not making (another device or browser) can
    /// be ended from here when that device is gone; otherwise it would keep every new recording from starting.
    Finish,
    /// common.rename.
    Rename,
    /// recording.detail.clearMarkers.
    ClearMarkers,
    /// recording.detail.delete (danger; deleteConfirm.messageLive for a live one).
    Delete,
}

pub fn detail_menu(info: &RecordingInfo, rec: &RecorderSnapshot, markers: &[AlignmentMarker]) -> Vec<DetailMenuItem> {
    let mut items = Vec::new();
    if is_live(info.status) && !rec.recorded_here(&info.id) {
        items.push(DetailMenuItem::Finish);
    }
    items.push(DetailMenuItem::Rename);
    if !markers.is_empty() {
        items.push(DetailMenuItem::ClearMarkers);
    }
    items.push(DetailMenuItem::Delete);
    items
}

/// The toast after a marker was added: recording.detail.markedSlide(N) or markedOff.
pub fn marked_toast(action: &MarkerAction) -> Option<MarkerLabel> {
    match action {
        MarkerAction::Add { slide, .. } => Some(slide.map_or(MarkerLabel::OffSlide, MarkerLabel::Slide)),
        _ => None,
    }
}

/// Where there is no player: recording.detail.preparing while converting (true), else noPlayableFile.
pub fn player_preparing(info: &RecordingInfo) -> bool {
    info.status == RecordingStatus::Converting
}

// ---------------------------------------------------------------------------
// The marker list being edited (useMarkers)
// ---------------------------------------------------------------------------

/// The markers of one recording: the server's list when it sent one (the transcript's), else the one this device sent
/// last (remembered in a setting). Edits go out one after another, each with the whole list; a failed PUT puts the
/// list back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MarkerEditor {
    markers: Vec<AlignmentMarker>,
    pending: bool,
}

/// A PUT …/markers to send: the list, and the one to restore if it fails.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkersPut {
    pub markers: Vec<AlignmentMarker>,
    pub before: Vec<AlignmentMarker>,
}

impl MarkerEditor {
    /// `server`: the feed's markers (None while unknown); `stored`: the setting remembered on this device.
    pub fn new(server: Option<&[AlignmentMarker]>, stored: &serde_json::Value) -> Self {
        let markers = match server {
            Some(m) => normalize_markers(m, None),
            None => parse_stored_markers(stored),
        };
        MarkerEditor { markers, pending: false }
    }

    pub fn markers(&self) -> &[AlignmentMarker] {
        &self.markers
    }

    /// A PUT runs ("다시 맞추는 중").
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// The server's list arrived (loaded, or answered by a PUT): it replaces this device's. The setting to store:
    /// the list, or None (removed) when it is empty.
    pub fn server_markers(&mut self, server: &[AlignmentMarker]) -> Option<Vec<AlignmentMarker>> {
        self.markers = normalize_markers(server, None);
        (!self.markers.is_empty()).then(|| self.markers.clone())
    }

    /// An edit: the PUT to send, or None when the list stays the same (nothing to send; it counts as done).
    pub fn apply(&mut self, action: &MarkerAction, page_count: u32) -> Option<MarkersPut> {
        let before = self.markers.clone();
        let next = markers_reducer(&before, action, Some(page_count));
        if same_markers(&before, &next) {
            return None;
        }
        self.markers = next.clone();
        self.pending = true;
        Some(MarkersPut { markers: next, before })
    }

    /// The PUT answered with the re-aligned transcript (the app gives it to the feed: Feed::set_transcript). The setting
    /// to store: the list sent, or None (removed) when empty.
    pub fn saved(&mut self, put: &MarkersPut) -> Option<Vec<AlignmentMarker>> {
        self.pending = false;
        (!put.markers.is_empty()).then(|| put.markers.clone())
    }

    /// The PUT failed: the list goes back (the toast: recording.markers.saveFailed(the error)).
    pub fn failed(&mut self, put: MarkersPut) {
        self.pending = false;
        self.markers = put.before;
    }
}

// ---------------------------------------------------------------------------
// The transcript (Transcript.tsx)
// ---------------------------------------------------------------------------

/// "현재 슬라이드" or "전체" (stored: "current" / "all", default "all").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscriptMode {
    Current,
    All,
}

impl TranscriptMode {
    pub fn id(self) -> &'static str {
        match self {
            TranscriptMode::Current => "current",
            TranscriptMode::All => "all",
        }
    }

    /// The stored value; anything else is "all".
    pub fn parse(stored: &serde_json::Value) -> Self {
        if stored.as_str() == Some("current") { TranscriptMode::Current } else { TranscriptMode::All }
    }
}

/// What the transcript shows.
#[derive(Clone, Debug, PartialEq)]
pub enum TranscriptView<'a> {
    /// No line yet: recording.transcript.emptyLive for a live recording, else empty.
    Empty { live: bool },
    /// Nothing was said on the focused slide ("현재 슬라이드"): noneOnSlide with buttons to the slides around it
    /// ("p.N-1" disabled on the first, "p.N+1" — at most the last — on the last).
    NoneOnSlide { prev: Option<u32>, next: Option<u32>, next_label: u32 },
    /// The lines under slide headers (p.N, or offSlide).
    Groups(Vec<TranscriptGroup<'a>>),
}

pub fn transcript_view(segments: &[TranscriptSegment], mode: TranscriptMode, focused: u32, page_count: u32, live: bool) -> TranscriptView<'_> {
    if segments.is_empty() {
        return TranscriptView::Empty { live };
    }
    let groups = match mode {
        TranscriptMode::All => group_by_slide(segments),
        TranscriptMode::Current => groups_of_slide(segments, focused),
    };
    if groups.is_empty() {
        return TranscriptView::NoneOnSlide {
            prev: (focused > 1).then(|| focused - 1),
            next: (focused < page_count).then(|| focused + 1),
            next_label: page_count.min(focused + 1),
        };
    }
    TranscriptView::Groups(groups)
}

/// A line of the transcript: its marker chip ("p.N" or markerOff), and whether "여기부터 p.<focused>" is offered (not
/// when the line already starts that slide).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMarks<'a> {
    pub marker: Option<&'a AlignmentMarker>,
    pub mark_here: bool,
}

pub fn line_marks<'a>(markers: &'a [AlignmentMarker], segment: &TranscriptSegment, focused: u32) -> LineMarks<'a> {
    let marker = marker_at_segment(markers, segment);
    LineMarks { marker, mark_here: !marker.is_some_and(|m| m.slide == Some(focused)) }
}

/// An item of a line's menu (when markers can be edited).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineMenuItem {
    /// recording.transcript.playFromHere.
    PlayFromHere,
    /// recording.markers.fromHereOff (offSlideHint): adds an off-slide marker at the line.
    MarkOff,
    /// removeMarker, with the marker's label as the hint.
    RemoveMarker(MarkerLabel),
}

pub fn line_menu(marker: Option<&AlignmentMarker>) -> Vec<LineMenuItem> {
    let mut items = vec![LineMenuItem::PlayFromHere, LineMenuItem::MarkOff];
    if let Some(m) = marker {
        items.push(LineMenuItem::RemoveMarker(marker_label(m)));
    }
    items
}

/// The line playing is kept in view: scrolled to the middle when it comes within 40 px of the scroller's edges.
pub fn keep_in_view(scroller_top: f64, scroller_bottom: f64, line_top: f64, line_bottom: f64) -> bool {
    line_top < scroller_top + 40. || line_bottom > scroller_bottom - 40.
}

/// A live transcript shown whole sticks to its end when the reader was within 60 px of it.
pub fn at_end(scroll_height: f64, scroll_top: f64, client_height: f64) -> bool {
    scroll_height - scroll_top - client_height < 60.
}

// ---------------------------------------------------------------------------
// "AI 정밀 정렬" (AiAlignForm)
// ---------------------------------------------------------------------------

/// The provider the form starts with: the one chosen for new sessions if it is available, else the first available.
pub fn ai_align_provider<'a>(providers: &'a [ProviderInfo], choice: Option<&str>) -> Option<&'a ProviderInfo> {
    let mut available = providers.iter().filter(|p| p.available);
    match choice.and_then(|c| providers.iter().find(|p| p.available && p.id == c)) {
        Some(p) => Some(p),
        None => available.next(),
    }
}
