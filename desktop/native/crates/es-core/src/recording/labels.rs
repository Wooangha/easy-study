//! The small decisions of the recording UI (web/src/lib/recording/labels.ts and the pure parts of
//! components/recording/AsrSettings.tsx; DESIGN §22): status badges, progress, the model a recording uses and why
//! transcription cannot run, microphone errors, which files can be uploaded. The texts are es_i18n recording.*: here
//! only which one, and the values in it (clocks and sizes are the same in every language).

use crate::ink::js_round;
use crate::js_number::js_to_fixed;
use crate::types::{
    AlignmentKind, AsrAcceleration, AsrModelInfo, AsrStatus, MAX_RECORDING_UPLOAD_BYTES, ProviderInfo, RecordingInfo, RecordingLanguage,
    RecordingStatus, TranscriptStatus,
};

use super::js_trim;
use super::timeline::format_clock;

/// The colour of a status badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Live,
    Running,
    Ok,
    Warn,
    Error,
    Muted,
}

/// A live recording that still takes audio (isLive).
pub fn is_live(status: RecordingStatus) -> bool {
    matches!(status, RecordingStatus::Recording | RecordingStatus::Paused)
}

/// Something still happens to it on the server: recording, conversion, transcription (isInProgress).
pub fn is_in_progress(info: &RecordingInfo) -> bool {
    is_live(info.status)
        || info.status == RecordingStatus::Converting
        || matches!(info.transcript_status, TranscriptStatus::Queued | TranscriptStatus::Running)
}

/// The share of the audio transcribed (0..1), or None while the length is unknown (transcriptFraction).
pub fn transcript_fraction(info: &RecordingInfo) -> Option<f64> {
    // !(durationSec > 0): NaN too.
    if info.duration_sec.is_nan() || info.duration_sec <= 0. {
        return None;
    }
    let f = info.transcribed_sec / info.duration_sec;
    Some(if f.is_nan() { f } else { f.clamp(0., 1.) })
}

/// The icon drawn before a status badge's text (the text itself has none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusIcon {
    /// A solid dot.
    Live,
    /// Solid.
    Paused,
    /// An hourglass.
    Waiting,
    /// A warning triangle.
    Warning,
    /// A check mark.
    Done,
}

/// The text of a status badge: es_i18n recording.status.*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusText {
    Recording,
    Paused,
    Converting,
    Error,
    Queued,
    /// transcribing (the share is unknown).
    Transcribing,
    /// transcribingPercent(N).
    TranscribingPercent(u32),
    Transcribed,
    TranscriptFailed,
    NotTranscribed,
}

/// The tooltip of a status badge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusTitle {
    /// recording.status.convertingTitle.
    Converting,
    /// recording.status.queuedTitle.
    Queued,
    /// The recording's error, as the server wrote it.
    Error(String),
}

/// The status badge of a recording (RecordingStatus of labels.ts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusBadge {
    pub text: StatusText,
    pub tone: Tone,
    pub icon: Option<StatusIcon>,
    pub title: Option<StatusTitle>,
}

/// The status badge of a recording in the list (recordingStatus).
pub fn recording_status(info: &RecordingInfo) -> StatusBadge {
    let badge = |text, tone, icon, title| StatusBadge { text, tone, icon, title };
    let error = || info.error.clone().map(StatusTitle::Error);
    match info.status {
        RecordingStatus::Recording => return badge(StatusText::Recording, Tone::Live, Some(StatusIcon::Live), None),
        RecordingStatus::Paused => return badge(StatusText::Paused, Tone::Warn, Some(StatusIcon::Paused), None),
        RecordingStatus::Converting => {
            return badge(StatusText::Converting, Tone::Running, Some(StatusIcon::Waiting), Some(StatusTitle::Converting));
        }
        RecordingStatus::Error => return badge(StatusText::Error, Tone::Error, Some(StatusIcon::Warning), error()),
        RecordingStatus::Ready => {}
    }
    match info.transcript_status {
        TranscriptStatus::Queued => badge(StatusText::Queued, Tone::Running, Some(StatusIcon::Waiting), Some(StatusTitle::Queued)),
        TranscriptStatus::Running => {
            let text = match transcript_fraction(info) {
                None => StatusText::Transcribing,
                Some(f) => StatusText::TranscribingPercent(js_round(f * 100.) as u32),
            };
            badge(text, Tone::Running, Some(StatusIcon::Waiting), None)
        }
        TranscriptStatus::Ready => badge(StatusText::Transcribed, Tone::Ok, Some(StatusIcon::Done), None),
        TranscriptStatus::Error => badge(StatusText::TranscriptFailed, Tone::Error, Some(StatusIcon::Warning), error()),
        TranscriptStatus::None => badge(StatusText::NotTranscribed, Tone::Muted, None, None),
    }
}

/// How the slides were assigned (alignmentLabel): es_i18n recording.alignment.timeline / lexical / llm and their
/// *Title tooltips; None ('none') shows no badge.
pub fn alignment_label(kind: AlignmentKind) -> Option<AlignmentKind> {
    (kind != AlignmentKind::None).then_some(kind)
}

/// The model "AI 정밀 정렬" runs on with a provider (aiAlignModelLabel; the request names none, so the server picks it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlignModel {
    /// A model's label: a Haiku model when the provider has one, else the provider's default.
    Model(String),
    /// The default has no name of its own: recording.defaultModel.
    Default,
}

pub fn ai_align_model_label(provider: &ProviderInfo) -> AlignModel {
    if let Some(haiku) = provider.models.iter().find(|m| m.id.to_ascii_lowercase().contains("haiku")) {
        return AlignModel::Model(haiku.label.clone());
    }
    match provider.models.iter().find(|m| m.id == provider.default_model) {
        Some(m) if !m.id.is_empty() => AlignModel::Model(m.label.clone()),
        _ => AlignModel::Default,
    }
}

/// The length of a recording (durationLine): "1:02:03", or for a live recording transcribed as it goes
/// recording.durationLive(total, transcribed): "12:34 · 받아쓰기 11:50까지".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurationLine {
    pub total: String,
    pub transcribed: Option<String>,
}

pub fn duration_line(info: &RecordingInfo) -> DurationLine {
    let live = is_live(info.status) && info.live_transcribe && info.transcript_status != TranscriptStatus::None;
    DurationLine { total: format_clock(info.duration_sec), transcribed: live.then(|| format_clock(info.transcribed_sec)) }
}

/// The lecture languages a new recording can use, in the order the settings offer them (recording.languages.*).
pub const RECORDING_LANGUAGES: [RecordingLanguage; 3] = [RecordingLanguage::Ko, RecordingLanguage::En, RecordingLanguage::Auto];

/// The languages whisper reports that have a name (recording.detectedLanguages.*); others are shown as their code.
pub const NAMED_DETECTED_LANGUAGES: [&str; 4] = ["ko", "en", "ja", "zh"];

/// The language of a recording (recordingLanguageLabel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageLabel {
    /// recording.languages[language].
    Language(RecordingLanguage),
    /// An 'auto' recording once whisper found its language: recording.autoDetected(name) — "자동 감지 (영어)", with
    /// recording.detectedLanguages[code] when NAMED_DETECTED_LANGUAGES has it, else the code.
    AutoDetected(String),
}

pub fn recording_language_label(info: &RecordingInfo) -> LanguageLabel {
    match &info.detected_language {
        Some(code) if info.language == RecordingLanguage::Auto && !code.is_empty() => LanguageLabel::AutoDetected(code.clone()),
        _ => LanguageLabel::Language(info.language),
    }
}

/// "574 MB", "1.2 GB" (decimal, like download sizes are quoted; formatSize).
pub fn format_size(bytes: f64) -> String {
    if bytes.is_nan() || bytes <= 0. {
        return "0 MB".into();
    }
    if bytes >= 1e9 {
        return format!("{} GB", js_to_fixed(bytes / 1e9, 1));
    }
    format!("{} MB", js_round(bytes / 1e6).max(1.))
}

/// The model a new recording will use (effectiveModel): the chosen one if the server knows it, else the recommended
/// one, else an installed one, else the first.
pub fn effective_model<'a>(status: Option<&'a AsrStatus>, chosen: Option<&str>) -> Option<&'a AsrModelInfo> {
    let models = &status?.models;
    models
        .iter()
        .find(|m| Some(m.id.as_str()) == chosen)
        .or_else(|| models.iter().find(|m| m.recommended))
        .or_else(|| models.iter().find(|m| m.installed))
        .or_else(|| models.first())
}

/// The download progress of a model (0..1), or None when it is not downloading (downloadFraction).
pub fn download_fraction(model: &AsrModelInfo) -> Option<f64> {
    let d = model.downloading?;
    Some(if d.total_bytes > 0 { (d.received_bytes as f64 / d.total_bytes as f64).min(1.) } else { 0. })
}

/// Why transcription cannot run right now (asrProblem, shown above the list).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AsrProblem {
    /// The engine is unavailable: the server's reason, else recording.asr.engineMissing.
    Engine(Option<String>),
    /// recording.asr.noModel.
    NoModel,
}

pub fn asr_problem(status: Option<&AsrStatus>, model: Option<&AsrModelInfo>) -> Option<AsrProblem> {
    let status = status?;
    if !status.engine_available {
        return Some(AsrProblem::Engine(status.reason.clone()));
    }
    model.is_none().then_some(AsrProblem::NoModel)
}

/// Why a recording that just started will not be transcribed yet (transcriptionBlocker; the recording itself goes on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptionBlocker {
    /// recording.asr.blockedEngine(the server's reason, else engineMissing).
    Engine(Option<String>),
    /// recording.asr.blockedModel(label, size): the model is downloaded on first use; the transcription waits for it.
    Model { label: String, size: String },
}

pub fn transcription_blocker(status: &AsrStatus, model_id: Option<&str>) -> Option<TranscriptionBlocker> {
    if !status.engine_available {
        return Some(TranscriptionBlocker::Engine(status.reason.clone()));
    }
    let model = status.models.iter().find(|m| Some(m.id.as_str()) == model_id)?;
    (!model.installed).then(|| TranscriptionBlocker::Model { label: model.label.clone(), size: format_size(model.size_bytes as f64) })
}

// ---------------------------------------------------------------------------
// Speech recognition settings (AsrSettings.tsx)
// ---------------------------------------------------------------------------

/// The state of a model in the model picker: recording.asrSettings.installed / downloading / downloadFailed /
/// needsDownload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelState {
    Installed,
    Downloading,
    DownloadFailed,
    NeedsDownload,
}

/// An option of the model picker (modelOptionLabel): "turbo · 574 MB · 설치됨 · 추천", the parts joined with " · ".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOptionLabel {
    pub label: String,
    pub size: String,
    pub state: ModelState,
    /// recording.asrSettings.recommended.
    pub recommended: bool,
}

pub fn model_option_label(m: &AsrModelInfo) -> ModelOptionLabel {
    let state = if m.installed {
        ModelState::Installed
    } else if m.downloading.is_some() {
        ModelState::Downloading
    } else if m.error.as_deref().is_some_and(|e| !e.is_empty()) {
        ModelState::DownloadFailed
    } else {
        ModelState::NeedsDownload
    };
    ModelOptionLabel { label: m.label.clone(), size: format_size(m.size_bytes as f64), state, recommended: m.recommended }
}

/// What the engine runs on (accelerationLabel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccelerationLabel {
    /// recording.asrSettings.accelMetal.
    Metal,
    /// accelVulkan, then " · " and the GPU's name when known.
    Vulkan(Option<String>),
    /// "CPU".
    Cpu,
    /// cpuAfterGpuError, with the GPU's error as the tooltip.
    CpuAfterGpuError(String),
}

pub fn acceleration_label(status: &AsrStatus) -> AccelerationLabel {
    match status.acceleration {
        AsrAcceleration::Metal => AccelerationLabel::Metal,
        AsrAcceleration::Vulkan => AccelerationLabel::Vulkan(status.gpu.as_ref().map(|g| g.name.clone()).filter(|n| !n.is_empty())),
        AsrAcceleration::Cpu => match status.gpu_error.as_ref().filter(|e| !e.is_empty()) {
            Some(e) => AccelerationLabel::CpuAfterGpuError(e.clone()),
            None => AccelerationLabel::Cpu,
        },
    }
}

/// The notice above the recordings (AsrNotice): an engine problem, or the model to download.
#[derive(Clone, Debug, PartialEq)]
pub enum AsrNotice {
    /// asrProblem, with recording.asrSettings.problemHint.
    Problem(AsrProblem),
    /// downloadingModel(label, received, total) with the progress and downloadingHint.
    Downloading { label: String, received: String, total: String, fraction: f64 },
    /// needsModel(label, size), lastDownloadFailed(error) when the last try failed, and the download / downloadAgain
    /// button with the size, then modelStaysLocal.
    NeedsModel { id: String, label: String, size: String, error: Option<String> },
}

/// The notice for the model this device chose (`chosen`: RecordingSettings.model); None when there is nothing to say.
/// (No status yet: the app shows recording.asrSettings.statusFailed with the error, if loading it failed.)
pub fn asr_notice(status: &AsrStatus, chosen: Option<&str>) -> Option<AsrNotice> {
    let model = effective_model(Some(status), chosen);
    if let Some(problem) = asr_problem(Some(status), model) {
        return Some(AsrNotice::Problem(problem));
    }
    let model = model.filter(|m| !m.installed)?;
    if let (Some(fraction), Some(d)) = (download_fraction(model), model.downloading) {
        return Some(AsrNotice::Downloading {
            label: model.label.clone(),
            received: format_size(d.received_bytes as f64),
            total: format_size(d.total_bytes as f64),
            fraction,
        });
    }
    Some(AsrNotice::NeedsModel {
        id: model.id.clone(),
        label: model.label.clone(),
        size: format_size(model.size_bytes as f64),
        error: model.error.clone().filter(|e| !e.is_empty()),
    })
}

/// A hint under the model picker: a smaller model is faster here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelHint {
    /// recording.asrSettings.cpuHint(label, size): transcribing without GPU acceleration.
    Cpu { label: String, size: String },
    /// integratedGpuHint(label, size): on built-in graphics.
    IntegratedGpu { label: String, size: String },
}

/// The hint for the model a new recording uses, if any (AsrSettings): a smaller model exists and the chosen one is not
/// already a "small" one.
pub fn model_hint(status: &AsrStatus, chosen: Option<&str>) -> Option<ModelHint> {
    let model = effective_model(Some(status), chosen)?;
    let small = status.models.iter().find(|m| m.id != model.id && m.size_bytes < model.size_bytes)?;
    if model.id.starts_with("small") {
        return None;
    }
    let (label, size) = (small.label.clone(), format_size(small.size_bytes as f64));
    match status.acceleration {
        AsrAcceleration::Cpu => Some(ModelHint::Cpu { label, size }),
        AsrAcceleration::Vulkan if status.gpu.as_ref().is_some_and(|g| g.integrated) => Some(ModelHint::IntegratedGpu { label, size }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Microphone
// ---------------------------------------------------------------------------

/// Where the microphone permission lives (recording.mic.privacySetting.*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicPlatform {
    Mac,
    Windows,
    Linux,
    Ios,
    Android,
    Other,
}

impl MicPlatform {
    /// The platform this app was built for.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            MicPlatform::Mac
        } else if cfg!(target_os = "windows") {
            MicPlatform::Windows
        } else if cfg!(target_os = "linux") {
            MicPlatform::Linux
        } else {
            MicPlatform::Other
        }
    }
}

fn has(haystack: &str, needle: &str) -> bool {
    haystack.to_ascii_lowercase().contains(&needle.to_ascii_lowercase())
}

/// The platform of a browser's user agent (detectPlatform; an iPad says Macintosh with touch points).
pub fn detect_platform(user_agent: &str, max_touch_points: u32) -> MicPlatform {
    let any = |words: &[&str]| words.iter().any(|w| has(user_agent, w));
    if any(&["iPhone", "iPad", "iPod"]) || (has(user_agent, "Macintosh") && max_touch_points > 1) {
        MicPlatform::Ios
    } else if any(&["Android"]) {
        MicPlatform::Android
    } else if any(&["Mac OS X", "Macintosh"]) {
        MicPlatform::Mac
    } else if any(&["Windows"]) {
        MicPlatform::Windows
    } else if any(&["Linux", "X11"]) {
        MicPlatform::Linux
    } else {
        MicPlatform::Other
    }
}

/// A microphone failure (micErrorMessage): es_i18n recording.mic.*.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MicError {
    /// notAllowed(privacySetting[platform]); on the Mac followed by " " and notAllowedMac (the permission is kept per
    /// signature: after an update it can show "on" and still deny, DESIGN §24).
    NotAllowed(MicPlatform),
    /// notFound, or notFoundLinux (also names the audio server).
    NotFound { linux: bool },
    /// notReadable: another app holds it.
    NotReadable,
    /// notSupported.
    NotSupported,
    /// failedDetail(detail), or failed without one.
    Failed(Option<String>),
}

/// The failure of a microphone start by the error's name (the web client's DOMException names; the app maps its own
/// errors to them) and message.
pub fn mic_error(name: &str, detail: &str, platform: MicPlatform) -> MicError {
    match name {
        "NotAllowedError" | "PermissionDeniedError" | "SecurityError" => MicError::NotAllowed(platform),
        "NotFoundError" | "DevicesNotFoundError" | "OverconstrainedError" | "ConstraintNotSatisfiedError" => {
            MicError::NotFound { linux: platform == MicPlatform::Linux }
        }
        "NotReadableError" | "TrackStartError" | "AbortError" => MicError::NotReadable,
        "NotSupportedError" => MicError::NotSupported,
        _ => MicError::Failed((!detail.is_empty()).then(|| detail.to_string())),
    }
}

/// Why a page cannot record at all (recordingUnavailableReason; a browser hides the microphone from pages that are not
/// a secure context). The app records itself: only a browser page asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// recording.unavailable.insecure(origin).
    Insecure(String),
    NoMediaDevices,
    NoAudioWorklet,
}

pub fn recording_unavailable_reason(secure_context: bool, media_devices: bool, audio_worklet: bool, origin: &str) -> Option<Unavailable> {
    if !secure_context {
        Some(Unavailable::Insecure(origin.to_string()))
    } else if !media_devices {
        Some(Unavailable::NoMediaDevices)
    } else if !audio_worklet {
        Some(Unavailable::NoAudioWorklet)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Uploads
// ---------------------------------------------------------------------------

/// The extensions of the audio and video files the server can take (any case).
pub const RECORDING_EXTENSIONS: [&str; 21] = [
    "m4a", "mp3", "wav", "aac", "ogg", "oga", "opus", "flac", "webm", "weba", "mp4", "m4v", "mov", "mkv", "avi", "wma", "caf", "aif",
    "aiff", "amr", "3gp",
];

/// The file picker's filter (RECORDING_ACCEPT's extensions; the picker also takes any audio/* and video/* type).
pub const RECORDING_PICKER_EXTENSIONS: [&str; 13] = ["m4a", "mp3", "wav", "aac", "ogg", "opus", "flac", "webm", "mp4", "mov", "mkv", "caf", "aiff"];

fn extension_of(name: &str) -> Option<&str> {
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext)
}

/// An audio or video file the server can take (isRecordingFile): by MIME type, or by extension.
pub fn is_recording_file(name: &str, mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    if lower.starts_with("audio/") || lower.starts_with("video/") {
        return true;
    }
    extension_of(name).is_some_and(|ext| RECORDING_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)))
}

/// Why a picked file is refused before uploading (recordingFileProblem): recording.files.notAudio(name),
/// empty(name), tooLarge(name, format_size(MAX_RECORDING_UPLOAD_BYTES)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileProblem {
    NotAudio,
    Empty,
    TooLarge,
}

pub fn recording_file_problem(name: &str, mime: &str, size: u64) -> Option<FileProblem> {
    if !is_recording_file(name, mime) {
        Some(FileProblem::NotAudio)
    } else if size == 0 {
        Some(FileProblem::Empty)
    } else if size > MAX_RECORDING_UPLOAD_BYTES {
        Some(FileProblem::TooLarge)
    } else {
        None
    }
}

/// The largest upload as the refusal names it ("4.3 GB").
pub fn max_upload_size() -> String {
    format_size(MAX_RECORDING_UPLOAD_BYTES as f64)
}

/// The title of an uploaded recording before the server answers: the file name without its extension, trimmed; the
/// name itself when nothing is left (titleFromFileName).
pub fn title_from_file_name(name: &str) -> String {
    let base = match name.rsplit_once('.') {
        Some((base, ext)) if !ext.is_empty() => base,
        _ => name,
    };
    let base = js_trim(base);
    if base.is_empty() { name.to_string() } else { base.to_string() }
}
