//! The native app's client of the easy-study server's HTTP API (DESIGN §4, §30): JSON in and out, raw bytes (slide
//! images), and server-sent event streams. Blocking: the app calls it off its UI thread.
//!
//! Who the app is to the server:
//! - its own local server: nobody (loopback, no login), or in share mode the access code it reads from the library
//!   (`Auth::Bearer`, never stored);
//! - another computer's server: a login session (`Auth::Session`): POST /api/auth/login with the access code once,
//!   then the session's token as the `es_session` cookie, as a browser would — it lasts 30 days, renews itself, and
//!   "접속 코드 새로 만들기" ends it. The access code itself is never stored.
//!
//! The native client sends no Origin header, so the server's cross-site check (meant for browsers) lets it through.

pub mod recordings;
pub mod remote;
pub mod sse;

pub use es_core::types;

use std::io::Read;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::Agent;
use ureq::http;
pub use ureq::http::Method;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use url::Url;

pub use types::*;

/// The server's session cookie (server/auth.ts SESSION_COOKIE).
pub const SESSION_COOKIE: &str = "es_session";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// A plain request (not a stream, not an upload).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// An upload (a lecture PDF of up to a few hundred MB on a slow network).
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The largest answer read into memory (a slide image is well below).
pub(crate) const MAX_BODY: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    None,
    /// `Authorization: Bearer <access code>`.
    Bearer(String),
    /// `Cookie: es_session=<token>`.
    Session(String),
}

/// A refused annotation write: the slide changed meanwhile (the document as stored now), or anything else.
#[derive(Clone, Debug, PartialEq)]
pub enum WriteError {
    Conflict(Box<SlideAnnotations>),
    Api(ApiError),
}

impl From<ApiError> for WriteError {
    fn from(e: ApiError) -> WriteError {
        WriteError::Api(e)
    }
}

/// The request header naming the deck a write's slide number belongs to (DESIGN §28).
pub const DECK_REV_HEADER: &str = "X-Easy-Study-Deck-Rev";

/// A turn (or a region) the server refused before it started: nothing was stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnError {
    /// 409 without `deckRev`, in the server's words: the session is answering already, the lecture's deck is being
    /// swapped for a new version, or (a region) the lecture is not converted. Try again later.
    Busy(String),
    /// 409 `{ error, deckRev }`: the slide numbers were of another deck than the lecture's, which is at `deck_rev` now.
    /// Reload the lecture.
    DeckChanged { message: String, deck_rev: u32 },
    /// Anything else: 400 (the question, the slide, an attachment), 404, the connection.
    Api(ApiError),
}

impl From<ApiError> for TurnError {
    fn from(e: ApiError) -> TurnError {
        TurnError::Api(e)
    }
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TurnError::Busy(message) | TurnError::DeckChanged { message, .. } => f.write_str(message),
            TurnError::Api(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for TurnError {}

/// The error of a refused slide-numbered request: a 409 tells busy from another deck (TurnError).
fn turn_error(status: u16, body: &[u8]) -> TurnError {
    if status != 409 {
        return TurnError::Api(status_error(status, body));
    }
    match serde_json::from_slice::<DeckChangedResponse>(body) {
        Ok(changed) => TurnError::DeckChanged { message: changed.error, deck_rev: changed.deck_rev },
        Err(_) => match status_error(status, body) {
            ApiError::Status { message, .. } => TurnError::Busy(message),
            other => TurnError::Api(other),
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    /// The server answered with an error status: its `{ error }` message (or the status).
    Status { status: u16, message: String },
    /// 401: no login, or it ended (the access code was renewed).
    Unauthorized(String),
    /// No answer: the connection, TLS or a timeout.
    Transport(String),
    /// The answer is not what the API says.
    Decode(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Status { message, .. } | ApiError::Unauthorized(message) | ApiError::Transport(message) | ApiError::Decode(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for ApiError {}

pub type Result<T> = std::result::Result<T, ApiError>;

/// An HTTP agent: the OS's certificate verifier and trust store, no redirects (an API answer never redirects; a
/// login page would), status codes as answers. A proxy from the environment only for other computers.
fn agent(loopback: bool, user_agent: &str) -> Agent {
    let tls = TlsConfig::builder().provider(TlsProvider::Rustls).root_certs(RootCerts::PlatformVerifier).build();
    let mut config = Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .user_agent(user_agent)
        .tls_config(tls);
    if loopback {
        config = config.proxy(None);
    }
    config.build().into()
}

/// The client of one server.
#[derive(Clone)]
pub struct Client {
    agent: Agent,
    origin: Url,
    auth: Auth,
}

impl Client {
    /// `origin`: `http(s)://host:port/` (remote::parse). `app_version` goes into the User-Agent.
    pub fn new(origin: Url, auth: Auth, app_version: &str) -> Client {
        let loopback = origin.host_str().is_some_and(remote::is_loopback_host);
        Client { agent: agent(loopback, &format!("easy-study-desktop/{app_version}")), origin, auth }
    }

    pub fn origin(&self) -> &Url {
        &self.origin
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    /// The URL of an API path ("/api/docs").
    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.origin.as_str().trim_end_matches('/'), path)
    }

    fn request(&self, method: Method, path: &str, body: Vec<u8>, content_type: Option<&str>) -> Result<http::Request<Vec<u8>>> {
        // X-Easy-Study-Lang: the server's texts (errors, status lines, a new chat's title, the tutor's fallback
        // language) in the app's language (server/i18n.ts).
        let mut builder = http::Request::builder()
            .method(method)
            .uri(self.url(path))
            .header("Accept", "application/json")
            .header("X-Easy-Study-Lang", es_i18n::lang().id());
        if let Some(ct) = content_type {
            builder = builder.header("Content-Type", ct);
        }
        builder = match &self.auth {
            Auth::None => builder,
            Auth::Bearer(code) => builder.header("Authorization", format!("Bearer {code}")),
            Auth::Session(token) => builder.header("Cookie", format!("{SESSION_COOKIE}={token}")),
        };
        builder.body(body).map_err(|e| ApiError::Transport(e.to_string()))
    }

    /// Sends a request and reads the whole answer (2xx), with REQUEST_TIMEOUT.
    fn call(&self, request: http::Request<Vec<u8>>) -> Result<(http::response::Parts, Vec<u8>)> {
        let request = self.agent.configure_request(request).timeout_global(Some(REQUEST_TIMEOUT)).build();
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, mut body) = response.into_parts();
        let bytes = body.with_config().limit(MAX_BODY).read_to_vec().map_err(|e| transport(&self.origin, e))?;
        check_status(parts.status.as_u16(), &bytes)?;
        Ok((parts, bytes))
    }

    /// Sends a request and reads the whole answer whatever its status (the caller reads an error's body).
    fn call_any(&self, request: http::Request<Vec<u8>>) -> Result<(u16, Vec<u8>)> {
        let request = self.agent.configure_request(request).timeout_global(Some(REQUEST_TIMEOUT)).build();
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, mut body) = response.into_parts();
        let bytes = body.with_config().limit(MAX_BODY).read_to_vec().map_err(|e| transport(&self.origin, e))?;
        Ok((parts.status.as_u16(), bytes))
    }

    /// The answer's bytes (a slide image, a file): any content type.
    pub fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let mut request = self.request(Method::GET, path, Vec::new(), None)?;
        request.headers_mut().insert("Accept", http::HeaderValue::from_static("*/*"));
        Ok(self.call(request)?.1)
    }

    /// The path of a URL of this server ("/api/docs/…?w=1000"), None for any other URL: what may be fetched with the
    /// app's credentials.
    pub fn path_of(&self, url: &str) -> Option<String> {
        let parsed = Url::parse(url).ok()?;
        if parsed.origin() != self.origin.origin() {
            return None;
        }
        let mut path = parsed.path().to_string();
        if let Some(query) = parsed.query() {
            path.push('?');
            path.push_str(query);
        }
        Some(path)
    }

    pub fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        decode(&self.get_bytes(path)?)
    }

    /// A JSON body, a JSON answer (204: `null`, for `T = ()` or `Option<…>`).
    pub fn send_json<B: Serialize, T: DeserializeOwned>(&self, method: Method, path: &str, body: &B) -> Result<T> {
        let bytes = serde_json::to_vec(body).map_err(|e| ApiError::Decode(e.to_string()))?;
        let (_, answer) = self.call(self.request(method, path, bytes, Some("application/json"))?)?;
        decode(if answer.is_empty() { b"null" } else { &answer })
    }

    /// A request without a body (DELETE, a POST that takes none), a JSON answer (204: `null`).
    pub fn send_empty<T: DeserializeOwned>(&self, method: Method, path: &str) -> Result<T> {
        let (_, answer) = self.call(self.request(method, path, Vec::new(), None)?)?;
        decode(if answer.is_empty() { b"null" } else { &answer })
    }

    /// A server-sent event stream (GET without a body, POST with a JSON one): `on_event` until it returns false or
    /// the server ends the stream. No timeout: the server pings every few seconds.
    pub fn stream<B: Serialize>(&self, method: Method, path: &str, body: Option<&B>, on_event: impl FnMut(sse::Event) -> bool) -> Result<()> {
        let (bytes, ct) = match body {
            Some(b) => (serde_json::to_vec(b).map_err(|e| ApiError::Decode(e.to_string()))?, Some("application/json")),
            None => (Vec::new(), None),
        };
        match self.open_stream(self.request(method, path, bytes, ct)?)? {
            Ok(reader) => read_events(reader, on_event),
            Err((status, answer)) => Err(status_error(status, &answer)),
        }
    }

    /// Sends the request of an event stream (no timeout: the server pings): the answer's reader when it is 2xx, else its
    /// status and (the start of) its body.
    fn open_stream(&self, mut request: http::Request<Vec<u8>>) -> Result<std::result::Result<impl std::io::BufRead, (u16, Vec<u8>)>> {
        request.headers_mut().insert("Accept", http::HeaderValue::from_static("text/event-stream"));
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, body) = response.into_parts();
        let mut reader = std::io::BufReader::new(body.into_reader());
        if !parts.status.is_success() {
            let mut answer = Vec::new();
            let _ = (&mut reader).take(64 * 1024).read_to_end(&mut answer);
            return Ok(Err((parts.status.as_u16(), answer)));
        }
        Ok(Ok(reader))
    }

    // --- The API ------------------------------------------------------------------------------------------------

    pub fn health(&self) -> Result<HealthResponse> {
        self.get_json("/api/health")
    }

    pub fn auth_status(&self) -> Result<AuthStatusResponse> {
        self.get_json("/api/auth/status")
    }

    pub fn docs(&self) -> Result<Vec<DocMeta>> {
        self.get_json("/api/docs")
    }

    /// Uploads a lecture PDF (POST /api/docs, the raw bytes; its title comes from `file_name`): converted in the
    /// background, `status` "processing" until it is done.
    /// POST /api/docs: a lecture PDF, into `course_id` when given (X-Course-Id; uncategorized when that course is gone).
    pub fn upload_doc(&self, pdf: Vec<u8>, file_name: &str, course_id: Option<&str>) -> Result<DocMeta> {
        self.upload_pdf("/api/docs", pdf, file_name, course_id)
    }

    /// A PDF sent whole (X-Filename, and X-Course-Id for a new lecture), its answer decoded.
    fn upload_pdf<T: DeserializeOwned>(&self, path: &str, pdf: Vec<u8>, file_name: &str, course_id: Option<&str>) -> Result<T> {
        let name = segment(file_name);
        let mut headers = vec![("X-Filename", name.as_str())];
        if let Some(course) = course_id {
            headers.push(("X-Course-Id", course));
        }
        self.upload(path, pdf, "application/pdf", &headers)
    }

    /// A file sent whole as the body (UPLOAD_TIMEOUT), with `headers`; its answer decoded.
    fn upload<T: DeserializeOwned>(&self, path: &str, bytes: Vec<u8>, content_type: &str, headers: &[(&'static str, &str)]) -> Result<T> {
        let mut request = self.request(Method::POST, path, bytes, Some(content_type))?;
        for (name, value) in headers {
            let value = http::HeaderValue::from_str(value).map_err(|e| ApiError::Transport(e.to_string()))?;
            request.headers_mut().insert(*name, value);
        }
        let request = self.agent.configure_request(request).timeout_global(Some(UPLOAD_TIMEOUT)).build();
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, mut body) = response.into_parts();
        let bytes = body.with_config().limit(MAX_BODY).read_to_vec().map_err(|e| transport(&self.origin, e))?;
        check_status(parts.status.as_u16(), &bytes)?;
        decode(&bytes)
    }

    pub fn doc(&self, doc_id: &str) -> Result<DocMeta> {
        self.get_json(&format!("/api/docs/{}", segment(doc_id)))
    }

    pub fn rename_doc(&self, doc_id: &str, title: &str) -> Result<DocMeta> {
        self.send_json(Method::PATCH, &format!("/api/docs/{}", segment(doc_id)), &RenameDocRequest { title: title.to_string() })
    }

    /// The lecture with everything made from it (409 while it is converted, its digest made or a session answering).
    pub fn delete_doc(&self, doc_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("/api/docs/{}", segment(doc_id)))
    }

    // 정리본 (DESIGN §11).

    pub fn digest(&self, doc_id: &str) -> Result<DigestInfo> {
        self.get_json(&format!("/api/docs/{}/digest", segment(doc_id)))
    }

    /// Starts the digest (202): the missing and failed slides, or every one with `force`. 409 while it runs.
    pub fn start_digest(&self, doc_id: &str, request: &StartDigestRequest) -> Result<DigestInfo> {
        self.send_json(Method::POST, &format!("/api/docs/{}/digest", segment(doc_id)), request)
    }

    pub fn abort_digest(&self, doc_id: &str) -> Result<()> {
        self.send_empty(Method::POST, &format!("/api/docs/{}/digest/abort", segment(doc_id)))
    }

    // Chat (DESIGN §5): a lecture's sessions, their turns streamed as server-sent events, the notes.

    fn session_path(doc_id: &str, session_id: &str) -> String {
        format!("/api/docs/{}/sessions/{}", segment(doc_id), segment(session_id))
    }

    /// The lecture's sessions, without their messages.
    pub fn sessions(&self, doc_id: &str) -> Result<Vec<SessionSummary>> {
        self.get_json(&format!("/api/docs/{}/sessions", segment(doc_id)))
    }

    /// A new session (201, no messages). 400 for a provider, model or effort the server refuses (or cannot use now).
    pub fn create_session(&self, doc_id: &str, request: &CreateSessionRequest) -> Result<Session> {
        self.send_json(Method::POST, &format!("/api/docs/{}/sessions", segment(doc_id)), request)
    }

    pub fn session(&self, doc_id: &str, session_id: &str) -> Result<Session> {
        self.get_json(&Self::session_path(doc_id, session_id))
    }

    /// Another LLM for the session (its `switches` grow; the unchanged session when nothing differs). 409 while it
    /// answers, 400 as create_session.
    pub fn update_session(&self, doc_id: &str, session_id: &str, request: &UpdateSessionRequest) -> Result<Session> {
        self.send_json(Method::PATCH, &Self::session_path(doc_id, session_id), request)
    }

    /// Deletes the session (its notes, and the attachments only it used); a running answer is stopped first.
    pub fn delete_session(&self, doc_id: &str, session_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &Self::session_path(doc_id, session_id))
    }

    /// POST …/messages: asks a question about slide `request.slide` of the deck `deck_rev` (DocMeta.deck_rev), and
    /// streams the turn to `on_event` (start, then deltas, status lines and usage, then done or error).
    ///
    /// Returns once the stream ended: after its last event, when `on_event` returned false (reading stops and the
    /// server stops the answer, as the client went away), or when the connection was cut (no `done` came: reload the
    /// session). To stop an answer and keep what it wrote, call `abort_turn` from elsewhere: the stream then ends with
    /// its `done` (`Aborted`). Refused before it started (nothing stored): TurnError.
    pub fn send_message(&self, doc_id: &str, session_id: &str, deck_rev: u32, request: &SendMessageRequest, on_event: impl FnMut(StreamEvent) -> bool) -> std::result::Result<(), TurnError> {
        self.turn(&format!("{}/messages", Self::session_path(doc_id, session_id)), deck_rev, request, on_event)
    }

    /// POST …/prime: feeds the whole deck to the session's provider conversation (a turn of kind `Prime`, streamed as
    /// send_message's).
    pub fn prime(&self, doc_id: &str, session_id: &str, deck_rev: u32, request: &PrimeRequest, on_event: impl FnMut(StreamEvent) -> bool) -> std::result::Result<(), TurnError> {
        self.turn(&format!("{}/prime", Self::session_path(doc_id, session_id)), deck_rev, request, on_event)
    }

    fn turn<B: Serialize>(&self, path: &str, deck_rev: u32, body: &B, on_event: impl FnMut(StreamEvent) -> bool) -> std::result::Result<(), TurnError> {
        let bytes = serde_json::to_vec(body).map_err(|e| ApiError::Decode(e.to_string()))?;
        let mut request = self.request(Method::POST, path, bytes, Some("application/json"))?;
        request.headers_mut().insert(DECK_REV_HEADER, http::HeaderValue::from(deck_rev));
        match self.open_stream(request)? {
            Ok(reader) => Ok(turn_events(reader, on_event)?),
            Err((status, answer)) => Err(turn_error(status, &answer)),
        }
    }

    /// Stops the session's running answer (none running: nothing happens); its stream ends with `done` (`Aborted`).
    pub fn abort_turn(&self, doc_id: &str, session_id: &str) -> Result<()> {
        self.send_empty(Method::POST, &format!("{}/abort", Self::session_path(doc_id, session_id)))
    }

    /// GET …/notes: every Q&A of the lecture, by slide.
    /// GET …/notes.md: the lecture's Q&As as the STUDY_NOTES.md the server keeps (written if it is missing).
    pub fn notes_markdown(&self, doc_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/api/docs/{}/notes.md", segment(doc_id)))
    }

    /// GET …/digest.md: the lecture's DIGEST.md.
    pub fn digest_markdown(&self, doc_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/api/docs/{}/digest.md", segment(doc_id)))
    }

    /// GET …/summary.md: the course's COURSE.md (each lecture's summary and links to the digests), made again.
    pub fn course_markdown(&self, course_id: &str) -> Result<Vec<u8>> {
        self.get_bytes(&format!("/api/courses/{}/summary.md", segment(course_id)))
    }

    pub fn notes(&self, doc_id: &str) -> Result<NotesResponse> {
        self.get_json(&format!("/api/docs/{}/notes", segment(doc_id)))
    }

    // Attachments of a question (DESIGN §21): made before the question is sent, then named in it by id.

    /// POST …/regions: a region of slide `request.slide` of the deck `deck_rev`, cropped (with the slide's 펜 strokes
    /// unless `ink` is false) with the PDF's text inside it. 400 bad slide, rect or `annotation_id`.
    pub fn create_region(&self, doc_id: &str, deck_rev: u32, request: &CreateRegionRequest) -> std::result::Result<Attachment, TurnError> {
        let body = serde_json::to_vec(request).map_err(|e| ApiError::Decode(e.to_string()))?;
        let mut request = self.request(Method::POST, &format!("/api/docs/{}/regions", segment(doc_id)), body, Some("application/json"))?;
        request.headers_mut().insert(DECK_REV_HEADER, http::HeaderValue::from(deck_rev));
        let (status, answer) = self.call_any(request)?;
        if !(200..300).contains(&status) {
            return Err(turn_error(status, &answer));
        }
        Ok(decode(&answer)?)
    }

    /// POST …/attachments: an image the student pasted, dropped or picked (its bytes as they are; `file_name` is kept
    /// as Attachment.name). The server checks and re-encodes it: 413 over MAX_ATTACHMENT_BYTES (or too many pixels),
    /// 415 not an image it reads, 400 empty or damaged.
    pub fn upload_attachment(&self, doc_id: &str, image: Vec<u8>, file_name: Option<&str>) -> Result<Attachment> {
        // The server tells the type by the bytes; the header only has to say "an image" (anything else: 415).
        let content_type = image_content_type(&image).unwrap_or("application/octet-stream");
        let name = file_name.map(segment);
        let headers: Vec<(&'static str, &str)> = name.iter().map(|n| ("X-Filename", n.as_str())).collect();
        self.upload(&format!("/api/docs/{}/attachments", segment(doc_id)), image, content_type, &headers)
    }

    /// The stored image of an attachment (JPEG or PNG, never changes), for `get_bytes` / `img(client.url(…))`.
    pub fn attachment_path(doc_id: &str, attachment_id: &str) -> String {
        format!("/api/docs/{}/attachments/{}", segment(doc_id), segment(attachment_id))
    }

    /// An attachment no message uses (a chip removed from the composer). 409 once a message uses it.
    pub fn delete_attachment(&self, doc_id: &str, attachment_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &Self::attachment_path(doc_id, attachment_id))
    }

    // 필기 (DESIGN §25): per-slide documents, written with ops against a rev; a 409 carries the stored document.

    /// GET …/annotations: the per-lecture summary (counts, memos, tags).
    pub fn annotation_summary(&self, doc_id: &str) -> Result<AnnotationSummary> {
        self.get_json(&format!("/api/docs/{}/annotations", segment(doc_id)))
    }

    /// The 빠진 슬라이드 archive, newest rev first (a server without it: 404).
    pub fn removed_slides(&self, doc_id: &str) -> Result<Vec<RemovedSlide>> {
        self.get_json(&format!("/api/docs/{}/annotations/removed", segment(doc_id)))
    }

    /// The old thumbnail of a slide of the archive (RemovedSlide.thumb), for `img(client.url(…))`.
    pub fn removed_thumb_path(doc_id: &str, rev: u32, slide: u32) -> String {
        format!("/api/docs/{}/annotations/removed/{rev}/{slide}.webp", segment(doc_id))
    }

    pub fn slide_annotations(&self, doc_id: &str, slide: u32) -> Result<SlideAnnotations> {
        self.get_json(&format!("/api/docs/{}/annotations/{slide}", segment(doc_id)))
    }

    /// PATCH …/annotations/:slide: `ops` on top of `base_rev`, for the deck `deck_rev` (the slide numbers' deck), as
    /// `client` (its own SSE stream is not sent the event).
    pub fn patch_slide_annotations(&self, doc_id: &str, slide: u32, deck_rev: u32, client: &str, request: &PatchSlideAnnotationsRequest) -> std::result::Result<SlideAnnotations, WriteError> {
        let body = serde_json::to_vec(request).map_err(|e| WriteError::Api(ApiError::Decode(e.to_string())))?;
        let mut http = self.request(Method::PATCH, &format!("/api/docs/{}/annotations/{slide}", segment(doc_id)), body, Some("application/json"))?;
        let headers = http.headers_mut();
        headers.insert(DECK_REV_HEADER, http::HeaderValue::from(deck_rev));
        if let Ok(value) = http::HeaderValue::from_str(client) {
            headers.insert(ANNOTATION_CLIENT_HEADER, value);
        }
        let (status, answer) = self.call_any(http)?;
        if status == 409
            && let Ok(conflict) = serde_json::from_slice::<SlideAnnotationsConflict>(&answer)
        {
            return Err(WriteError::Conflict(Box::new(conflict.current)));
        }
        check_status(status, &answer)?;
        Ok(decode(&answer)?)
    }

    /// GET …/text-layout/:slide: the page's word boxes; None when there is none (yet: `pending`).
    pub fn text_layout(&self, doc_id: &str, slide: u32) -> Result<std::result::Result<SlideTextLayout, bool>> {
        let http = self.request(Method::GET, &format!("/api/docs/{}/text-layout/{slide}", segment(doc_id)), Vec::new(), None)?;
        let (status, answer) = self.call_any(http)?;
        if status == 404
            && let Ok(missing) = serde_json::from_slice::<TextLayoutMissingResponse>(&answer)
        {
            return Ok(Err(missing.pending));
        }
        check_status(status, &answer)?;
        Ok(Ok(decode(&answer)?))
    }

    /// GET /api/annotations/tags: every tag of the library with its memo count.
    pub fn annotation_tags(&self) -> Result<AnnotationTagsResponse> {
        self.get_json("/api/annotations/tags")
    }

    /// GET …/annotations/events: the lecture's annotation events until `on_event` returns false or the stream ends
    /// (pings included, so a caller can stop within the ping interval). `client`: this app's own writes are not sent.
    pub fn annotation_events(&self, doc_id: &str, client: &str, mut on_event: impl FnMut(Option<AnnotationEvent>) -> bool) -> Result<()> {
        let path = format!("/api/docs/{}/annotations/events?client={}", segment(doc_id), segment(client));
        self.stream::<()>(Method::GET, &path, None, |event| on_event(serde_json::from_str(&event.data).ok()))
    }

    // 새 버전 올리기 (DESIGN §28).

    /// A new version of a lecture's PDF: stored and converted (poll next_version). 400 not a PDF, 409 the lecture is
    /// not ready. A pending new version is replaced.
    pub fn upload_next_version(&self, doc_id: &str, pdf: Vec<u8>, file_name: &str) -> Result<NextVersionInfo> {
        self.upload_pdf(&format!("/api/docs/{}/versions", segment(doc_id)), pdf, file_name, None)
    }

    /// The uploaded new version (404 when there is none).
    pub fn next_version(&self, doc_id: &str) -> Result<NextVersionInfo> {
        self.get_json(&format!("/api/docs/{}/versions/next", segment(doc_id)))
    }

    /// Drops the uploaded new version (idempotent).
    pub fn drop_next_version(&self, doc_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("/api/docs/{}/versions/next", segment(doc_id)))
    }

    /// The new version replaces the deck → the lecture. 409 (with the reason) when busy, stale or not ready.
    pub fn apply_next_version(&self, doc_id: &str) -> Result<DocMeta> {
        self.send_empty(Method::POST, &format!("/api/docs/{}/versions/next/apply", segment(doc_id)))
    }

    /// The deck the last new version replaced comes back → the lecture. `from_rev`: the deck seen here (409 when it
    /// changed since, or there is nothing to undo).
    pub fn undo_last_version(&self, doc_id: &str, from_rev: u32) -> Result<DocMeta> {
        let body = UndoVersionRequest { from_rev: Some(from_rev) };
        self.send_json(Method::POST, &format!("/api/docs/{}/versions/undo", segment(doc_id)), &body)
    }

    pub fn math(&self, items: Vec<MathRequestItem>) -> Result<Vec<MathResult>> {
        let answer: MathResponse = self.send_json(Method::POST, "/api/math", &MathRequest { items })?;
        Ok(answer.results)
    }

    // The library's organisation (DESIGN §18).

    pub fn courses(&self) -> Result<Vec<Course>> {
        self.get_json("/api/courses")
    }

    pub fn layout(&self) -> Result<LibraryLayout> {
        self.get_json("/api/layout")
    }

    /// 409 when `base_revision` is not the server's arrangement any more.
    pub fn put_layout(&self, request: &PutLayoutRequest) -> Result<LibraryLayout> {
        self.send_json(Method::PUT, "/api/layout", request)
    }

    pub fn create_course(&self, request: &CreateCourseRequest) -> Result<Course> {
        self.send_json(Method::POST, "/api/courses", request)
    }

    /// 409 when `base_doc_ids` / `base_units` are not the course's any more.
    pub fn update_course(&self, course_id: &str, request: &UpdateCourseRequest) -> Result<Course> {
        self.send_json(Method::PATCH, &format!("/api/courses/{}", segment(course_id)), request)
    }

    pub fn delete_course(&self, course_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("/api/courses/{}", segment(course_id)))
    }

    pub fn create_group(&self, request: &CreateGroupRequest) -> Result<CourseGroup> {
        self.send_json(Method::POST, "/api/groups", request)
    }

    pub fn update_group(&self, group_id: &str, request: &UpdateGroupRequest) -> Result<CourseGroup> {
        self.send_json(Method::PATCH, &format!("/api/groups/{}", segment(group_id)), request)
    }

    pub fn delete_group(&self, group_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("/api/groups/{}", segment(group_id)))
    }

    /// Logs in with the access code: the new session's token. 401: a wrong code (the server's message).
    pub fn login(&self, code: &str) -> Result<String> {
        let body = serde_json::to_vec(&serde_json::json!({ "code": code })).map_err(|e| ApiError::Decode(e.to_string()))?;
        let (parts, _) = self.call(self.request(Method::POST, "/api/auth/login", body, Some("application/json"))?)?;
        parts
            .headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(session_token)
            .ok_or_else(|| ApiError::Decode("no session cookie in the login answer".into()))
    }

    /// Ends this client's session on the server (another computer's: "연결 대상 바꾸기" keeps it, this forgets it).
    pub fn logout(&self) -> Result<()> {
        self.call(self.request(Method::POST, "/api/auth/logout", Vec::new(), None)?).map(|_| ())
    }
}

/// The token of a `Set-Cookie: es_session=<token>; …` (an empty one clears the cookie: None).
/// A path segment (an id), percent-encoded.
pub fn segment(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>().replace('+', "%20")
}

/// The URL paths of a lecture's slide images (web/src/api.ts), with `v=` its deck revision (DocMeta.deck_rev, left
/// out at 0): the server caches them for good, and a new version of the PDF changes it.
pub mod slide_path {
    use super::segment;

    fn versioned(path: String, deck_rev: u32) -> String {
        if deck_rev == 0 { path } else { format!("{path}{}v={deck_rev}", if path.contains('?') { '&' } else { '?' }) }
    }

    /// The widths of the WebP display renditions (server/assets.ts VIEW_WIDTHS).
    pub const VIEW_WIDTHS: [u32; 2] = [1000, 1600];

    /// The display rendition of slide `slide` (1-based) at least `min_width` pixels wide, if any is.
    pub fn view(doc_id: &str, deck_rev: u32, slide: u32, min_width: f32) -> String {
        let width = VIEW_WIDTHS.into_iter().find(|w| *w as f32 >= min_width).unwrap_or(VIEW_WIDTHS[VIEW_WIDTHS.len() - 1]);
        versioned(format!("/api/docs/{}/view/{slide}.webp?w={width}", segment(doc_id)), deck_rev)
    }

    /// The 240 px thumbnail.
    pub fn thumb(doc_id: &str, deck_rev: u32, slide: u32) -> String {
        versioned(format!("/api/docs/{}/thumbs/{slide}.webp", segment(doc_id)), deck_rev)
    }

    /// A thumbnail of the pending new version; `created_at` (NextVersionInfo) tells two uploads apart.
    pub fn next_thumb(doc_id: &str, slide: u32, created_at: &str) -> String {
        format!("/api/docs/{}/versions/next/thumbs/{slide}.webp?t={}", segment(doc_id), segment(created_at))
    }
}

pub fn session_token(set_cookie: &str) -> Option<String> {
    let first = set_cookie.split(';').next()?.trim();
    let (name, value) = first.split_once('=')?;
    let value = value.trim().trim_matches('"');
    (name.trim() == SESSION_COOKIE && !value.is_empty()).then(|| value.to_string())
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| ApiError::Decode(e.to_string()))
}

/// 2xx is fine; anything else becomes an error with the server's `{ error }` message.
fn check_status(status: u16, body: &[u8]) -> Result<()> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    Err(status_error(status, body))
}

/// The error of a refused request (not 2xx): the server's `{ error }` message, or the status.
fn status_error(status: u16, body: &[u8]) -> ApiError {
    let message = serde_json::from_slice::<ErrorBody>(body).map(|b| b.error).unwrap_or_else(|_| format!("HTTP {status}"));
    if status == 401 { ApiError::Unauthorized(message) } else { ApiError::Status { status, message } }
}

/// The events of a stream, to `on_event` until it returns false or the stream ends.
fn read_events(mut reader: impl std::io::BufRead, mut on_event: impl FnMut(sse::Event) -> bool) -> Result<()> {
    let mut parser = sse::Parser::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {
                let text = String::from_utf8_lossy(&line);
                if let Some(event) = parser.line(text.trim_end_matches('\n'))
                    && !on_event(event)
                {
                    return Ok(());
                }
            }
            Err(e) => return Err(ApiError::Transport(e.to_string())),
        }
    }
}

/// The events of a turn's stream as StreamEvents (one this client does not know, from a newer server, is skipped).
fn turn_events(reader: impl std::io::BufRead, mut on_event: impl FnMut(StreamEvent) -> bool) -> Result<()> {
    read_events(reader, |event| serde_json::from_str::<StreamEvent>(&event.data).map_or(true, &mut on_event))
}

/// The Content-Type of an image by its first bytes, as the server tells them (server/attachments.ts sniffImageType):
/// PNG, JPEG, GIF, WebP, HEIC/HEIF and AVIF; None for anything else.
pub fn image_content_type(bytes: &[u8]) -> Option<&'static str> {
    const HEIF_BRANDS: [&[u8; 4]; 10] = [b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis", b"hevm", b"hevs", b"mif1", b"msf1"];
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if brand == b"avif" || brand == b"avis" {
            Some("image/avif")
        } else {
            HEIF_BRANDS.iter().any(|b| brand == *b).then_some("image/heif")
        }
    } else {
        None
    }
}

/// A failed exchange, in the app's language where the cause is known (remote.rs tells TLS failures apart).
fn transport(origin: &Url, err: ureq::Error) -> ApiError {
    ApiError::Transport(remote::describe_error(origin, &err))
}

/// The library organiser's routes (es_core::organizer), as the app runs its queue.
impl es_core::organizer::OrganizerApi for Client {
    type Error = ApiError;

    fn is_conflict(error: &ApiError) -> bool {
        matches!(error, ApiError::Status { status: 409, .. })
    }
    fn list_courses(&self) -> Result<Vec<Course>> {
        self.courses()
    }
    fn get_layout(&self) -> Result<LibraryLayout> {
        self.layout()
    }
    fn create_course(&self, body: &CreateCourseRequest) -> Result<Course> {
        Client::create_course(self, body)
    }
    fn update_course(&self, course_id: &str, body: &UpdateCourseRequest) -> Result<Course> {
        Client::update_course(self, course_id, body)
    }
    fn delete_course(&self, course_id: &str) -> Result<()> {
        Client::delete_course(self, course_id)
    }
    fn put_layout(&self, body: &PutLayoutRequest) -> Result<LibraryLayout> {
        Client::put_layout(self, body)
    }
    fn create_group(&self, body: &CreateGroupRequest) -> Result<CourseGroup> {
        Client::create_group(self, body)
    }
    fn update_group(&self, group_id: &str, body: &UpdateGroupRequest) -> Result<CourseGroup> {
        Client::update_group(self, group_id, body)
    }
    fn delete_group(&self, group_id: &str) -> Result<()> {
        Client::delete_group(self, group_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_ask_for_the_apps_language() {
        let client = Client::new(Url::parse("http://127.0.0.1:5399").unwrap(), Auth::None, "test");
        let request = client.request(Method::GET, "/api/health", Vec::new(), None).unwrap();
        assert_eq!(request.headers()["X-Easy-Study-Lang"], es_i18n::lang().id());
    }

    #[test]
    fn slide_paths_and_what_may_be_fetched() {
        assert_eq!(slide_path::view("os-5", 0, 3, 800.0), "/api/docs/os-5/view/3.webp?w=1000");
        assert_eq!(slide_path::view("os-5", 2, 3, 1200.0), "/api/docs/os-5/view/3.webp?w=1600&v=2");
        assert_eq!(slide_path::view("os-5", 0, 3, 3000.0), "/api/docs/os-5/view/3.webp?w=1600");
        assert_eq!(slide_path::thumb("os-5", 1, 1), "/api/docs/os-5/thumbs/1.webp?v=1");
        assert_eq!(segment("a b/c"), "a%20b%2Fc");
        let client = Client::new(Url::parse("http://127.0.0.1:5400/").unwrap(), Auth::Bearer("x".into()), "0");
        assert_eq!(client.path_of("http://127.0.0.1:5400/api/docs/a/view/1.webp?w=1000").as_deref(), Some("/api/docs/a/view/1.webp?w=1000"));
        assert_eq!(client.path_of("http://127.0.0.1:5401/api/docs"), None);
        assert_eq!(client.path_of("https://127.0.0.1:5400/api/docs"), None);
        assert_eq!(client.path_of("http://example.com/api/docs"), None);
    }

    #[test]
    fn session_cookies() {
        assert_eq!(session_token("es_session=abc123; Max-Age=2592000; Path=/; HttpOnly; SameSite=Strict").as_deref(), Some("abc123"));
        assert_eq!(session_token("es_session=; Max-Age=0; Path=/").as_deref(), None);
        assert_eq!(session_token("other=1; Path=/"), None);
        assert_eq!(session_token("es_session=\"q\"").as_deref(), Some("q"));
    }

    #[test]
    fn error_answers_carry_the_servers_message() {
        assert_eq!(check_status(204, b""), Ok(()));
        assert_eq!(
            check_status(400, "{\"error\":\"요청 본문이 올바르지 않습니다\"}".as_bytes()),
            Err(ApiError::Status { status: 400, message: "요청 본문이 올바르지 않습니다".into() })
        );
        assert_eq!(check_status(401, b"{\"error\":\"login required\"}"), Err(ApiError::Unauthorized("login required".into())));
        assert_eq!(check_status(502, b"<html>"), Err(ApiError::Status { status: 502, message: "HTTP 502".into() }));
    }

    /// The refusals of a turn as tests/contract/fixtures has them: busy and another deck are both 409.
    #[test]
    fn refused_turns_tell_busy_from_another_deck() {
        let fixture = |name: &str| std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/contract/fixtures").join(name)).unwrap();
        let busy = fixture("chat-busy.json");
        assert_eq!(turn_error(409, &busy), TurnError::Busy(serde_json::from_slice::<ErrorBody>(&busy).unwrap().error));
        let changed = fixture("chat-deck-changed.json");
        assert!(matches!(turn_error(409, &changed), TurnError::DeckChanged { deck_rev: 0, ref message } if !message.is_empty()));
        assert!(matches!(turn_error(400, &fixture("chat-refused.json")), TurnError::Api(ApiError::Status { status: 400, .. })));
        assert_eq!(turn_error(409, b"<html>"), TurnError::Busy("HTTP 409".into()));
        assert_eq!(turn_error(401, b"{\"error\":\"x\"}"), TurnError::Api(ApiError::Unauthorized("x".into())));
    }

    #[test]
    fn a_turns_stream_reads_as_stream_events() {
        // Pings and an event of a newer server are skipped; a false from the callback stops reading.
        let stream = ": ping\n\nevent: delta\ndata: {\"type\":\"delta\",\"text\":\"a\"}\n\nevent: later\ndata: {\"type\":\"later\"}\n\n\
                      event: status\ndata: {\"type\":\"status\",\"text\":\"\"}\n\nevent: delta\ndata: {\"type\":\"delta\",\"text\":\"b\"}\n\n";
        let mut seen = Vec::new();
        turn_events(stream.as_bytes(), |event| {
            seen.push(event);
            seen.len() < 2
        })
        .unwrap();
        assert_eq!(seen, vec![StreamEvent::Delta { text: "a".into() }, StreamEvent::Status { text: "".into() }]);
    }

    #[test]
    fn attachment_uploads_and_paths() {
        assert_eq!(image_content_type(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(image_content_type(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(image_content_type(b"GIF89a.."), Some("image/gif"));
        assert_eq!(image_content_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_content_type(b"\0\0\0\x18ftypheic"), Some("image/heif"));
        assert_eq!(image_content_type(b"\0\0\0\x18ftypavif"), Some("image/avif"));
        assert_eq!(image_content_type(b"\0\0\0\x18ftypisom"), None);
        assert_eq!(image_content_type(b"<svg"), None);
        assert_eq!(Client::attachment_path("os-5", "att-0123456789abcdef"), "/api/docs/os-5/attachments/att-0123456789abcdef");
    }
}
