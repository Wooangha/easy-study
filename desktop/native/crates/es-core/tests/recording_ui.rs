//! 녹음 tab logic (web/tests/recording-ui.test.ts; DESIGN §22): time ↔ segment ↔ slide mapping ("슬라이드 따라가기",
//! slide headers), the "여기부터 p.N" marker reducer, and the choices behind the copy (status badges, microphone
//! errors, uploads). The web test checked the Korean text; here the functions return which text, and es_i18n has the
//! words. Plus the panel, the recorder bar and the settings, which the web tested through the DOM or not at all.

use es_core::recording::labels::{
    AlignModel, AsrNotice, AsrProblem, DurationLine, FileProblem, LanguageLabel, MicError, MicPlatform, ModelHint, ModelState, StatusIcon,
    StatusText, StatusTitle, Tone, TranscriptionBlocker, Unavailable, ai_align_model_label, alignment_label, asr_notice, asr_problem,
    detect_platform, download_fraction, duration_line, effective_model, format_size, is_in_progress, is_recording_file, max_upload_size,
    mic_error, model_hint, model_option_label, recording_file_problem, recording_language_label, recording_status,
    recording_unavailable_reason, title_from_file_name, transcript_fraction, transcription_blocker,
};
use es_core::recording::markers::{
    MarkerAction, MarkerLabel, marker_at_segment, marker_label, markers_reducer, normalize_markers, parse_stored_markers, preview_markers,
    same_markers,
};
use es_core::recording::panel::{
    AlignButton, DetailMenuItem, LineMenuItem, MarkerEditor, RecordingList, SlideFollower, TranscriptMode, TranscriptView, active_segment_id,
    ai_align_provider, align_button, can_mark, detail_menu, line_marks, line_menu, playback_src, rename_title, selected_recording,
    transcript_view,
};
use es_core::recording::recorder::{
    BarTrouble, InterruptedRecording, LiveLine, RecordControl, RecorderPhase, RecorderSnapshot, TabBadge, busy_recording_of, record_control,
    speech_chip, start_refusal, StartRefusal, strip_view, tab_badge, recorded_at_for,
};
use es_core::recording::settings::{SettingsPatch, StoredRecordingSettings, parse_recording_settings};
use es_core::recording::timeline::{
    Span, format_clock, group_by_slide, groups_of_slide, past_loaded_end, recent_minutes, segment_index_at, slide_at_time, sort_segments, span,
    speech_seconds_by_slide, transcript_lag,
};
use es_core::recording::uploads::{PickedFile, UploadList, UploadOutcome, UploadResult, upload_outcome};
use es_core::types::{
    AlignmentKind, AlignmentMarker, AsrAcceleration, AsrDownload, AsrGpu, AsrModelInfo, AsrStatus, MAX_RECORDING_UPLOAD_BYTES, ModelOption,
    ProviderInfo, RecordingInfo, RecordingLanguage, RecordingPlayback, RecordingSource, RecordingStatus, TranscriptSegment, TranscriptStatus,
};
use serde_json::json;

fn seg(id: u64, start: f64, end: f64, slide: Option<u32>) -> TranscriptSegment {
    TranscriptSegment { id, start, end, text: format!("s{id}"), slide }
}

/// A lecture: slides 1, 2, an announcement (off-slide), back to 2, then a look back at 1 and on to 3.
fn lecture() -> Vec<TranscriptSegment> {
    vec![
        seg(0, 0.5, 4., Some(1)),
        seg(1, 4.2, 9., Some(1)),
        seg(2, 9.5, 15., Some(2)),
        seg(3, 15.2, 18., None),
        seg(4, 18.5, 25., Some(2)),
        seg(5, 26., 30., Some(1)),
        seg(6, 31., 40., Some(3)),
    ]
}

fn mk(t: f64, slide: Option<u32>) -> AlignmentMarker {
    AlignmentMarker { t, slide }
}

// ---------------------------------------------------------------------------
// time ↔ segment ↔ slide
// ---------------------------------------------------------------------------

#[test]
fn format_clock_and_span() {
    assert_eq!(format_clock(0.), "0:00");
    assert_eq!(format_clock(65.9), "1:05");
    assert_eq!(format_clock(3723.), "1:02:03");
    assert_eq!(format_clock(-4.), "0:00");
    assert_eq!(format_clock(f64::NAN), "0:00");
    // 45초, 3분 12초, 3분, 1시간 2분.
    assert_eq!(span(45.), Span::Seconds(45));
    assert_eq!(span(192.), Span::Minutes { minutes: 3, seconds: 12 });
    assert_eq!(span(180.), Span::Minutes { minutes: 3, seconds: 0 });
    assert_eq!(span(3720.), Span::Hours { hours: 1, minutes: 2 });
    assert_eq!(span(59.5), Span::Minutes { minutes: 1, seconds: 0 }, "rounded to the second");
    assert_eq!(span(f64::NAN), Span::Seconds(0));
}

#[test]
fn segment_index_at_the_last_segment_started_at_or_before_t() {
    let l = lecture();
    assert_eq!(segment_index_at(&l, 0.), None);
    assert_eq!(segment_index_at(&l, 0.5), Some(0));
    assert_eq!(segment_index_at(&l, 4.1), Some(0)); // between two segments
    assert_eq!(segment_index_at(&l, 12.), Some(2));
    assert_eq!(segment_index_at(&l, 1000.), Some(6));
    assert_eq!(segment_index_at(&[], 5.), None);
}

#[test]
fn slide_at_time_follows_the_discussed_slide_off_slide_speech_keeps_the_slide_before_it() {
    let l = lecture();
    assert_eq!(slide_at_time(&l, 0.), Some(1)); // before the first segment: where it will start
    assert_eq!(slide_at_time(&l, 10.), Some(2));
    assert_eq!(slide_at_time(&l, 16.), Some(2)); // the announcement
    assert_eq!(slide_at_time(&l, 27.), Some(1)); // looked back
    assert_eq!(slide_at_time(&l, 35.), Some(3));
    assert_eq!(slide_at_time(&[seg(0, 0., 3., None)], 1.), None);
    assert_eq!(slide_at_time(&[], 1.), None);
}

#[test]
fn group_by_slide_runs_for_the_slide_headers_groups_of_slide_keeps_each_return_apart() {
    let l = lecture();
    let groups: Vec<_> = group_by_slide(&l).iter().map(|g| (g.slide, g.start, g.segments.len())).collect();
    assert_eq!(
        groups,
        [(Some(1), 0.5, 2), (Some(2), 9.5, 1), (None, 15.2, 1), (Some(2), 18.5, 1), (Some(1), 26., 1), (Some(3), 31., 1)]
    );
    assert_eq!(groups_of_slide(&l, 1).iter().map(|g| g.start).collect::<Vec<_>>(), [0.5, 26.]);
    assert!(groups_of_slide(&l, 9).is_empty());
}

#[test]
fn sort_segments_and_speech_per_slide() {
    let l = lecture();
    let shuffled = [l[3].clone(), l[0].clone(), l[6].clone()];
    assert_eq!(sort_segments(&shuffled).iter().map(|s| s.id).collect::<Vec<_>>(), [0, 3, 6]);
    let secs = speech_seconds_by_slide(&l);
    let one = secs.iter().find(|(k, _)| *k == 1).unwrap().1;
    assert_eq!((one * 10.).round() / 10., 3.5 + 4.8 + 4.);
    assert!(!secs.iter().any(|(k, _)| *k == 0));
    assert_eq!(secs.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [1, 2, 3], "in the order the slides first appear");
}

#[test]
fn the_player_of_a_live_recording_is_reloaded_before_seeking_past_what_it_loaded() {
    assert!(past_loaded_end(186.45, 218.));
    assert!(past_loaded_end(186.45, 186.3), "the last moment: the end would come at once");
    assert!(!past_loaded_end(186.45, 120.));
    assert!(past_loaded_end(f64::NAN, 5.), "nothing loaded yet");
    assert!(past_loaded_end(f64::INFINITY, 5.));
}

#[test]
fn recent_minutes_for_the_composer_chip_and_the_transcript_lag() {
    assert_eq!(recent_minutes(0., 3), 0);
    assert_eq!(recent_minutes(20., 3), 1);
    assert_eq!(recent_minutes(61., 3), 2);
    assert_eq!(recent_minutes(3600., 3), 3);
    assert_eq!(recent_minutes(3600., 5), 5);
    assert_eq!(transcript_lag(100., 90.), 10.);
    assert_eq!(transcript_lag(90., 100.), 0.);
}

// ---------------------------------------------------------------------------
// "여기부터 p.N" markers
// ---------------------------------------------------------------------------

#[test]
fn add_keeps_them_sorted_the_same_place_is_replaced_by_the_newer_marker() {
    let mut m = markers_reducer(&[], &MarkerAction::Add { t: 30., slide: Some(4) }, None);
    m = markers_reducer(&m, &MarkerAction::Add { t: 10.123, slide: Some(2) }, None);
    m = markers_reducer(&m, &MarkerAction::Add { t: 30.2, slide: Some(5) }, None);
    assert_eq!(m, [mk(10.12, Some(2)), mk(30.2, Some(5))]);
    m = markers_reducer(&m, &MarkerAction::Add { t: 50., slide: None }, None);
    // 여기부터 슬라이드 밖 / 여기부터 p.2.
    assert_eq!(marker_label(&m[2]), MarkerLabel::OffSlide);
    assert_eq!(marker_label(&m[0]), MarkerLabel::Slide(2));
}

#[test]
fn remove_clear_set() {
    let m = normalize_markers(&[mk(5., Some(1)), mk(20., Some(2))], None);
    assert_eq!(markers_reducer(&m, &MarkerAction::Remove { t: 20.3 }, None), [mk(5., Some(1))]);
    assert_eq!(markers_reducer(&m, &MarkerAction::Remove { t: 12. }, None), m);
    assert!(markers_reducer(&m, &MarkerAction::Clear, None).is_empty());
    assert_eq!(
        markers_reducer(&[], &MarkerAction::Set(vec![mk(9., Some(3)), mk(1., Some(1))]), None),
        [mk(1., Some(1)), mk(9., Some(3))]
    );
}

#[test]
fn invalid_slides_and_times_are_refused() {
    let m = [mk(5., Some(1))];
    assert_eq!(markers_reducer(&m, &MarkerAction::Add { t: 9., slide: Some(0) }, None), m);
    assert_eq!(markers_reducer(&m, &MarkerAction::Add { t: f64::NAN, slide: Some(2) }, None), m);
    assert_eq!(markers_reducer(&m, &MarkerAction::Add { t: 9., slide: Some(43) }, Some(42)), m);
    assert_eq!(markers_reducer(&m, &MarkerAction::Add { t: -3., slide: Some(2) }, None), [mk(0., Some(2)), mk(5., Some(1))]);
    // A slide that is not a whole number cannot be written here; stored as one, it is dropped.
    assert_eq!(parse_stored_markers(&json!([{ "t": 9, "slide": 1.5 }])), []);
}

#[test]
fn same_markers_marker_at_segment_the_preview_and_stored_markers() {
    let l = lecture();
    let m = normalize_markers(&[mk(18.5, Some(3))], None);
    assert!(same_markers(&m, &[mk(18.5, Some(3))]));
    assert!(!same_markers(&m, &[mk(18.5, Some(4))]));
    assert_eq!(marker_at_segment(&m, &l[4]), Some(&mk(18.5, Some(3))));
    assert_eq!(marker_at_segment(&m, &l[5]), None);
    let preview = preview_markers(&l, &m);
    assert_eq!(preview[4].slide, Some(3));
    assert_eq!(preview[5].slide, Some(1)); // the server decides the rest
    assert_eq!(l[4].slide, Some(2)); // not changed
    assert_eq!(parse_stored_markers(&json!([{ "t": 3, "slide": null }, { "t": "x" }, 7])), [mk(3., None)]);
    assert_eq!(parse_stored_markers(&json!("nope")), []);
}

// ---------------------------------------------------------------------------
// Recording status
// ---------------------------------------------------------------------------

fn info() -> RecordingInfo {
    RecordingInfo {
        id: "rec-1".into(),
        doc_id: "doc-1".into(),
        title: "녹음".into(),
        source: RecordingSource::Upload,
        status: RecordingStatus::Ready,
        language: RecordingLanguage::Ko,
        detected_language: None,
        model: "large-v3-turbo-q5_0".into(),
        live_transcribe: true,
        created_at: "2026-09-27T00:00:00Z".into(),
        duration_sec: 200.,
        transcript_status: TranscriptStatus::Ready,
        transcribed_sec: 200.,
        alignment: AlignmentKind::Lexical,
        has_manual_markers: false,
        error: None,
        playback: Some(RecordingPlayback { url: "/x".into(), mime: "audio/mp4".into() }),
    }
}

#[test]
fn status_badges() {
    let b = recording_status(&RecordingInfo { status: RecordingStatus::Recording, ..info() });
    assert_eq!((b.text, b.tone, b.icon, b.title), (StatusText::Recording, Tone::Live, Some(StatusIcon::Live), None));
    let b = recording_status(&RecordingInfo { status: RecordingStatus::Paused, ..info() });
    assert_eq!((b.text, b.tone, b.icon), (StatusText::Paused, Tone::Warn, Some(StatusIcon::Paused)));
    let b = recording_status(&RecordingInfo { status: RecordingStatus::Converting, ..info() });
    assert_eq!((b.text, b.icon, b.title), (StatusText::Converting, Some(StatusIcon::Waiting), Some(StatusTitle::Converting)));
    let b = recording_status(&RecordingInfo { status: RecordingStatus::Error, error: Some("디코딩 실패".into()), ..info() });
    assert_eq!((b.icon, b.title), (Some(StatusIcon::Warning), Some(StatusTitle::Error("디코딩 실패".into()))));
    let running = RecordingInfo { transcript_status: TranscriptStatus::Running, transcribed_sec: 50., ..info() };
    assert_eq!(recording_status(&running).text, StatusText::TranscribingPercent(25));
    let unknown = RecordingInfo { transcript_status: TranscriptStatus::Running, duration_sec: 0., ..info() };
    assert_eq!(recording_status(&unknown).text, StatusText::Transcribing);
    let queued = recording_status(&RecordingInfo { transcript_status: TranscriptStatus::Queued, ..info() });
    assert_eq!((queued.text, queued.title), (StatusText::Queued, Some(StatusTitle::Queued)));
    let b = recording_status(&info());
    assert_eq!((b.text, b.tone, b.icon), (StatusText::Transcribed, Tone::Ok, Some(StatusIcon::Done)));
    assert_eq!(recording_status(&RecordingInfo { transcript_status: TranscriptStatus::Error, ..info() }).tone, Tone::Error);
    let b = recording_status(&RecordingInfo { transcript_status: TranscriptStatus::None, ..info() });
    assert_eq!((b.text, b.tone, b.icon), (StatusText::NotTranscribed, Tone::Muted, None));
}

#[test]
fn language_the_setting_or_for_auto_what_whisper_detected() {
    let lang = |language, detected: Option<&str>| {
        recording_language_label(&RecordingInfo { language, detected_language: detected.map(str::to_string), ..info() })
    };
    assert_eq!(lang(RecordingLanguage::Ko, None), LanguageLabel::Language(RecordingLanguage::Ko));
    assert_eq!(lang(RecordingLanguage::Auto, None), LanguageLabel::Language(RecordingLanguage::Auto));
    assert_eq!(lang(RecordingLanguage::Auto, Some("en")), LanguageLabel::AutoDetected("en".into()));
    assert_eq!(lang(RecordingLanguage::Auto, Some("")), LanguageLabel::Language(RecordingLanguage::Auto));
    assert_eq!(lang(RecordingLanguage::En, Some("ko")), LanguageLabel::Language(RecordingLanguage::En), "a forced language stays");
}

#[test]
fn progress_in_progress_duration_line_alignment_badge() {
    assert_eq!(transcript_fraction(&RecordingInfo { transcribed_sec: 300., ..info() }), Some(1.));
    assert_eq!(transcript_fraction(&RecordingInfo { duration_sec: 0., ..info() }), None);
    assert!(!is_in_progress(&info()));
    assert!(is_in_progress(&RecordingInfo { status: RecordingStatus::Converting, ..info() }));
    assert!(is_in_progress(&RecordingInfo { transcript_status: TranscriptStatus::Queued, ..info() }));
    assert_eq!(duration_line(&info()), DurationLine { total: "3:20".into(), transcribed: None });
    let live = RecordingInfo {
        status: RecordingStatus::Recording,
        source: RecordingSource::Live,
        transcript_status: TranscriptStatus::Running,
        transcribed_sec: 185.,
        ..info()
    };
    // 3:20 · 받아쓰기 3:05까지.
    assert_eq!(duration_line(&live), DurationLine { total: "3:20".into(), transcribed: Some("3:05".into()) });
    assert_eq!(alignment_label(AlignmentKind::None), None);
    assert_eq!(alignment_label(AlignmentKind::Llm), Some(AlignmentKind::Llm));
}

fn model(id: &str, label: &str, size: u64, installed: bool, recommended: bool) -> AsrModelInfo {
    AsrModelInfo { id: id.into(), label: label.into(), size_bytes: size, installed, downloading: None, error: None, recommended }
}

fn asr(acceleration: AsrAcceleration, models: Vec<AsrModelInfo>) -> AsrStatus {
    AsrStatus {
        engine_available: true,
        engine_version: None,
        reason: None,
        acceleration,
        gpu: None,
        gpu_error: None,
        ffmpeg_available: true,
        models,
    }
}

#[test]
fn models_the_chosen_one_else_the_recommended_one_sizes_download_progress_engine_problems() {
    let mut small = model("small-q5_1", "small", 190_085_487, false, false);
    small.downloading = Some(AsrDownload { received_bytes: 95_000_000, total_bytes: 190_000_000 });
    let status = asr(AsrAcceleration::Metal, vec![model("large-v3-turbo-q5_0", "turbo", 574_041_195, false, true), small]);
    assert_eq!(effective_model(Some(&status), Some("small-q5_1")).unwrap().id, "small-q5_1");
    assert_eq!(effective_model(Some(&status), Some("gone")).unwrap().id, "large-v3-turbo-q5_0");
    assert_eq!(effective_model(None, Some("x")), None);
    assert_eq!(format_size(574_041_195.), "574 MB");
    assert_eq!(format_size(4. * 1024f64.powi(3)), "4.3 GB");
    assert_eq!(format_size(0.), "0 MB");
    assert_eq!(format_size(1.), "1 MB");
    assert_eq!(max_upload_size(), format_size(MAX_RECORDING_UPLOAD_BYTES as f64));
    assert_eq!(download_fraction(&status.models[1]), Some(0.5));
    assert_eq!(download_fraction(&status.models[0]), None);
    assert_eq!(asr_problem(Some(&status), Some(&status.models[0])), None);
    let broken = AsrStatus { engine_available: false, reason: Some("whisper-cli 없음".into()), ..status.clone() };
    assert_eq!(asr_problem(Some(&broken), None), Some(AsrProblem::Engine(Some("whisper-cli 없음".into()))));
    assert_eq!(asr_problem(Some(&status), None), Some(AsrProblem::NoModel));
    assert_eq!(asr_problem(None, None), None);
}

#[test]
fn a_recording_that_just_started_says_when_it_cannot_be_transcribed_yet() {
    let status = asr(
        AsrAcceleration::Cpu,
        vec![model("large-v3-turbo-q5_0", "turbo", 574_041_195, true, false), model("small-q5_1", "small", 190_085_487, false, true)],
    );
    assert_eq!(transcription_blocker(&status, Some("large-v3-turbo-q5_0")), None);
    // small (190 MB): downloaded from the 녹음 tab.
    assert_eq!(
        transcription_blocker(&status, Some("small-q5_1")),
        Some(TranscriptionBlocker::Model { label: "small".into(), size: "190 MB".into() })
    );
    // An unknown model id (an older server): nothing to say about it.
    assert_eq!(transcription_blocker(&status, None), None);
    let broken = AsrStatus { engine_available: false, reason: Some("npm run setup:whisper".into()), ..status.clone() };
    assert_eq!(transcription_blocker(&broken, Some("small-q5_1")), Some(TranscriptionBlocker::Engine(Some("npm run setup:whisper".into()))));
    let missing = AsrStatus { engine_available: false, ..status };
    assert_eq!(transcription_blocker(&missing, None), Some(TranscriptionBlocker::Engine(None)));
}

#[test]
fn asr_settings_the_model_picker_the_notice_and_the_hints() {
    let mut turbo = model("large-v3-turbo-q5_0", "turbo", 574_041_195, false, true);
    turbo.error = Some("checksum".into());
    let small = model("small-q5_1", "small", 190_085_487, true, false);
    let mut status = asr(AsrAcceleration::Cpu, vec![turbo.clone(), small.clone()]);
    let label = model_option_label(&turbo);
    assert_eq!((label.size.as_str(), label.state, label.recommended), ("574 MB", ModelState::DownloadFailed, true));
    assert_eq!(model_option_label(&small).state, ModelState::Installed);
    assert_eq!(
        asr_notice(&status, None),
        Some(AsrNotice::NeedsModel { id: turbo.id.clone(), label: "turbo".into(), size: "574 MB".into(), error: Some("checksum".into()) })
    );
    assert_eq!(asr_notice(&status, Some("small-q5_1")), None);
    assert_eq!(model_hint(&status, None), Some(ModelHint::Cpu { label: "small".into(), size: "190 MB".into() }));
    assert_eq!(model_hint(&status, Some("small-q5_1")), None);
    status.acceleration = AsrAcceleration::Vulkan;
    assert_eq!(model_hint(&status, None), None);
    status.gpu = Some(AsrGpu { name: "Intel".into(), integrated: true });
    assert_eq!(model_hint(&status, None), Some(ModelHint::IntegratedGpu { label: "small".into(), size: "190 MB".into() }));
    status.models[0].downloading = Some(AsrDownload { received_bytes: 287_020_597, total_bytes: 574_041_194 });
    assert!(matches!(asr_notice(&status, None), Some(AsrNotice::Downloading { fraction, .. }) if fraction == 0.5));
}

#[test]
fn ai_alignment_names_the_model_the_server_will_use() {
    let provider = |default_model: &str, models: &[(&str, &str)]| ProviderInfo {
        id: "claude-code".into(),
        label: "Claude".into(),
        kind: "cli".into(),
        available: true,
        reason: None,
        version: None,
        models: models.iter().map(|(id, label)| ModelOption { id: (*id).into(), label: (*label).into(), description: None, efforts: None }).collect(),
        default_model: default_model.into(),
        efforts: None,
    };
    let claude = provider("", &[("", "기본값"), ("opus", "Opus"), ("claude-haiku-4-5", "Haiku 4.5")]);
    assert_eq!(ai_align_model_label(&claude), AlignModel::Model("Haiku 4.5".into()));
    assert_eq!(ai_align_model_label(&provider("gpt-5.5", &[("gpt-5.5", "GPT-5.5")])), AlignModel::Model("GPT-5.5".into()));
    assert_eq!(ai_align_model_label(&provider("", &[("", "기본값")])), AlignModel::Default);
    assert_eq!(ai_align_model_label(&provider("x", &[("CLAUDE-HAIKU", "H")])), AlignModel::Model("H".into()), "any case");
    // The form starts with the provider chosen for new sessions when it is available.
    let mut off = provider("", &[]);
    off.id = "codex".into();
    off.available = false;
    let list = [off, claude.clone()];
    assert_eq!(ai_align_provider(&list, Some("codex")).map(|p| p.id.as_str()), Some("claude-code"));
    assert_eq!(ai_align_provider(&list, Some("claude-code")).map(|p| p.id.as_str()), Some("claude-code"));
    assert_eq!(ai_align_provider(&list[..1], None), None);
}

// ---------------------------------------------------------------------------
// Microphone and origin
// ---------------------------------------------------------------------------

#[test]
fn microphone_errors_become_clear_messages() {
    assert_eq!(mic_error("NotAllowedError", "x", MicPlatform::Mac), MicError::NotAllowed(MicPlatform::Mac));
    assert_eq!(mic_error("NotAllowedError", "x", MicPlatform::Windows), MicError::NotAllowed(MicPlatform::Windows));
    assert_eq!(mic_error("SecurityError", "x", MicPlatform::Other), MicError::NotAllowed(MicPlatform::Other));
    assert_eq!(mic_error("NotFoundError", "x", MicPlatform::Linux), MicError::NotFound { linux: true });
    assert_eq!(mic_error("OverconstrainedError", "x", MicPlatform::Other), MicError::NotFound { linux: false });
    assert_eq!(mic_error("NotReadableError", "x", MicPlatform::Other), MicError::NotReadable);
    assert_eq!(mic_error("NotSupportedError", "", MicPlatform::Other), MicError::NotSupported);
    assert_eq!(mic_error("Weird", "x", MicPlatform::Other), MicError::Failed(Some("x".into())));
    assert_eq!(mic_error("", "", MicPlatform::Other), MicError::Failed(None));
}

#[test]
fn an_insecure_origin_explains_https_a_secure_one_with_everything_can_record() {
    assert_eq!(recording_unavailable_reason(true, true, true, "http://127.0.0.1:5180"), None);
    assert_eq!(
        recording_unavailable_reason(false, false, true, "http://study-pc.lan:5180"),
        Some(Unavailable::Insecure("http://study-pc.lan:5180".into()))
    );
    assert_eq!(recording_unavailable_reason(true, true, false, "o"), Some(Unavailable::NoAudioWorklet));
    assert_eq!(recording_unavailable_reason(true, false, false, "o"), Some(Unavailable::NoMediaDevices));
}

#[test]
fn platform_detection() {
    assert_eq!(detect_platform("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", 0), MicPlatform::Mac);
    assert_eq!(detect_platform("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", 5), MicPlatform::Ios); // iPadOS
    assert_eq!(detect_platform("Mozilla/5.0 (Windows NT 10.0; Win64; x64)", 0), MicPlatform::Windows);
    assert_eq!(detect_platform("Mozilla/5.0 (X11; Linux x86_64)", 0), MicPlatform::Linux);
    assert_eq!(detect_platform("Mozilla/5.0 (Linux; Android 14)", 0), MicPlatform::Android);
    assert_eq!(detect_platform("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)", 5), MicPlatform::Ios);
    assert_eq!(detect_platform("curl", 0), MicPlatform::Other);
}

// ---------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------

#[test]
fn audio_and_video_by_type_or_by_extension_when_the_type_is_empty() {
    assert!(is_recording_file("a.bin", "audio/mp4"));
    assert!(is_recording_file("a.bin", "VIDEO/quicktime"));
    assert!(is_recording_file("lecture.MOV", ""));
    assert!(is_recording_file("x.m4a", ""));
    assert!(is_recording_file("x.aif", ""));
    assert!(!is_recording_file("slides.pdf", "application/pdf"));
    assert!(!is_recording_file("x.txt", ""));
    assert!(!is_recording_file("m4a", ""));
    assert!(!is_recording_file("x.3g2", ""));
}

#[test]
fn refused_before_uploading_not_audio_empty_too_large() {
    assert_eq!(recording_file_problem("s.pdf", "application/pdf", 10), Some(FileProblem::NotAudio));
    assert_eq!(recording_file_problem("a.m4a", "", 0), Some(FileProblem::Empty));
    assert_eq!(recording_file_problem("a.m4a", "", MAX_RECORDING_UPLOAD_BYTES + 1), Some(FileProblem::TooLarge));
    assert_eq!(recording_file_problem("a.m4a", "", 1000), None);
    assert_eq!(title_from_file_name("3주차 강의.m4a"), "3주차 강의");
    assert_eq!(title_from_file_name(".m4a"), ".m4a");
    assert_eq!(title_from_file_name(" a .b.mp3"), "a .b");
    assert_eq!(title_from_file_name("no-extension."), "no-extension.");
}

#[test]
fn the_upload_list_the_badge_and_how_an_upload_ended() {
    let mut list = UploadList::default();
    let file = |name: &str, size| PickedFile { name: name.into(), mime: String::new(), size };
    let plan = list.add_files("doc-1", &[file("a.m4a", 300), file("b.pdf", 10), file("c.mp3", 100)]);
    assert_eq!(plan.accepted.iter().map(|(id, f)| (*id, f.name.as_str())).collect::<Vec<_>>(), [(1, "a.m4a"), (2, "c.mp3")]);
    assert_eq!(plan.refused.len(), 1);
    assert_eq!(plan.refused[0].1, FileProblem::NotAudio);
    list.add_files("doc-2", &[file("d.wav", 50)]);
    assert!(list.progress(1, 0.5));
    // (0.5 × 300 + 0 × 100) / 400 = 37.5 % → 38.
    assert_eq!(list.badge("doc-1"), Some((38, vec!["a.m4a", "c.mp3"])));
    assert_eq!(list.finish(1).map(|u| u.name), Some("a.m4a".into()));
    assert!(!list.progress(1, 1.));
    assert_eq!(list.badge("doc-1"), Some((0, vec!["c.mp3"])));
    assert_eq!(list.badge("doc-9"), None);
    assert_eq!(upload_outcome("3주차.m4a", UploadResult::Created), UploadOutcome::Uploaded { title: "3주차".into() });
    assert_eq!(upload_outcome("x", UploadResult::Aborted), UploadOutcome::Canceled);
    assert_eq!(upload_outcome("x", UploadResult::Http(413)), UploadOutcome::TooLarge);
    assert_eq!(upload_outcome("x", UploadResult::Http(500)), UploadOutcome::Failed);
}

// ---------------------------------------------------------------------------
// A live recording another device left running
// ---------------------------------------------------------------------------

#[test]
fn a_start_refused_with_409_names_the_recording_that_blocks_it() {
    let blocking = RecordingInfo {
        id: "rec-20260928-090000-abcd".into(),
        status: RecordingStatus::Recording,
        source: RecordingSource::Live,
        doc_id: "other-doc".into(),
        ..info()
    };
    let body = json!({ "error": "이미 녹음 중인 강의가 있습니다", "recording": blocking });
    assert_eq!(busy_recording_of(409, &body), Some(blocking.clone()));
    assert_eq!(busy_recording_of(409, &json!({ "error": "nope" })), None);
    assert_eq!(busy_recording_of(409, &json!({ "recording": { "id": 1 } })), None);
    assert_eq!(busy_recording_of(500, &json!({ "recording": blocking })), None);
    assert_eq!(start_refusal(RecorderPhase::Idle, false), None);
    assert_eq!(start_refusal(RecorderPhase::Stopping, false), Some(StartRefusal::StillSaving));
    assert_eq!(start_refusal(RecorderPhase::Stopping, true), Some(StartRefusal::AlreadyRecording));
    assert_eq!(start_refusal(RecorderPhase::Paused, false), Some(StartRefusal::AlreadyRecording));
}

// ---------------------------------------------------------------------------
// The recorder in the chrome (RecorderBar.tsx, LectureSpeech.tsx)
// ---------------------------------------------------------------------------

fn recording(doc: &str) -> RecorderSnapshot {
    RecorderSnapshot {
        phase: RecorderPhase::Recording,
        doc_id: Some(doc.into()),
        recording_id: Some("rec-1".into()),
        title: "녹음".into(),
        seconds: 125.,
        ..RecorderSnapshot::default()
    }
}

#[test]
fn a_new_item_carries_the_moment_of_this_devices_recording_of_its_lecture() {
    use es_core::types::RecordedAt;
    let rec = recording("doc-1");
    assert_eq!(recorded_at_for(&rec, 12.34567, "doc-1"), Some(RecordedAt { rid: "rec-1".into(), t: 12.346 }));
    let paused = RecorderSnapshot { phase: RecorderPhase::Paused, ..rec.clone() };
    assert_eq!(recorded_at_for(&paused, 3., "doc-1").map(|r| r.t), Some(3.));
    assert_eq!(recorded_at_for(&rec, 3., "doc-2"), None);
    assert_eq!(recorded_at_for(&rec, f64::NAN, "doc-1"), None);
    assert_eq!(recorded_at_for(&rec, -1., "doc-1"), None);
    for phase in [RecorderPhase::Idle, RecorderPhase::Starting, RecorderPhase::Stopping] {
        assert_eq!(recorded_at_for(&RecorderSnapshot { phase, ..rec.clone() }, 3., "doc-1"), None);
    }
    assert_eq!(recorded_at_for(&RecorderSnapshot { recording_id: None, ..rec }, 3., "doc-1"), None);
}

#[test]
fn the_record_control_start_starting_running_with_its_trouble_stopping() {
    let idle = RecorderSnapshot::default();
    assert_eq!(record_control(&idle, None), RecordControl::Hidden);
    assert_eq!(record_control(&idle, Some("doc-1")), RecordControl::Start);
    let mut rec = recording("doc-1");
    assert_eq!(record_control(&rec, Some("doc-1")), RecordControl::Running { paused: false, other_doc: None, trouble: None });
    rec.offline = true;
    rec.unsent_seconds = 75.;
    assert_eq!(
        record_control(&rec, Some("doc-2")),
        RecordControl::Running {
            paused: false,
            other_doc: Some("doc-1".into()),
            trouble: Some(BarTrouble::Offline(Span::Minutes { minutes: 1, seconds: 15 }))
        }
    );
    rec.auth_required = true;
    rec.phase = RecorderPhase::Paused;
    assert!(matches!(record_control(&rec, None), RecordControl::Running { paused: true, trouble: Some(BarTrouble::LoginToContinue), .. }));
    rec.phase = RecorderPhase::Stopping;
    assert_eq!(record_control(&rec, Some("doc-1")), RecordControl::Stopping { other_doc: None });
}

#[test]
fn the_strip_interrupted_recordings_while_idle_the_live_transcript_while_recording() {
    let mut idle = RecorderSnapshot::default();
    assert_eq!(strip_view(&idle, &[], 0., false, false), None);
    idle.interrupted.push(InterruptedRecording {
        id: "rec-0".into(),
        doc_id: "doc-1".into(),
        title: "어제".into(),
        seconds: 600.,
        unsent_seconds: 12.,
        live_transcribe: true,
    });
    let view = strip_view(&idle, &[], 0., false, false).unwrap();
    assert_eq!(view.interrupted.len(), 1);
    assert_eq!(view.interrupted[0].unsent, Some(Span::Seconds(12)));
    assert_eq!(view.live, None);

    let rec = recording("doc-1");
    let segments: Vec<_> = (0..6).map(|i| seg(i, i as f64 * 10., i as f64 * 10. + 9., Some(1))).collect();
    let view = strip_view(&rec, &[], 0., false, true).unwrap();
    assert_eq!(view.live.as_ref().unwrap().line, LiveLine::WaitingFirst);
    assert!(view.ios_keep_open);
    assert!(view.interrupted.is_empty(), "only while idle");
    let view = strip_view(&rec, &segments, 100., false, false).unwrap();
    let live = view.live.unwrap();
    assert_eq!(live.line, LiveLine::Behind(Span::Seconds(25)));
    assert_eq!(live.lines.iter().map(|s| s.id).collect::<Vec<_>>(), [2, 3, 4, 5]);
    let view = strip_view(&rec, &segments, 121., true, false).unwrap();
    let live = view.live.unwrap();
    assert_eq!(live.line, LiveLine::NearlyLive);
    assert_eq!(live.lines.iter().map(|s| s.id).collect::<Vec<_>>(), [5]);
    let off = RecorderSnapshot { live_transcribe: false, persistent: false, ..rec };
    let view = strip_view(&off, &segments, 0., false, false).unwrap();
    assert_eq!(view.live.as_ref().unwrap().line, LiveLine::AfterStop);
    assert!(view.live.unwrap().lines.is_empty());
    assert!(view.not_persistent);
}

#[test]
fn the_composer_chip_and_the_tab_badge() {
    let rec = recording("doc-1");
    let chip = speech_chip(&rec, "doc-1", true, 0.).unwrap();
    assert_eq!((chip.minutes, chip.paused), (3, false));
    assert_eq!(speech_chip(&rec, "doc-2", true, 0.), None);
    assert_eq!(speech_chip(&rec, "doc-1", false, 0.), None, "nothing transcribed yet");
    let paused = RecorderSnapshot { phase: RecorderPhase::Paused, paused_at: Some(1000.), ..rec.clone() };
    assert!(speech_chip(&paused, "doc-1", true, 2000.).unwrap().paused);
    assert_eq!(speech_chip(&paused, "doc-1", true, 1000. + 600_000.), None, "paused too long");
    assert_eq!(tab_badge(&rec, "doc-1", Some(4)), Some(TabBadge::Rec));
    assert_eq!(tab_badge(&paused, "doc-1", None), Some(TabBadge::Paused));
    assert_eq!(tab_badge(&rec, "doc-2", Some(4)), Some(TabBadge::Count(4)));
    assert_eq!(tab_badge(&rec, "doc-2", Some(0)), None);
}

// ---------------------------------------------------------------------------
// The 녹음 tab (RecordingsPanel.tsx, Transcript.tsx, useRecordings, useMarkers)
// ---------------------------------------------------------------------------

#[test]
fn the_list_answers_for_another_lecture_or_an_older_request_are_dropped_it_polls_while_something_runs() {
    let mut list = RecordingList::default();
    list.set_doc(Some("doc-1"));
    let old = list.begin_refresh();
    let new = list.begin_refresh();
    assert!(!list.refreshed("doc-1", old, vec![info()]));
    assert!(list.refreshed("doc-1", new, vec![info()]));
    assert_eq!(list.list().map(<[_]>::len), Some(1));
    assert!(!list.should_poll(true));
    list.patch(&RecordingInfo { status: RecordingStatus::Converting, ..info() });
    assert!(list.should_poll(true));
    assert!(!list.should_poll(false));
    list.set_doc(Some("doc-2"));
    assert_eq!(list.list(), None);
    list.failed("doc-2", "HTTP 500".into());
    assert_eq!(list.error(), Some("HTTP 500"));
    list.set_doc(Some("doc-1"));
    assert_eq!(list.error(), None);
    list.remove_locally("rec-1");
    assert_eq!(list.list().map(<[_]>::len), Some(0));
}

#[test]
fn the_detail_player_source_active_line_following_slides_buttons_and_menu() {
    let l = lecture();
    assert_eq!(selected_recording(&[info()], Some("gone")).map(|r| r.id.as_str()), Some("rec-1"));
    assert_eq!(playback_src("/a/b.wav", 0), "/a/b.wav");
    assert_eq!(playback_src("/a/b.wav", 2), "/a/b.wav?v=2");
    assert_eq!(playback_src("/a/b.wav?lang=ko", 1), "/a/b.wav?lang=ko&v=1");
    assert_eq!(active_segment_id(&l, 12.), Some(2));
    assert_eq!(active_segment_id(&l, 41.5), Some(6));
    assert_eq!(active_segment_id(&l, 43.), None, "2 s past the last line's end");
    assert_eq!(active_segment_id(&l, 0.), None);
    let mut follow = SlideFollower::default();
    assert_eq!(follow.update(true, true, &l, 10., 1), Some(2));
    assert_eq!(follow.update(true, true, &l, 12., 1), None, "followed once");
    assert_eq!(follow.update(true, true, &l, 27., 2), Some(1));
    assert_eq!(follow.update(false, true, &l, 35., 1), None);
    assert_eq!(follow.update(true, true, &l, 35., 3), None, "already shown");
    assert_eq!(rename_title("  새 이름 ", "녹음"), Some("새 이름".into()));
    assert_eq!(rename_title(" 녹음", "녹음"), None);
    assert_eq!(rename_title("  ", "녹음"), None);
    assert!(can_mark(&l, false, &info()));
    assert!(!can_mark(&l, true, &info()));
    assert!(!can_mark(&[], false, &info()));
    assert_eq!(align_button(&info(), false), AlignButton::Ready);
    assert_eq!(align_button(&info(), true), AlignButton::Aligning);
    assert_eq!(align_button(&RecordingInfo { status: RecordingStatus::Recording, ..info() }, false), AlignButton::AfterTranscript);
    let idle = RecorderSnapshot::default();
    let live = RecordingInfo { status: RecordingStatus::Recording, ..info() };
    assert_eq!(detail_menu(&live, &idle, &[]), [DetailMenuItem::Finish, DetailMenuItem::Rename, DetailMenuItem::Delete]);
    assert_eq!(
        detail_menu(&live, &recording("doc-1"), &[mk(1., Some(1))]),
        [DetailMenuItem::Rename, DetailMenuItem::ClearMarkers, DetailMenuItem::Delete]
    );
}

#[test]
fn the_transcript_groups_the_empty_slide_and_the_line_marks() {
    let l = lecture();
    assert_eq!(transcript_view(&[], TranscriptMode::All, 1, 10, true), TranscriptView::Empty { live: true });
    assert!(matches!(transcript_view(&l, TranscriptMode::All, 1, 10, false), TranscriptView::Groups(g) if g.len() == 6));
    assert!(matches!(transcript_view(&l, TranscriptMode::Current, 1, 10, false), TranscriptView::Groups(g) if g.len() == 2));
    assert_eq!(
        transcript_view(&l, TranscriptMode::Current, 1, 1, false),
        TranscriptView::Groups(groups_of_slide(&l, 1))
    );
    assert_eq!(transcript_view(&l, TranscriptMode::Current, 9, 9, false), TranscriptView::NoneOnSlide { prev: Some(8), next: None, next_label: 9 });
    assert_eq!(TranscriptMode::parse(&json!("current")), TranscriptMode::Current);
    assert_eq!(TranscriptMode::parse(&json!(3)), TranscriptMode::All);
    let markers = [mk(18.5, Some(3))];
    let marks = line_marks(&markers, &l[4], 3);
    assert_eq!((marks.marker, marks.mark_here), (Some(&markers[0]), false), "the line already starts that slide");
    assert!(line_marks(&markers, &l[4], 4).mark_here);
    assert_eq!(line_menu(Some(&markers[0])), [LineMenuItem::PlayFromHere, LineMenuItem::MarkOff, LineMenuItem::RemoveMarker(MarkerLabel::Slide(3))]);
    assert_eq!(line_menu(None).len(), 2);
}

#[test]
fn the_marker_editor_sends_each_edit_whole_and_puts_the_list_back_when_it_fails() {
    let mut e = MarkerEditor::new(None, &json!([{ "t": 9, "slide": 2 }]));
    assert_eq!(e.markers(), [mk(9., Some(2))]);
    assert_eq!(e.apply(&MarkerAction::Add { t: 9.001, slide: Some(2) }, 10), None, "the same list: nothing to send");
    assert_eq!(e.apply(&MarkerAction::Add { t: 9., slide: Some(11) }, 10), None, "past the last slide: refused");
    let put = e.apply(&MarkerAction::Add { t: 20., slide: Some(3) }, 10).unwrap();
    assert!(e.pending());
    assert_eq!(put.markers, [mk(9., Some(2)), mk(20., Some(3))]);
    e.failed(put);
    assert!(!e.pending());
    assert_eq!(e.markers(), [mk(9., Some(2))]);
    let put = e.apply(&MarkerAction::Clear, 10).unwrap();
    assert_eq!(e.saved(&put), None, "an empty list removes the setting");
    assert_eq!(e.server_markers(&[mk(30., Some(4)), mk(1., None)]), Some(vec![mk(1., None), mk(30., Some(4))]));
    let from_server = MarkerEditor::new(Some(&[mk(5., Some(1))]), &json!([{ "t": 9, "slide": 2 }]));
    assert_eq!(from_server.markers(), [mk(5., Some(1))], "the server's list wins");
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[test]
fn settings_every_field_checked_a_language_never_chosen_follows_the_ui() {
    let s = parse_recording_settings(&json!(null), "ko");
    assert_eq!((s.model, s.language, s.live_transcribe), (None, RecordingLanguage::Ko, true));
    assert_eq!(parse_recording_settings(&json!({}), "en").language, RecordingLanguage::En);
    let s = parse_recording_settings(&json!({ "model": "small-q5_1", "language": "auto", "liveTranscribe": false }), "ko");
    assert_eq!((s.model.as_deref(), s.language, s.live_transcribe), (Some("small-q5_1"), RecordingLanguage::Auto, false));
    let s = parse_recording_settings(&json!({ "model": "", "language": "de", "liveTranscribe": "no" }), "ko");
    assert_eq!((s.model, s.language, s.live_transcribe), (None, RecordingLanguage::Ko, true));
    assert_eq!(parse_recording_settings(&json!({ "model": "m".repeat(101) }), "ko").model, None);
    assert_eq!(parse_recording_settings(&json!({ "model": "가".repeat(100) }), "ko").model.map(|m| m.chars().count()), Some(100));
    let stored = StoredRecordingSettings::default();
    let changed = stored.apply(&SettingsPatch { model: Some(Some("turbo".into())), ..SettingsPatch::default() });
    assert_eq!(changed.language, None, "only a language chosen here is stored");
    assert_eq!(changed.to_value(), json!({ "model": "turbo", "language": null, "liveTranscribe": true }));
    let chosen = changed.apply(&SettingsPatch { language: Some(RecordingLanguage::En), model: Some(None), ..SettingsPatch::default() });
    assert_eq!(chosen.resolve("ko").language, RecordingLanguage::En);
    assert_eq!(chosen.model, None);
}
