//! The recording requests (es_api::recordings) against a small local HTTP server: what goes over the wire (a file
//! upload streamed with its length, the uploader's requests), and what comes back (a 409 that names the busy
//! recording, Retry-After, a timeout, a refused connection, a download, an event stream).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use es_api::recordings::{CreateRecordingError, parse_retry_after};
use es_api::{Auth, Client};
use es_core::recording::uploader::{HttpResult, Method, SendFailure, UploadBody, UploadRequest};
use es_core::types::{CreateLiveRecordingRequest, RecordingLanguage};
use serde_json::json;
use url::Url;

/// What the server was sent.
#[derive(Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

fn read_request(stream: &mut BufReader<TcpStream>) -> Seen {
    let mut line = String::new();
    stream.read_line(&mut line).unwrap();
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        stream.read_line(&mut h).unwrap();
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (n, v) = h.split_once(':').unwrap();
        headers.push((n.trim().to_string(), v.trim().to_string()));
    }
    let len: usize = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("content-length")).map_or(0, |(_, v)| v.parse().unwrap());
    let mut body = vec![0; len];
    stream.read_exact(&mut body).unwrap();
    Seen { method, path, headers, body }
}

/// A server that answers one request with `answer` (a whole HTTP response) after `delay`, and reports what it saw.
fn serve_once(answer: String, delay: Duration) -> (Client, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let seen = read_request(&mut reader);
        let _ = tx.send(seen);
        thread::sleep(delay);
        let _ = reader.get_mut().write_all(answer.as_bytes());
    });
    let client = Client::new(Url::parse(&format!("http://127.0.0.1:{port}")).unwrap(), Auth::None, "test");
    (client, rx)
}

fn response(status: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (n, v) in headers {
        out.push_str(&format!("{n}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out
}

fn recording_json(id: &str) -> serde_json::Value {
    json!({
        "id": id, "docId": "d1", "title": "녹음", "source": "live", "status": "recording", "language": "ko",
        "model": "turbo", "liveTranscribe": true, "createdAt": "2026-12-11T00:00:00.000Z", "durationSec": 12.5,
        "transcriptStatus": "running", "transcribedSec": 10, "alignment": "timeline", "hasManualMarkers": false,
        "playback": null
    })
}

#[test]
fn a_recording_file_is_streamed_with_its_length_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("강의 1.m4a");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(&file, &data).unwrap();
    let body = recording_json("r1").to_string();
    let (client, seen) = serve_once(response("201 Created", &[("Content-Type", "application/json")], &body), Duration::ZERO);
    let mut last = (0, 0);
    let info = client
        .upload_recording("d1", &file, "강의 1.m4a", Some(RecordingLanguage::Ko), Some("turbo"), &mut |done, total| {
            last = (done, total);
            true
        })
        .unwrap();
    assert_eq!(info.id, "r1");
    assert_eq!(last, (300_000, 300_000));
    let seen = seen.recv().unwrap();
    assert_eq!((seen.method.as_str(), seen.path.as_str()), ("POST", "/api/docs/d1/recordings/upload"));
    assert_eq!(seen.header("content-length"), Some("300000"));
    assert_eq!(seen.header("transfer-encoding"), None, "not chunked");
    assert_eq!(seen.header("x-filename"), Some("%EA%B0%95%EC%9D%98%201.m4a"));
    assert_eq!(seen.header("x-language"), Some("ko"));
    assert_eq!(seen.header("x-model"), Some("turbo"));
    assert_eq!(seen.body, data);
}

#[test]
fn a_cancelled_upload_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.wav");
    std::fs::write(&file, vec![0u8; 2_000_000]).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut sink = vec![0; 64 * 1024];
        while stream.read(&mut sink).is_ok_and(|n| n > 0) {}
    });
    let client = Client::new(Url::parse(&format!("http://127.0.0.1:{port}")).unwrap(), Auth::None, "test");
    let result = client.upload_recording("d1", &file, "a.wav", None, None, &mut |done, _| done < 500_000);
    assert!(result.is_err());
}

#[test]
fn the_uploaders_requests_get_their_answer_whatever_the_status() {
    let (client, seen) = serve_once(response("409 Conflict", &[("Content-Type", "application/json"), ("Retry-After", "3")], r#"{"offset":64000}"#), Duration::ZERO);
    let req = UploadRequest { method: Method::Post, path: "/api/docs/d1/recordings/r1/audio?offset=96000".into(), body: UploadBody::Audio(vec![1, 2, 3, 4]), timeout_ms: 5000 };
    let got = client.send_upload(&req).unwrap();
    assert_eq!(got, HttpResult { status: 409, json: json!({ "offset": 64000 }), retry_after: 3 });
    let seen = seen.recv().unwrap();
    assert_eq!((seen.method.as_str(), seen.path.as_str()), ("POST", "/api/docs/d1/recordings/r1/audio?offset=96000"));
    assert_eq!(seen.header("content-type"), Some("application/octet-stream"));
    assert_eq!(seen.body, [1, 2, 3, 4]);

    let (client, seen) = serve_once(response("200 OK", &[], "not json"), Duration::ZERO);
    let req = UploadRequest { method: Method::Post, path: "/api/docs/d1/recordings/r1/slides".into(), body: UploadBody::Json("[]".into()), timeout_ms: 5000 };
    assert_eq!(client.send_upload(&req).unwrap(), HttpResult { status: 200, json: serde_json::Value::Null, retry_after: 0 });
    assert_eq!(seen.recv().unwrap().header("content-type"), Some("application/json"));
}

#[test]
fn no_answer_in_time_is_a_timeout_and_no_server_is_a_network_failure() {
    let (client, _seen) = serve_once(response("200 OK", &[], "{}"), Duration::from_secs(3));
    let req = UploadRequest { method: Method::Get, path: "/api/docs/d1/recordings/r1".into(), body: UploadBody::None, timeout_ms: 300 };
    assert_eq!(client.send_upload(&req), Err(SendFailure::Timeout));
    // Windows refuses a connection to a closed port only after its retries (about 2 s): time enough to hear it.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let client = Client::new(Url::parse(&format!("http://127.0.0.1:{port}")).unwrap(), Auth::None, "test");
    let req = UploadRequest { timeout_ms: 15_000, ..req };
    assert_eq!(client.send_upload(&req), Err(SendFailure::Network));
}

#[test]
fn a_busy_server_names_the_recording_that_runs() {
    let body = json!({ "error": "다른 녹음이 진행 중이에요", "recording": recording_json("other") }).to_string();
    let (client, seen) = serve_once(response("409 Conflict", &[("Content-Type", "application/json")], &body), Duration::ZERO);
    let request = CreateLiveRecordingRequest { title: Some("녹음".into()), live_transcribe: Some(true), ..Default::default() };
    match client.create_live_recording("d1", &request) {
        Err(CreateRecordingError::Busy(r)) => assert_eq!(r.id, "other"),
        other => panic!("{other:?}"),
    }
    let seen = seen.recv().unwrap();
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&seen.body).unwrap(), json!({ "title": "녹음", "liveTranscribe": true }));
    let (client, _) = serve_once(response("409 Conflict", &[], r#"{"error":"x"}"#), Duration::ZERO);
    assert!(matches!(client.create_live_recording("d1", &request), Err(CreateRecordingError::Api(_))), "a 409 without a recording");
}

#[test]
fn the_audio_is_downloaded_into_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("audio");
    let data = "RIFF....WAVE".repeat(10_000);
    let (client, seen) = serve_once(response("200 OK", &[("Content-Type", "audio/wav")], &data), Duration::ZERO);
    let mut last = (0, 0);
    let ct = client
        .download_recording_audio("d1", "r1", &dest, &mut |done, total| {
            last = (done, total);
            true
        })
        .unwrap();
    assert_eq!(ct, "audio/wav");
    assert_eq!(std::fs::read(&dest).unwrap(), data.as_bytes());
    assert_eq!(last, (data.len() as u64, data.len() as u64));
    assert_eq!(seen.recv().unwrap().path, "/api/docs/d1/recordings/r1/audio");
    let (client, _) = serve_once(response("404 Not Found", &[], r#"{"error":"없어요"}"#), Duration::ZERO);
    let err = client.download_recording_audio("d1", "r1", &dest, &mut |_, _| true).unwrap_err();
    assert_eq!(err.to_string(), "없어요");
}

#[test]
fn the_event_stream_opens_then_gives_its_events() {
    let sse = "event: status\ndata: {\"a\":1}\n\n: ping\n\nevent: segment\ndata: {\"b\":2}\n\n";
    let (client, seen) = serve_once(response("200 OK", &[("Content-Type", "text/event-stream")], sse), Duration::ZERO);
    let mut opened = false;
    let mut events = Vec::new();
    client
        .recording_events("d1", "r1", Some(7), || opened = true, |e| {
            events.push((e.event, e.data));
            true
        })
        .unwrap();
    assert!(opened);
    assert_eq!(events, [("status".to_string(), "{\"a\":1}".to_string()), ("segment".to_string(), "{\"b\":2}".to_string())]);
    assert_eq!(seen.recv().unwrap().path, "/api/docs/d1/recordings/r1/events?since=7");
}

#[test]
fn retry_after_reads_seconds_and_dates() {
    let now: jiff::Timestamp = "2026-12-11T00:00:00Z".parse().unwrap();
    assert_eq!(parse_retry_after(Some(" 12 "), now), Some(12));
    assert_eq!(parse_retry_after(Some("Fri, 11 Dec 2026 00:00:05 GMT"), now), Some(5));
    assert_eq!(parse_retry_after(Some("Thu, 10 Dec 2026 00:00:05 GMT"), now), Some(0));
    assert_eq!(parse_retry_after(Some("soon"), now), None);
    assert_eq!(parse_retry_after(Some(""), now), None);
    assert_eq!(parse_retry_after(None, now), None);
}
