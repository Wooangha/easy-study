//! Lecture recordings (DESIGN §22): the speech recognition models, a lecture's recordings, their transcripts and
//! markers, a recording file's upload, the live uploader's requests (es_core::recording::uploader says which), the
//! recording's event stream and its audio for the player. web/src/api.ts's recording section.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use es_core::recording::uploader::{self, HttpResult, SendFailure, UploadBody, UploadRequest};
use serde::Serialize;
use serde_json::Value;
use ureq::{SendBody, http};

use crate::{ApiError, Client, Method, Result, check_status, decode, segment, sse, status_error, transport};
use crate::types::{AlignmentMarker, AsrStatus, CreateLiveRecordingRequest, RecordingInfo, RecordingLanguage, RecordingTranscript};

/// How long a recording file's upload may wait for the server's answer once it is sent (it sniffs the file and
/// starts converting it in the background).
const UPLOAD_ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long a download may wait for its answer (the WAV of a long live recording is made first).
const DOWNLOAD_ANSWER_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// The largest answer the live uploader reads (a recording's JSON).
const UPLOADER_MAX_ANSWER: u64 = 1024 * 1024;

/// Why a live recording could not start.
#[derive(Clone, Debug, PartialEq)]
pub enum CreateRecordingError {
    /// 409: another live recording runs on this server (the one it names).
    Busy(Box<RecordingInfo>),
    Api(ApiError),
}

impl From<ApiError> for CreateRecordingError {
    fn from(e: ApiError) -> Self {
        CreateRecordingError::Api(e)
    }
}

#[derive(serde::Deserialize)]
struct BusyBody {
    recording: RecordingInfo,
}

#[derive(Serialize)]
struct TitleBody<'a> {
    title: &'a str,
}

#[derive(Serialize)]
struct AlignAiBody<'a> {
    provider: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<&'a str>,
}

/// Retry-After: seconds, or an HTTP date (seconds from `now` on, ≥ 0); None when absent or unreadable
/// (web/src/lib/auth.ts parseRetryAfter).
pub fn parse_retry_after(value: Option<&str>, now: jiff::Timestamp) -> Option<u64> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw.parse().ok();
    }
    let at = jiff::fmt::rfc2822::parse(raw).ok()?.timestamp();
    let ms = at.as_millisecond() - now.as_millisecond();
    Some(if ms <= 0 { 0 } else { (ms as u64).div_ceil(1000) })
}

/// A reader that reports how far it got and stops when told to.
struct Progress<'a, R> {
    inner: R,
    done: u64,
    total: u64,
    on_progress: &'a mut dyn FnMut(u64, u64) -> bool,
}

impl<R: Read> Read for Progress<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if !(self.on_progress)(self.done, self.total) {
            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(n)
    }
}

impl Client {
    fn recordings_path(doc_id: &str) -> String {
        format!("/api/docs/{}/recordings", segment(doc_id))
    }

    /// The API path of a recording (`…/recordings/:rid`).
    pub fn recording_path(doc_id: &str, recording_id: &str) -> String {
        format!("{}/{}", Self::recordings_path(doc_id), segment(recording_id))
    }

    // Speech recognition.

    /// Engine, acceleration, ffmpeg and the models (installed, downloading with progress).
    pub fn asr_status(&self) -> Result<AsrStatus> {
        self.get_json("/api/asr")
    }

    /// Starts downloading a model (202; the progress is in asr_status).
    pub fn download_asr_model(&self, model_id: &str) -> Result<()> {
        self.send_empty::<serde::de::IgnoredAny>(Method::POST, &format!("/api/asr/models/{}/download", segment(model_id))).map(|_| ())
    }

    pub fn delete_asr_model(&self, model_id: &str) -> Result<()> {
        self.send_empty::<serde::de::IgnoredAny>(Method::DELETE, &format!("/api/asr/models/{}", segment(model_id))).map(|_| ())
    }

    // Recordings.

    /// A lecture's recordings, newest first.
    pub fn recordings(&self, doc_id: &str) -> Result<Vec<RecordingInfo>> {
        self.get_json(&Self::recordings_path(doc_id))
    }

    /// Starts a live recording (status `recording`). Busy: another live recording runs on this server.
    pub fn create_live_recording(&self, doc_id: &str, request: &CreateLiveRecordingRequest) -> std::result::Result<RecordingInfo, CreateRecordingError> {
        let body = serde_json::to_vec(request).map_err(|e| ApiError::Decode(e.to_string()))?;
        let http = self.request(Method::POST, &Self::recordings_path(doc_id), body, Some("application/json"))?;
        let (status, answer) = self.call_any(http)?;
        if status == 409
            && let Ok(busy) = serde_json::from_slice::<BusyBody>(&answer)
        {
            return Err(CreateRecordingError::Busy(Box::new(busy.recording)));
        }
        check_status(status, &answer)?;
        Ok(decode(&answer)?)
    }

    pub fn recording(&self, doc_id: &str, recording_id: &str) -> Result<RecordingInfo> {
        self.get_json(&Self::recording_path(doc_id, recording_id))
    }

    /// The transcript, with the recording's manual markers.
    pub fn transcript(&self, doc_id: &str, recording_id: &str) -> Result<RecordingTranscript> {
        self.get_json(&format!("{}/transcript", Self::recording_path(doc_id, recording_id)))
    }

    /// Replaces the "여기부터 p.N" markers; answers the transcript re-aligned with them.
    pub fn put_markers(&self, doc_id: &str, recording_id: &str, markers: &[AlignmentMarker]) -> Result<RecordingTranscript> {
        self.send_json(Method::PUT, &format!("{}/markers", Self::recording_path(doc_id, recording_id)), &markers)
    }

    /// "AI 정밀 정렬" with the student's CLI `provider` (202; progress and the result come as recording events).
    pub fn align_with_ai(&self, doc_id: &str, recording_id: &str, provider: &str, model: Option<&str>) -> Result<()> {
        let path = format!("{}/align-ai", Self::recording_path(doc_id, recording_id));
        self.send_json::<_, serde::de::IgnoredAny>(Method::POST, &path, &AlignAiBody { provider, model }).map(|_| ())
    }

    pub fn rename_recording(&self, doc_id: &str, recording_id: &str, title: &str) -> Result<RecordingInfo> {
        self.send_json(Method::PATCH, &Self::recording_path(doc_id, recording_id), &TitleBody { title })
    }

    /// Ends a live recording on the server with the audio it has (its recording device is gone).
    pub fn finish_recording_on_server(&self, doc_id: &str, recording_id: &str) -> Result<RecordingInfo> {
        self.send_json(Method::POST, &format!("{}/stop", Self::recording_path(doc_id, recording_id)), &serde_json::json!({}))
    }

    /// Deletes a recording (the server stops a running recording or job first).
    pub fn delete_recording(&self, doc_id: &str, recording_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &Self::recording_path(doc_id, recording_id))
    }

    /// Uploads a recording file (audio or video) as it is read from disk, never whole in memory. `on_progress(sent,
    /// total)` returns false to cancel. `language` / `model`: the recording settings (X-Language / X-Model).
    pub fn upload_recording(
        &self,
        doc_id: &str,
        file: &Path,
        name: &str,
        language: Option<RecordingLanguage>,
        model: Option<&str>,
        on_progress: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<RecordingInfo> {
        let f = File::open(file).map_err(|e| ApiError::Transport(e.to_string()))?;
        let total = f.metadata().map_err(|e| ApiError::Transport(e.to_string()))?.len();
        let path = format!("{}/upload", Self::recordings_path(doc_id));
        let mut request = self.request(Method::POST, &path, Vec::new(), Some("application/octet-stream"))?;
        let headers = request.headers_mut();
        let mut put = |name: &'static str, value: &str| -> Result<()> {
            let value = http::HeaderValue::from_str(value).map_err(|e| ApiError::Transport(e.to_string()))?;
            headers.insert(name, value);
            Ok(())
        };
        put("X-Filename", &segment(name))?;
        put("Content-Length", &total.to_string())?;
        if let Some(l) = language {
            put("X-Language", l.id())?;
        }
        if let Some(m) = model {
            put("X-Model", m)?;
        }
        let mut reader = Progress { inner: f, done: 0, total, on_progress };
        let request = request.map(|_| SendBody::from_reader(&mut reader));
        let request = self.agent.configure_request(request).timeout_global(None).timeout_recv_response(Some(UPLOAD_ANSWER_TIMEOUT)).build();
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, mut body) = response.into_parts();
        let bytes = body.with_config().limit(crate::MAX_BODY).read_to_vec().map_err(|e| transport(&self.origin, e))?;
        check_status(parts.status.as_u16(), &bytes)?;
        decode(&bytes)
    }

    /// One request of the live uploader: an answer whatever its status (with its JSON and Retry-After), or how it
    /// failed without one.
    pub fn send_upload(&self, req: &UploadRequest) -> std::result::Result<HttpResult, SendFailure> {
        let method = match req.method {
            uploader::Method::Get => Method::GET,
            uploader::Method::Post => Method::POST,
        };
        let body = match &req.body {
            UploadBody::None => Vec::new(),
            UploadBody::Json(text) => text.clone().into_bytes(),
            UploadBody::Audio(bytes) => bytes.clone(),
        };
        let mut request = self.request(method, &req.path, body, req.content_type()).map_err(|_| SendFailure::Network)?;
        request.headers_mut().insert("Cache-Control", http::HeaderValue::from_static("no-store"));
        let timeout = Duration::from_millis(req.timeout_ms);
        let request = self.agent.configure_request(request).timeout_global(Some(timeout)).build();
        let failure = |e: ureq::Error| if matches!(e, ureq::Error::Timeout(_)) { SendFailure::Timeout } else { SendFailure::Network };
        let response = self.agent.run(request).map_err(failure)?;
        let (parts, mut body) = response.into_parts();
        let retry_after = parse_retry_after(parts.headers.get("retry-after").and_then(|v| v.to_str().ok()), jiff::Timestamp::now()).unwrap_or(0);
        let bytes = body.with_config().limit(UPLOADER_MAX_ANSWER).read_to_vec().map_err(failure)?;
        let json = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
        Ok(HttpResult { status: parts.status.as_u16(), json, retry_after })
    }

    /// A recording's event stream (`status`, `segment` resuming after `since`, `realigned`, `ping`): `on_open` once
    /// the server answered, then `on_event` until it returns false or the stream ends.
    pub fn recording_events(
        &self,
        doc_id: &str,
        recording_id: &str,
        since: Option<u64>,
        on_open: impl FnOnce(),
        on_event: impl FnMut(sse::Event) -> bool,
    ) -> Result<()> {
        let mut path = format!("{}/events", Self::recording_path(doc_id, recording_id));
        if let Some(s) = since {
            path.push_str(&format!("?since={s}"));
        }
        match self.open_stream(self.request(Method::GET, &path, Vec::new(), None)?)? {
            Ok(reader) => {
                on_open();
                crate::read_events(reader, on_event)
            }
            Err((status, answer)) => Err(status_error(status, &answer)),
        }
    }

    /// Downloads a recording's audio for the player (m4a of an upload, WAV of a live recording) into `dest`;
    /// `on_progress(received, total or 0)` returns false to cancel. Answers the Content-Type.
    pub fn download_recording_audio(&self, doc_id: &str, recording_id: &str, dest: &Path, on_progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<String> {
        let mut request = self.request(Method::GET, &format!("{}/audio", Self::recording_path(doc_id, recording_id)), Vec::new(), None)?;
        request.headers_mut().insert("Accept", http::HeaderValue::from_static("*/*"));
        let request = self.agent.configure_request(request).timeout_global(None).timeout_recv_response(Some(DOWNLOAD_ANSWER_TIMEOUT)).build();
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, body) = response.into_parts();
        let mut reader = body.into_with_config().limit(u64::MAX).reader();
        if !parts.status.is_success() {
            let mut answer = Vec::new();
            let _ = (&mut reader).take(64 * 1024).read_to_end(&mut answer);
            return Err(status_error(parts.status.as_u16(), &answer));
        }
        let content_type = parts.headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let total = parts.headers.get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
        let io = |e: std::io::Error| ApiError::Transport(e.to_string());
        let mut out = File::create(dest).map_err(io)?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = reader.read(&mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(io)?;
            done += n as u64;
            if !on_progress(done, total) {
                drop(out);
                let _ = std::fs::remove_file(dest);
                return Err(ApiError::Transport("cancelled".into()));
            }
        }
        out.flush().map_err(io)?;
        Ok(content_type)
    }
}
