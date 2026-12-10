//! The bundled server, started the way the app starts it (es-shell) and asked the way the app asks (es-api): ready
//! line, health with the API revision, the lecture list, formulas, and a clean stop. Uses the repository's
//! desktop/resources (desktop/scripts/prepare.mjs, or pack-server.mjs after `npm run build`); skipped without them.
//! A temporary library and an ephemeral port: never the user's library or the ports of their running apps.

use std::sync::mpsc;
use std::time::Duration;

use es_api::{Auth, Client, MathRequestItem, MathResult};
use es_shell::server::{Event, LocalServer, StartOptions};

#[test]
fn the_bundled_server_starts_answers_and_stops() {
    let resources = es_shell::paths::resource_dir().unwrap();
    if !resources.join("server/dist-server/server/index.js").is_file() || !es_shell::server::node_path(&resources).is_file() {
        eprintln!("skipped: no bundled server in {}", resources.display());
        return;
    }
    let home = std::env::temp_dir().join(format!("es-local-server-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let server = LocalServer::start(
        StartOptions {
            resources,
            library: home.join("library"),
            models: home.join("models"),
            log_dir: home.join("logs"),
            port,
            share: false,
            reset_code: false,
            path_env: std::env::var("PATH").unwrap_or_default(),
            lang: "ko",
        },
        move |event| {
            let _ = tx.lock().unwrap().send(event);
        },
    )
    .unwrap();
    let ready = match rx.recv_timeout(Duration::from_secs(60)).unwrap() {
        Event::Ready(ready) => ready,
        other => panic!("{other:?}; log tail: {:?}", server.tail()),
    };
    assert_eq!(ready.url, format!("http://127.0.0.1:{port}"));
    assert_eq!(ready.share, None);

    let client = Client::new(url::Url::parse(&ready.url).unwrap(), Auth::None, "test");
    let health = client.health().unwrap();
    assert!(health.ok);
    assert_eq!(health.api, Some(es_api::API_VERSION));
    assert!(health.has_feature("math"));
    es_api::remote::check_version(client.origin(), &health).unwrap();
    assert!(client.docs().unwrap().is_empty());
    let status = client.auth_status().unwrap();
    assert!(!status.auth_required && status.authenticated);
    let math = client.math(vec![MathRequestItem { tex: "x^2".into(), display: false }, MathRequestItem { tex: "\\bad".into(), display: true }]).unwrap();
    assert!(matches!(&math[0], MathResult::Rendered(r) if r.svg.starts_with("<svg") && r.width_ex > 0.0));
    assert!(matches!(&math[1], MathResult::Error(e) if e.error.contains("\\bad")));
    // An SSE stream: the annotation events of a lecture that does not exist end with an error answer.
    let missing = client.stream::<()>(es_api::Method::GET, "/api/docs/nope/annotations/events", None, |_| true);
    assert!(missing.is_err());

    let how = server.stop().expect("it was running");
    assert!(how.contains("종료 코드 0"), "{how}");
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "no event after stop");
    assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok(), "the port is free again");
    let log = std::fs::read_to_string(home.join("logs/server.log")).unwrap();
    assert!(log.contains("EASY_STUDY_READY"));
    std::fs::remove_dir_all(&home).unwrap();
}
