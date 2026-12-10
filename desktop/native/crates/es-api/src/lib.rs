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

pub mod remote;
pub mod sse;
pub mod types;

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
/// The largest answer read into memory (a slide image is well below).
const MAX_BODY: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    None,
    /// `Authorization: Bearer <access code>`.
    Bearer(String),
    /// `Cookie: es_session=<token>`.
    Session(String),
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
        let mut builder = http::Request::builder().method(method).uri(self.url(path)).header("Accept", "application/json");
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

    pub fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        Ok(self.call(self.request(Method::GET, path, Vec::new(), None)?)?.1)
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

    /// A server-sent event stream (GET without a body, POST with a JSON one): `on_event` until it returns false or
    /// the server ends the stream. No timeout: the server pings every few seconds.
    pub fn stream<B: Serialize>(&self, method: Method, path: &str, body: Option<&B>, mut on_event: impl FnMut(sse::Event) -> bool) -> Result<()> {
        let (bytes, ct) = match body {
            Some(b) => (serde_json::to_vec(b).map_err(|e| ApiError::Decode(e.to_string()))?, Some("application/json")),
            None => (Vec::new(), None),
        };
        let mut request = self.request(method, path, bytes, ct)?;
        request.headers_mut().insert("Accept", http::HeaderValue::from_static("text/event-stream"));
        let response = self.agent.run(request).map_err(|e| transport(&self.origin, e))?;
        let (parts, body) = response.into_parts();
        let mut reader = std::io::BufReader::new(body.into_reader());
        if !parts.status.is_success() {
            let mut answer = Vec::new();
            let _ = (&mut reader).take(64 * 1024).read_to_end(&mut answer);
            check_status(parts.status.as_u16(), &answer)?;
        }
        let mut parser = sse::Parser::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            match std::io::BufRead::read_until(&mut reader, b'\n', &mut line) {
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

    pub fn math(&self, items: Vec<MathRequestItem>) -> Result<Vec<MathResult>> {
        let answer: MathResponse = self.send_json(Method::POST, "/api/math", &MathRequest { items })?;
        Ok(answer.results)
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
    let message = serde_json::from_slice::<ErrorBody>(body).map(|b| b.error).unwrap_or_else(|_| format!("HTTP {status}"));
    Err(if status == 401 { ApiError::Unauthorized(message) } else { ApiError::Status { status, message } })
}

/// A failed exchange, in the app's language where the cause is known (remote.rs tells TLS failures apart).
fn transport(origin: &Url, err: ureq::Error) -> ApiError {
    ApiError::Transport(remote::describe_error(origin, &err))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
