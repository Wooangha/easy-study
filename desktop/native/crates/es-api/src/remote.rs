//! "다른 컴퓨터에 연결" (DESIGN §19): checking a remote easy-study server and logging in, with an error the user can
//! act on (ported from desktop/src-tauri/src/remote.rs):
//! - plain http only to addresses on this network (private, link-local, loopback, Tailscale's 100.64/10, IPv6 ULA;
//!   `.local` names resolve to those): the access code and the session would otherwise cross the internet unencrypted;
//! - https only with a certificate this computer trusts (the OS's own verifier and trust store);
//! - a server older than the app (no `api` in its health answer, or a lower one) is told, not half used.

use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;

use url::Url;

use crate::{API_VERSION, ApiError, Auth, AuthStatusResponse, Client, HealthResponse};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

pub const URL_EXAMPLE: &str = "http://192.168.0.10:5180";

/// The origin (scheme://host:port/) of what the user typed. No scheme = http.
pub fn parse(input: &str) -> Result<Url, String> {
    let texts = &es_i18n::msg().remote;
    let input = input.trim();
    if input.is_empty() {
        return Err((texts.enter_address)(URL_EXAMPLE));
    }
    let with_scheme = if input.contains("://") { input.to_string() } else { format!("http://{input}") };
    let mut url = Url::parse(&with_scheme).map_err(|_| (texts.bad_address)(URL_EXAMPLE))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(texts.http_only.into());
    }
    if url.host_str().unwrap_or("").is_empty() {
        return Err((texts.no_host)(URL_EXAMPLE));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(texts.no_credentials.into());
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// Whether `host` (of a URL) is this computer itself: loopback addresses and `localhost`.
pub fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Addresses that stay on this computer or this network (including Tailscale's CGNAT range).
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// The address resolves, plain http stays on this network, and a TCP connection gets through (the OS error of each
/// address that refused tells the macOS Local Network case apart).
pub fn check_address(origin: &Url) -> Result<(), String> {
    let texts = &es_i18n::msg().remote;
    let host = origin.host_str().unwrap_or_default().to_string();
    let port = origin.port_or_known_default().unwrap_or(80);
    let addrs: Vec<SocketAddr> = origin.socket_addrs(|| None).map_err(|_| (texts.unresolved)(&host))?;
    if addrs.is_empty() {
        return Err((texts.unresolved_short)(&host));
    }
    if origin.scheme() != "https"
        && let Some(public) = addrs.iter().find(|a| !is_private(a.ip()))
    {
        let ip = public.ip().to_string();
        let shown = if host.trim_matches(['[', ']']) == ip { host.clone() } else { format!("{host}({ip})") };
        return Err((texts.public_http)(&shown));
    }
    let mut failures: Vec<(IpAddr, Option<i32>)> = Vec::new();
    for a in &addrs {
        match TcpStream::connect_timeout(a, CONNECT_TIMEOUT) {
            Ok(_) => return Ok(()),
            Err(e) => failures.push((a.ip(), e.raw_os_error())),
        }
    }
    Err(connect_failure_message(&host, port, &failures, cfg!(target_os = "macos")))
}

/// macOS (errno): no route to the host / the network. Also what a connection gets while macOS 15+ keeps the app off
/// the local network (Local Network privacy: asked once, per app; loopback is exempt).
const MACOS_UNREACHABLE: [i32; 2] = [65, 51];

/// Why no address of `host` accepted the connection (`failures`: each address with its OS error code).
fn connect_failure_message(host: &str, port: u16, failures: &[(IpAddr, Option<i32>)], macos: bool) -> String {
    let texts = &es_i18n::msg().remote;
    let mut msg = (texts.connect_failed)(host, port);
    let local_network = failures
        .iter()
        .any(|(ip, code)| is_private(*ip) && !ip.is_loopback() && code.is_some_and(|c| MACOS_UNREACHABLE.contains(&c)));
    if macos && local_network {
        msg.push_str(texts.local_network);
    }
    msg
}

/// What kind of TLS failure a rustls error is.
#[derive(Debug, PartialEq, Eq)]
enum TlsFailure {
    /// The server answered something that is not TLS (a plain http server on that port).
    NotTls,
    /// A certificate this computer does not accept.
    Certificate,
    Other,
}

fn tls_failure(err: &rustls::Error) -> TlsFailure {
    match err {
        rustls::Error::InvalidCertificate(_) | rustls::Error::InvalidCertRevocationList(_) => TlsFailure::Certificate,
        rustls::Error::InvalidMessage(_) | rustls::Error::InappropriateMessage { .. } | rustls::Error::InappropriateHandshakeMessage { .. } => {
            TlsFailure::NotTls
        }
        _ => TlsFailure::Other,
    }
}

/// A rustls error somewhere in a ureq error (ureq passes some on inside an io::Error).
fn rustls_error(err: &ureq::Error) -> Option<&rustls::Error> {
    match err {
        ureq::Error::Rustls(e) => Some(e),
        ureq::Error::Io(io) => io.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()),
        _ => None,
    }
}

/// A failed exchange with `origin`, for the user.
pub fn describe_error(origin: &Url, err: &ureq::Error) -> String {
    let texts = &es_i18n::msg().remote;
    let host = origin.host_str().unwrap_or_default();
    let port = origin.port_or_known_default().unwrap_or(80);
    if let Some(tls) = rustls_error(err) {
        let detail = tls.to_string();
        return match tls_failure(tls) {
            TlsFailure::NotTls => (texts.not_https)(host, port, &detail),
            TlsFailure::Certificate => (texts.untrusted)(host, &detail),
            TlsFailure::Other => (texts.tls_failed)(host, port, &detail),
        };
    }
    match err {
        ureq::Error::HostNotFound => (texts.unresolved)(host),
        ureq::Error::ConnectionFailed => (texts.connect_failed)(host, port),
        ureq::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::HostUnreachable) => {
            (texts.connect_failed)(host, port)
        }
        other => (texts.receive_failed)(host, port, &other.to_string()),
    }
}

/// Asks `GET /api/auth/status` without a login: whether `origin` is an easy-study server and whether it needs one.
pub fn probe(origin: &Url, app_version: &str) -> Result<AuthStatusResponse, String> {
    check_address(origin)?;
    let texts = &es_i18n::msg().remote;
    match Client::new(origin.clone(), Auth::None, app_version).auth_status() {
        Ok(status) => Ok(status),
        Err(ApiError::Status { status, .. }) if (300..400).contains(&status) => Err((texts.redirected)(origin.as_str(), "?")),
        Err(ApiError::Status { status, .. }) => Err((texts.not_easy_study)(origin.as_str(), status)),
        Err(ApiError::Decode(_)) => Err((texts.not_easy_study)(origin.as_str(), 200)),
        Err(e) => Err(e.to_string()),
    }
}

/// A server the app can use: the client, its health answer, and the login session to keep (remote servers).
pub struct Connected {
    pub client: Client,
    pub health: HealthResponse,
    pub session: Option<String>,
}

/// The server answers to the API this app speaks (shared/types.ts API_VERSION).
pub fn check_version(origin: &Url, health: &HealthResponse) -> Result<(), String> {
    if health.api.is_some_and(|api| api >= API_VERSION) {
        return Ok(());
    }
    let version = health.version.clone().unwrap_or_else(|| "?".into());
    Err((es_i18n::msg().server.too_old)(origin.as_str(), &version))
}

/// Connects to another computer's server: the address, then the login (a new access code, else the session kept from
/// before), then its version.
pub fn connect(origin: &Url, code: Option<&str>, saved_session: Option<&str>, app_version: &str) -> Result<Connected, String> {
    let texts = &es_i18n::msg().remote;
    let status = probe(origin, app_version)?;
    let anonymous = Client::new(origin.clone(), Auth::None, app_version);
    let (auth, session) = if !status.auth_required {
        (Auth::None, None)
    } else if let Some(code) = code.map(str::trim).filter(|c| !c.is_empty()) {
        match anonymous.login(code) {
            Ok(token) => (Auth::Session(token.clone()), Some(token)),
            Err(ApiError::Unauthorized(_)) => return Err(texts.code_wrong.into()),
            Err(e) => return Err(e.to_string()),
        }
    } else if let Some(token) = saved_session {
        let client = Client::new(origin.clone(), Auth::Session(token.to_string()), app_version);
        match client.auth_status() {
            Ok(s) if s.authenticated => (Auth::Session(token.to_string()), Some(token.to_string())),
            Ok(_) => return Err(texts.code_needed.into()),
            Err(e) => return Err(e.to_string()),
        }
    } else {
        return Err(texts.code_needed.into());
    };
    let client = Client::new(origin.clone(), auth, app_version);
    let health = client.health().map_err(|e| e.to_string())?;
    check_version(origin, &health)?;
    Ok(Connected { client, health, session })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_origins() {
        assert_eq!(parse("192.168.0.10:5180").unwrap().as_str(), "http://192.168.0.10:5180/");
        assert_eq!(parse(" https://mac.tail1234.ts.net/x?y#z ").unwrap().as_str(), "https://mac.tail1234.ts.net/");
        assert!(parse("ftp://host").is_err());
        assert!(parse("http://user:pw@host").is_err());
        assert!(parse("").is_err());
        es_i18n::with_lang(es_i18n::Lang::En, || {
            assert_eq!(parse("").unwrap_err(), "Enter the address of the computer to connect to (e.g. http://192.168.0.10:5180).");
        });
    }

    #[test]
    fn loopback_and_private_addresses() {
        for host in ["127.0.0.1", "localhost", "LOCALHOST", "[::1]", "::1", "127.5.5.5"] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in ["192.168.0.10", "my-mac.local", "[fd7a:115c:a1e0::1]", "localhost.example", ""] {
            assert!(!is_loopback_host(host), "{host}");
        }
        for ip in ["127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.0.2", "169.254.1.1", "100.100.1.1", "::1", "fd7a:115c:a1e0::1", "fe80::1", "::ffff:192.168.1.1"] {
            assert!(is_private(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "100.128.0.1", "172.32.0.1", "2001:4860:4860::8888"] {
            assert!(!is_private(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn unreachable_lan_hosts_mention_local_network_privacy_on_macos() {
        let lan: IpAddr = "192.168.0.10".parse().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let hint = "로컬 네트워크에서 easy-study를 켠 뒤";
        assert!(connect_failure_message("192.168.0.10", 5180, &[(lan, Some(65))], true).contains(hint));
        assert!(!connect_failure_message("192.168.0.10", 5180, &[(lan, Some(65))], false).contains(hint));
        assert!(!connect_failure_message("192.168.0.10", 5180, &[(lan, Some(61))], true).contains(hint));
        assert!(!connect_failure_message("127.0.0.1", 5180, &[(loopback, Some(65))], true).contains(hint));
    }

    #[test]
    fn public_http_is_refused_before_connecting() {
        let err = check_address(&Url::parse("http://8.8.8.8:5180/").unwrap()).unwrap_err();
        assert!(err.contains("이 네트워크 밖의 주소예요"), "{err}");
    }

    #[test]
    fn tls_failures_are_told_apart() {
        use rustls::{CertificateError, Error, InvalidMessage};
        assert_eq!(tls_failure(&Error::InvalidMessage(InvalidMessage::InvalidContentType)), TlsFailure::NotTls);
        assert_eq!(tls_failure(&Error::InvalidCertificate(CertificateError::UnknownIssuer)), TlsFailure::Certificate);
        assert_eq!(tls_failure(&Error::InvalidCertificate(CertificateError::Expired)), TlsFailure::Certificate);
        assert_eq!(tls_failure(&Error::HandshakeNotComplete), TlsFailure::Other);
        let origin = Url::parse("https://mac.local/").unwrap();
        let msg = describe_error(&origin, &ureq::Error::Rustls(Error::InvalidCertificate(CertificateError::UnknownIssuer)));
        assert!(msg.contains("인증서를 이 컴퓨터가 신뢰하지 않아요"), "{msg}");
        let msg = describe_error(&origin, &ureq::Error::Rustls(Error::InvalidMessage(InvalidMessage::InvalidContentType)));
        assert!(msg.contains("HTTPS로 응답하지 않아요"), "{msg}");
    }

    #[test]
    fn old_servers_are_told() {
        let origin = Url::parse("http://192.168.0.10:5180/").unwrap();
        let health = |api: Option<u32>| HealthResponse {
            ok: true,
            providers: vec![],
            library_dir: String::new(),
            version: Some("0.6.18".into()),
            api,
            features: None,
        };
        assert!(check_version(&origin, &health(Some(API_VERSION))).is_ok());
        let err = check_version(&origin, &health(None)).unwrap_err();
        assert!(err.contains("0.6.18") && err.contains("오래됐어요"), "{err}");
    }
}
