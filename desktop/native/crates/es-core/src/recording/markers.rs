//! "여기부터 p.N" markers (web/src/lib/recording/markers.ts; DESIGN §22): manual corrections of the slide alignment. A
//! marker says "from recording time t on, the lecture is on slide N" (None: off-slide); the server re-aligns with them
//! as hard constraints (PUT …/markers answers the re-aligned transcript). The list is edited here and always sent whole.
//! The texts are es_i18n recording.markers.*.

use serde_json::Value;

use super::events::whole;
use crate::ink::js_round;
use crate::types::{AlignmentMarker, TranscriptSegment};

/// Two markers closer than this (seconds) are the same place: the newer one replaces the older.
pub const MARKER_SAME_PLACE_SEC: f64 = 0.5;

/// Marker times are stored to the centisecond (no floating-point dust in markers.json).
fn round_t(t: f64) -> f64 {
    js_round((if t > 0. { t } else { 0. }) * 100.) / 100.
}

fn valid_slide(slide: Option<u32>, page_count: Option<u32>) -> bool {
    match slide {
        None => true,
        Some(s) => s >= 1 && page_count.is_none_or(|n| s <= n),
    }
}

/// Sorted by time, times rounded, invalid entries dropped (a time that is not finite, slide 0 or past `page_count`),
/// and of two markers at the same place the later one in the input kept: the input is in edit order
/// (normalizeMarkers).
pub fn normalize_markers(markers: &[AlignmentMarker], page_count: Option<u32>) -> Vec<AlignmentMarker> {
    let mut out: Vec<AlignmentMarker> = Vec::new();
    for m in markers {
        if !m.t.is_finite() || !valid_slide(m.slide, page_count) {
            continue;
        }
        let t = round_t(m.t);
        if let Some(same) = out.iter().position(|o| (o.t - t).abs() < MARKER_SAME_PLACE_SEC) {
            out.remove(same);
        }
        out.push(AlignmentMarker { t, slide: m.slide });
    }
    out.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// An edit of the list (MarkerAction).
#[derive(Clone, Debug, PartialEq)]
pub enum MarkerAction {
    /// Replace the whole list (loaded, or answered by the server).
    Set(Vec<AlignmentMarker>),
    /// "여기부터 p.N" (slide None: "여기부터 슬라이드 밖").
    Add { t: f64, slide: Option<u32> },
    /// Remove the marker at (about) `t`.
    Remove { t: f64 },
    Clear,
}

/// The marker editing reducer (markersReducer): each action gives the complete, normalised list to PUT. An invalid
/// add (a time that is not finite, an invalid slide) leaves the list as it was.
pub fn markers_reducer(state: &[AlignmentMarker], action: &MarkerAction, page_count: Option<u32>) -> Vec<AlignmentMarker> {
    match action {
        MarkerAction::Set(markers) => normalize_markers(markers, page_count),
        MarkerAction::Add { t, slide } => {
            if !t.is_finite() || !valid_slide(*slide, page_count) {
                return normalize_markers(state, page_count);
            }
            let mut next = state.to_vec();
            next.push(AlignmentMarker { t: *t, slide: *slide });
            normalize_markers(&next, page_count)
        }
        MarkerAction::Remove { t } => {
            let t = round_t(*t);
            let kept: Vec<AlignmentMarker> = state.iter().filter(|m| (m.t - t).abs() >= MARKER_SAME_PLACE_SEC).copied().collect();
            normalize_markers(&kept, page_count)
        }
        MarkerAction::Clear => Vec::new(),
    }
}

/// The same markers, in order and values (sameMarkers): a PUT would change nothing.
pub fn same_markers(a: &[AlignmentMarker], b: &[AlignmentMarker]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(m, n)| m.t == n.t && m.slide == n.slide)
}

/// The marker that starts at (about) this segment, if any (markerAtSegment).
pub fn marker_at_segment<'a>(markers: &'a [AlignmentMarker], segment: &TranscriptSegment) -> Option<&'a AlignmentMarker> {
    markers.iter().find(|m| (m.t - segment.start).abs() < MARKER_SAME_PLACE_SEC)
}

/// What a marker says (markerLabel / markerShortLabel): es_i18n recording.markers.fromSlide(N) / fromHereOff
/// ("여기부터 p.7" / "여기부터 슬라이드 밖"), and on a marker chip toSlide(N) / toOff ("→ p.7" / "→ 슬라이드 밖").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerLabel {
    Slide(u32),
    OffSlide,
}

pub fn marker_label(marker: &AlignmentMarker) -> MarkerLabel {
    marker.slide.map_or(MarkerLabel::OffSlide, MarkerLabel::Slide)
}

/// A preview shown while the PUT runs (previewMarkers): only the segment each marker points at takes the marker's
/// slide. The segments after it are left alone, because the server decides where the following slide begins.
pub fn preview_markers(segments: &[TranscriptSegment], markers: &[AlignmentMarker]) -> Vec<TranscriptSegment> {
    segments
        .iter()
        .map(|s| match marker_at_segment(markers, s) {
            Some(m) if m.slide != s.slide => TranscriptSegment { slide: m.slide, ..s.clone() },
            _ => s.clone(),
        })
        .collect()
}

/// Markers kept in a setting (parseStoredMarkers): anything malformed → none. (A slide that is not a whole number from
/// 1 is dropped, as normalising does; one past u32 too.)
pub fn parse_stored_markers(value: &Value) -> Vec<AlignmentMarker> {
    let Some(list) = value.as_array() else { return Vec::new() };
    let markers: Vec<AlignmentMarker> = list
        .iter()
        .filter_map(|m| {
            let t = m.get("t")?.as_f64()?;
            let slide = match m.get("slide")? {
                Value::Null => None,
                n if n.is_number() => Some(u32::try_from(whole(n)?).ok()?),
                _ => return None,
            };
            Some(AlignmentMarker { t, slide })
        })
        .collect();
    normalize_markers(&markers, None)
}
