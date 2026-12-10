//! The port of the recording's JavaScript-sensitive logic gives the TypeScript's own answers (tests/golden/recording.json,
//! written by scripts/native-golden.ts): String(n) and toFixed, sizes, the playback speed (snapping, steps, typed
//! rates), the marker edits, time ↔ segment ↔ slide, clocks and spans, the SSE events and their reducer, the uploader's
//! arithmetic and request bodies, the transcription and download fractions, file kinds and titles, the platform and
//! the stored settings.

use es_core::ink::js_round;
use es_core::js_number::{js_number_string, js_to_fixed};
use es_core::recording::events::{FeedState, apply_recording_event, last_segment_id, parse_recording_event};
use es_core::recording::labels::{
    MicPlatform, detect_platform, download_fraction, format_size, is_recording_file, title_from_file_name, transcript_fraction,
};
use es_core::recording::markers::{MarkerAction, markers_reducer, parse_stored_markers};
use es_core::recording::pcm::{bytes_to_seconds, meter_fraction, seconds_to_bytes};
use es_core::recording::rate::{
    RateDir, clamp_rate, drag_rate, format_rate, is_playback_rate, next_snap_rate, parse_rate, pull_to_mark, rate_at, rate_fraction,
    step_rate,
};
use es_core::recording::recorder::slide_event_t;
use es_core::recording::settings::parse_recording_settings;
use es_core::recording::store::StoredSlideEvent;
use es_core::recording::timeline::{
    Span, format_clock, group_by_slide, past_loaded_end, recent_minutes, segment_index_at, slide_at_time, sort_segments, span,
    speech_seconds_by_slide, transcript_lag,
};
use es_core::recording::uploader::{jitter, next_backoff, offset_of, slides_body};
use es_core::types::{
    AlignmentKind, AlignmentMarker, AsrDownload, AsrModelInfo, RecordingEvent, RecordingInfo, RecordingLanguage, RecordingSource,
    RecordingStatus, TranscriptSegment, TranscriptStatus,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/recording.json")).unwrap()
}

fn list<'a>(g: &'a Value, key: &str) -> &'a Vec<Value> {
    g[key].as_array().unwrap_or_else(|| panic!("{key}"))
}

fn parse<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"))
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn u(v: &Value) -> u64 {
    v.as_u64().unwrap_or_else(|| panic!("not a whole number: {v}"))
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

fn opt_f(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn opt_u32(v: &Value) -> Option<u32> {
    v.as_u64().map(|n| u32::try_from(n).unwrap())
}

/// JSON equality where 0 and 0.0 are the same number (serde_json keeps integers and floats apart; JSON does not).
fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_json(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, a)| y.get(k).is_some_and(|b| same_json(a, b))),
        _ => a == b,
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap()
}

fn marker(v: &Value) -> AlignmentMarker {
    AlignmentMarker { t: f(&v["t"]), slide: opt_u32(&v["slide"]) }
}

fn markers_of(v: &Value) -> Vec<AlignmentMarker> {
    v.as_array().unwrap().iter().map(marker).collect()
}

fn info(duration_sec: f64, transcribed_sec: f64) -> RecordingInfo {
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
        duration_sec,
        transcript_status: TranscriptStatus::Running,
        transcribed_sec,
        alignment: AlignmentKind::Timeline,
        has_manual_markers: false,
        error: None,
        playback: None,
    }
}

#[test]
fn numbers_print_as_javascript_prints_them() {
    let g = golden();
    for case in list(&g, "numbers") {
        assert_eq!(js_number_string(f(&case[0])), s(&case[1]), "{case}");
    }
    for case in list(&g, "toFixed") {
        assert_eq!(js_to_fixed(f(&case[0]), u(&case[1]) as usize), s(&case[2]), "{case}");
    }
    for case in list(&g, "sizes") {
        assert_eq!(format_size(f(&case[0])), s(&case[1]), "{case}");
    }
}

#[test]
fn the_playback_speed_snaps_steps_and_formats_as_the_web_does() {
    let g = golden();
    for case in list(&g, "rates") {
        let r = f(&case[0]);
        assert_eq!(pull_to_mark(r), f(&case[1]), "pullToMark {case}");
        assert_eq!(drag_rate(r), f(&case[2]), "dragRate {case}");
        assert_eq!(step_rate(r, RateDir::Up), f(&case[3]), "stepRate up {case}");
        assert_eq!(step_rate(r, RateDir::Down), f(&case[4]), "stepRate down {case}");
        assert_eq!(next_snap_rate(r, RateDir::Up), f(&case[5]), "nextSnapRate up {case}");
        assert_eq!(next_snap_rate(r, RateDir::Down), f(&case[6]), "nextSnapRate down {case}");
        assert_eq!(format_rate(r), s(&case[7]), "formatRate {case}");
        assert_eq!(rate_fraction(r), f(&case[8]), "rateFraction {case}");
        assert_eq!(clamp_rate(r), f(&case[9]), "clampRate {case}");
        assert_eq!(is_playback_rate(r), case[10].as_bool().unwrap(), "isPlaybackRate {case}");
    }
    for case in list(&g, "fractions") {
        let at = rate_at(f(&case[0]));
        assert_eq!(at, f(&case[1]), "rateAt {case}");
        assert_eq!(pull_to_mark(at), f(&case[2]), "{case}");
        assert_eq!(drag_rate(pull_to_mark(at)), f(&case[3]), "{case}");
    }
    for case in list(&g, "parseRates") {
        assert_eq!(parse_rate(s(&case[0])), opt_f(&case[1]), "parseRate {case}");
    }
}

#[test]
fn marker_edits_give_the_same_lists() {
    let g = golden();
    for run in list(&g, "markerRuns") {
        let page_count = opt_u32(&run["pageCount"]);
        let mut state: Vec<AlignmentMarker> = Vec::new();
        for step in run["steps"].as_array().unwrap() {
            let a = &step[0];
            let action = match s(&a["type"]) {
                "add" => MarkerAction::Add { t: f(&a["t"]), slide: opt_u32(&a["slide"]) },
                "remove" => MarkerAction::Remove { t: f(&a["t"]) },
                "set" => MarkerAction::Set(markers_of(&a["markers"])),
                "clear" => MarkerAction::Clear,
                other => panic!("{other}"),
            };
            state = markers_reducer(&state, &action, page_count);
            assert_eq!(state, markers_of(&step[1]), "{a} (pages {page_count:?})");
        }
    }
    for case in list(&g, "storedMarkers") {
        assert_eq!(parse_stored_markers(&case[0]), markers_of(&case[1]), "{case}");
    }
}

#[test]
fn time_segment_and_slide_agree_with_the_timeline() {
    let g = golden();
    for case in list(&g, "transcripts") {
        let segments: Vec<TranscriptSegment> = parse(&case["segments"]);
        let sorted = sort_segments(&segments);
        let order: Vec<(u64, f64)> = sorted.iter().map(|s| (s.id, s.start)).collect();
        let want: Vec<(u64, f64)> = case["sorted"].as_array().unwrap().iter().map(|p| (u(&p[0]), f(&p[1]))).collect();
        assert_eq!(order, want);
        for at in case["at"].as_array().unwrap() {
            let t = f(&at[0]);
            let index = at[1].as_i64().unwrap();
            assert_eq!(segment_index_at(&sorted, t).map(|i| i as i64).unwrap_or(-1), index, "segmentIndexAt {at}");
            assert_eq!(slide_at_time(&sorted, t), opt_u32(&at[2]), "slideAtTime {at}");
        }
        let groups: Vec<(Option<u32>, f64, usize)> = group_by_slide(&sorted).iter().map(|g| (g.slide, g.start, g.segments.len())).collect();
        let want: Vec<(Option<u32>, f64, usize)> =
            case["groups"].as_array().unwrap().iter().map(|g| (opt_u32(&g[0]), f(&g[1]), u(&g[2]) as usize)).collect();
        assert_eq!(groups, want);
        let speech: Vec<(u32, f64)> = case["speech"].as_array().unwrap().iter().map(|p| (opt_u32(&p[0]).unwrap(), f(&p[1]))).collect();
        assert_eq!(speech_seconds_by_slide(&sorted), speech);
        assert_eq!(last_segment_id(&sorted), case["last"].as_u64());
    }
}

#[test]
fn clocks_spans_and_the_live_strips_arithmetic() {
    let g = golden();
    for case in list(&g, "clocks") {
        let x = f(&case[0]);
        assert_eq!(format_clock(x), s(&case[1]), "formatClock {case}");
        // The Korean copy of web/src/i18n/ko/recording.ts span (the default language without a browser).
        let text = match span(x) {
            Span::Seconds(sec) => format!("{sec}초"),
            Span::Minutes { minutes, seconds: 0 } => format!("{minutes}분"),
            Span::Minutes { minutes, seconds } => format!("{minutes}분 {seconds}초"),
            Span::Hours { hours, minutes: 0 } => format!("{hours}시간"),
            Span::Hours { hours, minutes } => format!("{hours}시간 {minutes}분"),
        };
        assert_eq!(text, s(&case[2]), "formatSpan {case}");
        assert_eq!(u64::from(recent_minutes(x, 3)), u(&case[3]), "recentMinutes {case}");
        assert_eq!(u64::from(recent_minutes(x, 5)), u(&case[4]), "recentMinutes {case}");
    }
    for case in list(&g, "lags") {
        assert_eq!(transcript_lag(f(&case[0]), f(&case[1])), f(&case[2]), "{case}");
    }
    for case in list(&g, "loaded") {
        assert_eq!(past_loaded_end(f(&case[0]), f(&case[1])), case[2].as_bool().unwrap(), "{case}");
    }
}

#[test]
fn sse_frames_parse_as_the_web_parses_them() {
    let g = golden();
    for case in list(&g, "frames") {
        let got = parse_recording_event(s(&case[0]), s(&case[1]));
        let want = &case[2];
        // A status event needs a whole recording here (the web passes on any object with an id, a status and a doc).
        if want["type"] == "status" && want["recording"].get("createdAt").is_none() {
            assert_eq!(got, None, "{case}");
            continue;
        }
        let got = got.as_ref().map_or(Value::Null, to_json);
        assert!(same_json(&got, want), "{case}\n  got {got}");
    }
}

#[test]
fn the_reducer_applies_events_as_the_web_does() {
    let g = golden();
    for run in list(&g, "feedRuns") {
        let mut state = FeedState::default();
        for step in run.as_array().unwrap() {
            let event: RecordingEvent = parse(&step[0]);
            let changed = apply_recording_event(&mut state, &event);
            assert_eq!(changed, step[1].as_bool().unwrap(), "{}", step[0]);
            assert!(same_json(&to_json(&state.segments), &step[2]), "{}\n  got {}", step[0], to_json(&state.segments));
        }
    }
}

#[test]
fn the_uploaders_arithmetic_and_bodies() {
    let g = golden();
    for case in list(&g, "jitters") {
        assert_eq!(jitter(u(&case[0]), f(&case[1])), u(&case[2]), "{case}");
    }
    for case in list(&g, "backoffs") {
        let (min, max) = (u(&case[0]), u(&case[1]));
        let mut b = 0;
        let seq: Vec<u64> = (0..8)
            .map(|_| {
                b = next_backoff(b, min, max);
                b
            })
            .collect();
        assert_eq!(seq, case[2].as_array().unwrap().iter().map(u).collect::<Vec<_>>());
    }
    for case in list(&g, "offsets") {
        assert_eq!(offset_of(&case[0]), case[1].as_u64(), "{case}");
    }
    for case in list(&g, "slideBodies") {
        let events: Vec<StoredSlideEvent> = case[0]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| StoredSlideEvent { seq: u(&e["seq"]), t: f(&e["t"]), slide: opt_u32(&e["slide"]).unwrap() })
            .collect();
        assert_eq!(slides_body(&events), s(&case[1]), "{case}");
    }
    for case in list(&g, "bytes") {
        let secs = bytes_to_seconds(u(&case[0]));
        assert_eq!(secs, f(&case[1]), "{case}");
        assert_eq!(js_round(secs), f(&case[2]), "{case}");
    }
    for case in list(&g, "durations") {
        assert_eq!(seconds_to_bytes(f(&case[0])), u(&case[1]), "{case}");
    }
    for case in list(&g, "meter") {
        assert_eq!(meter_fraction(f(&case[0])), f(&case[1]), "{case}");
    }
    for case in list(&g, "slideTimes") {
        assert_eq!(slide_event_t(f(&case[0])), f(&case[1]), "{case}");
    }
}

#[test]
fn labels_fractions_files_titles_platforms_and_settings() {
    let g = golden();
    for case in list(&g, "progress") {
        let fraction = transcript_fraction(&info(f(&case[1]), f(&case[0])));
        assert_eq!(fraction, opt_f(&case[2]), "{case}");
        assert_eq!(fraction.map(|x| js_round(x * 100.)), opt_f(&case[3]), "{case}");
    }
    for case in list(&g, "downloads") {
        let model = AsrModelInfo {
            id: "m".into(),
            label: "m".into(),
            size_bytes: 1,
            installed: false,
            downloading: Some(AsrDownload { received_bytes: u(&case[0]), total_bytes: u(&case[1]) }),
            error: None,
            recommended: false,
        };
        assert_eq!(download_fraction(&model), opt_f(&case[2]), "{case}");
    }
    for case in list(&g, "files") {
        assert_eq!(is_recording_file(s(&case[0]), s(&case[1])), case[2].as_bool().unwrap(), "{case}");
    }
    for case in list(&g, "titles") {
        assert_eq!(title_from_file_name(s(&case[0])), s(&case[1]), "{case}");
    }
    for case in list(&g, "platforms") {
        let platform = match detect_platform(s(&case[0]), u(&case[1]) as u32) {
            MicPlatform::Mac => "mac",
            MicPlatform::Windows => "windows",
            MicPlatform::Linux => "linux",
            MicPlatform::Ios => "ios",
            MicPlatform::Android => "android",
            MicPlatform::Other => "other",
        };
        assert_eq!(platform, s(&case[2]), "{case}");
    }
    for case in list(&g, "settings") {
        let got = parse_recording_settings(&case[0], s(&case[1]));
        let want = &case[2];
        assert_eq!(got.model.as_deref(), want["model"].as_str(), "{case}");
        assert_eq!(got.language.id(), s(&want["language"]), "{case}");
        assert_eq!(got.live_transcribe, want["liveTranscribe"].as_bool().unwrap(), "{case}");
    }
}
