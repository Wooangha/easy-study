//! Transcript ↔ time ↔ slide for the 녹음 tab (web/src/lib/recording/timeline.ts; DESIGN §22): which segment is
//! playing, which slide is being discussed (for "슬라이드 따라가기"), the transcript grouped under slide headers, and
//! clock labels.

use crate::ink::js_round;
use crate::types::TranscriptSegment;

use super::events::segment_order;

fn whole_seconds(seconds: f64, round: bool) -> u64 {
    if seconds.is_finite() && seconds > 0. {
        (if round { js_round(seconds) } else { seconds.floor() }) as u64
    } else {
        0
    }
}

/// "0:05", "12:34", "1:02:03" (seconds, floored; formatClock). The same in every language.
pub fn format_clock(seconds: f64) -> String {
    let s = whole_seconds(seconds, false);
    let (h, m, sec) = (s / 3600, s % 3600 / 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") }
}

/// A span of time in a sentence (formatSpan), rounded to the second: es_i18n recording.span.seconds / minutes / hours
/// ("45초", "3분 12초", "1시간 2분"; a zero second or minute is left out by the text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Seconds(u64),
    Minutes { minutes: u64, seconds: u64 },
    Hours { hours: u64, minutes: u64 },
}

pub fn span(seconds: f64) -> Span {
    let s = whole_seconds(seconds, true);
    if s < 60 {
        return Span::Seconds(s);
    }
    let (h, m) = (s / 3600, s % 3600 / 60);
    if h > 0 { Span::Hours { hours: h, minutes: m } } else { Span::Minutes { minutes: m, seconds: s % 60 } }
}

/// Segments in time order (sortSegments; ids are increasing, but a re-transcription may deliver them out of order).
pub fn sort_segments(segments: &[TranscriptSegment]) -> Vec<TranscriptSegment> {
    let mut out = segments.to_vec();
    out.sort_by(segment_order);
    out
}

/// The segment playing at `t` (seconds; segmentIndexAt): the last one that started at or before `t` — during a pause
/// between two segments that is the earlier one, so the highlight does not flicker. None before the first one.
/// `segments` must be in time order.
pub fn segment_index_at(segments: &[TranscriptSegment], t: f64) -> Option<usize> {
    let (mut lo, mut hi, mut found) = (0isize, segments.len() as isize - 1, None);
    while lo <= hi {
        let mid = (lo + hi) >> 1;
        if segments[mid as usize].start <= t {
            found = Some(mid as usize);
            lo = mid + 1;
        } else {
            hi = mid - 1;
        }
    }
    found
}

/// The slide being discussed at `t`, for "슬라이드 따라가기" (slideAtTime): the slide of the segment playing then; an
/// off-slide segment (an announcement, a tangent) keeps the slide said before it; before the first segment, the first
/// slide that will be discussed; None when nothing is known yet.
pub fn slide_at_time(segments: &[TranscriptSegment], t: f64) -> Option<u32> {
    if let Some(i) = segment_index_at(segments, t)
        && let Some(slide) = segments[..=i].iter().rev().find_map(|s| s.slide)
    {
        return Some(slide);
    }
    segments.iter().find_map(|s| s.slide)
}

/// A run of consecutive segments said on the same slide (None: off-slide), for the slide headers (TranscriptGroup).
#[derive(Clone, Debug, PartialEq)]
pub struct TranscriptGroup<'a> {
    pub slide: Option<u32>,
    /// The time of the first segment.
    pub start: f64,
    pub segments: Vec<&'a TranscriptSegment>,
}

/// The transcript as runs of consecutive segments with the same slide (groupBySlide; time order in, time order out).
pub fn group_by_slide(segments: &[TranscriptSegment]) -> Vec<TranscriptGroup<'_>> {
    let mut groups: Vec<TranscriptGroup<'_>> = Vec::new();
    for seg in segments {
        match groups.last_mut() {
            Some(last) if last.slide == seg.slide => last.segments.push(seg),
            _ => groups.push(TranscriptGroup { slide: seg.slide, start: seg.start, segments: vec![seg] }),
        }
    }
    groups
}

/// The runs said on `slide` ("현재 슬라이드" mode; groupsOfSlide): a slide can be discussed more than once (the
/// professor came back to it), so the runs are kept apart and shown with their start time.
pub fn groups_of_slide(segments: &[TranscriptSegment], slide: u32) -> Vec<TranscriptGroup<'_>> {
    group_by_slide(segments).into_iter().filter(|g| g.slide == Some(slide)).collect()
}

/// Seconds of speech per slide (the list's "p.7 · 2분 10초"; speechSecondsBySlide), from segment durations, in the
/// order the slides first appear.
pub fn speech_seconds_by_slide(segments: &[TranscriptSegment]) -> Vec<(u32, f64)> {
    let mut out: Vec<(u32, f64)> = Vec::new();
    for s in segments {
        let Some(slide) = s.slide else { continue };
        // Math.max(0, …): NaN stays NaN.
        let d = s.end - s.start;
        let d = if d.is_nan() || d > 0. { d } else { 0. };
        match out.iter_mut().find(|(k, _)| *k == slide) {
            Some((_, v)) => *v += d,
            None => out.push((slide, 0. + d)),
        }
    }
    out
}

/// Minutes of recent speech the tutor gets while a live recording of the lecture runs (recentMinutes; DESIGN §22 "the
/// last N minutes of the lecture", the composer chip "최근 3분 포함"): the elapsed recording time, rounded up, capped.
pub fn recent_minutes(elapsed_seconds: f64, cap: u32) -> u32 {
    if !elapsed_seconds.is_finite() || elapsed_seconds <= 0. {
        return 0;
    }
    let minutes = (elapsed_seconds / 60.).ceil().max(1.);
    if minutes >= f64::from(cap) { cap } else { minutes as u32 }
}

/// The composer chip's cap (recentMinutes' default).
pub const RECENT_MINUTES_CAP: u32 = 3;

/// How far the live transcript is behind the recording (seconds, never negative; transcriptLag).
pub fn transcript_lag(recorded_sec: f64, transcribed_sec: f64) -> f64 {
    let lag = recorded_sec - transcribed_sec;
    if lag.is_nan() || lag > 0. { lag } else { 0. }
}

/// A playback target past what the player loaded (pastLoadedEnd): a live recording's WAV has the length it had when it
/// was loaded, so the player is reloaded before seeking there (`loaded_sec`: the player's duration, NaN before it is
/// known).
pub fn past_loaded_end(loaded_sec: f64, t: f64) -> bool {
    let loaded = if loaded_sec.is_finite() { loaded_sec } else { 0. };
    t > loaded - 0.25
}
