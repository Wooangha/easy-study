//! The app's screens, drawn without a window on the screen (GPUI's headless renderer: Metal on macOS, wgpu on Linux)
//! against the bundled server with a small library made for the test: the library (tree, a course with sections,
//! 미분류) and a lecture's slides. Checks what the views hold; with ES_UI_SNAPSHOTS=<dir> it also writes each screen as
//! a PNG there, to look at. Its own `main` (harness = false): macOS wants the UI on the main thread.
//!
//! Skipped without desktop/resources (the bundled server) or without a GPU renderer.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use easy_study::images::ServerImages;
use easy_study::workspace::{Screen, Shelf, Workspace};
use es_api::{Auth, Client, CourseUnit, CreateCourseRequest, CreateGroupRequest, UpdateCourseRequest};
use es_shell::server::{Event, LocalServer, StartOptions};
use gpui_kit::*;

fn main() {
    let resources = es_shell::paths::resource_dir().unwrap();
    if !resources.join("server/dist-server/server/index.js").is_file() || !es_shell::server::node_path(&resources).is_file() {
        eprintln!("ui: skipped, no bundled server in {}", resources.display());
        return;
    }
    let home = std::env::temp_dir().join(format!("es-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let (server, url) = start_server(resources, &home);
    let client = Client::new(url::Url::parse(&url).unwrap(), Auth::None, "test");
    let seeded = seed(&client);
    let health = client.health().unwrap();

    let platform = gpui_kit::platform::current_platform(true);
    let mut cx = HeadlessAppContext::with_platform(platform.text_system(), Arc::new(gpui_kit::assets::Assets), || {
        gpui_kit::platform::current_headless_renderer()
    });
    cx.allow_parking();
    let images = ServerImages::new();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_http_client(images.clone());
        easy_study::viewer::bind_keys(cx);
    });
    let slot: Rc<RefCell<Option<Entity<Workspace>>>> = Rc::default();
    let ui_file = home.join("ui-state.json");
    let window = {
        let slot = slot.clone();
        let images = images.clone();
        cx.open_window(size(px(1280.), px(840.)), move |window, cx| {
            let ws = cx.new(|cx| Workspace::new(client, health, None, &images, ui_file, window, cx));
            *slot.borrow_mut() = Some(ws.clone());
            cx.new(|cx| gpui_kit::base::Root::new(ws, window, cx))
        })
        .unwrap()
    };
    let window: AnyWindowHandle = window.into();
    let ws = slot.borrow().clone().unwrap();
    let out = std::env::var_os("ES_UI_SNAPSHOTS").map(PathBuf::from);

    // The library: the first course of the arrangement is chosen (운영체제, in 2026-2학기 › 전공).
    settle(&mut cx, window, |cx| ws.read(cx).lib.courses.ready().is_some() && ws.read(cx).lib.docs.ready().is_some());
    let (shelf, tree, described) = cx.update(|cx| {
        let w = ws.read(cx);
        (w.shelf.clone(), w.lib.layout.order.len(), format!("{:?} {:?}", w.lib.layout, w.courses().iter().map(|c| (&c.id, &c.title)).collect::<Vec<_>>()))
    });
    assert_eq!(shelf, Shelf::Course(seeded.os.clone()), "{described}");
    assert_eq!(tree, 3, "2026-2학기, 선형대수, 빈 그룹");
    wait_for_images(&mut cx, window);
    snapshot(&mut cx, window, out.as_ref(), "library");

    // A folded group and section, 미분류.
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.toggle_collapsed(es_core::layout::collapse_key::unit(&seeded.os, "u00000002"), cx);
            w.choose_shelf(Shelf::Uncategorized, cx);
        })
    });
    settle(&mut cx, window, |_| true);
    wait_for_images(&mut cx, window);
    snapshot(&mut cx, window, out.as_ref(), "uncategorized");

    // A lecture: its slides, then the next ones by key.
    let lecture = seeded.lectures[1].clone();
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.open_lecture(&lecture, window, cx))).unwrap();
    settle(&mut cx, window, |cx| matches!(ws.read(cx).screen, Screen::Lecture(_)));
    wait_for_images(&mut cx, window);
    snapshot(&mut cx, window, out.as_ref(), "lecture");
    let viewer = match &cx.update(|cx| match &ws.read(cx).screen {
        Screen::Lecture(v) => Some(v.clone()),
        Screen::Library => None,
    }) {
        Some(v) => v.clone(),
        None => unreachable!(),
    };
    cx.update(|cx| assert_eq!(viewer.read(cx).doc.id, lecture));

    // Back to the library: the lecture's course is chosen, and the next launch reopens it there.
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.back_to_library(window, cx))).unwrap();
    settle(&mut cx, window, |cx| matches!(ws.read(cx).screen, Screen::Library));
    cx.update(|cx| assert_eq!(ws.read(cx).shelf, Shelf::Course(seeded.os.clone())));

    drop(cx);
    let how = server.stop().expect("it was running");
    assert!(how.contains("종료 코드 0") || how.contains("exit code 0"), "{how}");
    std::fs::remove_dir_all(&home).unwrap();
    eprintln!("ui: ok");
}

fn start_server(resources: PathBuf, home: &std::path::Path) -> (LocalServer, String) {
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
    match rx.recv_timeout(Duration::from_secs(60)).unwrap() {
        Event::Ready(ready) => (server, ready.url),
        other => panic!("{other:?}; log tail: {:?}", server.tail()),
    }
}

struct Seeded {
    os: String,
    lectures: Vec<String>,
}

/// 2026-2학기 › 전공 › {운영체제 (4 lectures, 2 sections), 컴파일러}, 선형대수, 빈 그룹, and a lecture in 미분류.
fn seed(client: &Client) -> Seeded {
    let pdf = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../samples/sample-lecture.pdf")).unwrap();
    let names = ["운영체제 1강 - 프로세스", "운영체제 2강 - 스레드", "운영체제 3강 - 스케줄링", "운영체제 4강 - 동기화", "컴파일러 1강", "선형대수 1강 - 벡터", "참고 자료"];
    let ids: Vec<String> = names.iter().map(|n| client.upload_doc(pdf.clone(), &format!("{n}.pdf")).unwrap().id).collect();
    let course = |title: &str| client.create_course(&CreateCourseRequest { title: title.into(), group_id: None }).unwrap();
    let (os, cc, la) = (course("운영체제"), course("컴파일러"), course("선형대수"));
    let unit = |id: &str, title: &str, docs: &[String]| CourseUnit { id: id.into(), title: title.into(), doc_ids: docs.to_vec() };
    client
        .update_course(
            &os.id,
            &UpdateCourseRequest {
                doc_ids: Some(ids[..4].to_vec()),
                units: Some(vec![unit("u00000001", "중간고사 범위", &ids[1..3]), unit("u00000002", "기말고사 범위", &ids[3..4])]),
                ..Default::default()
            },
        )
        .unwrap();
    client.update_course(&cc.id, &UpdateCourseRequest { doc_ids: Some(vec![ids[4].clone()]), ..Default::default() }).unwrap();
    client.update_course(&la.id, &UpdateCourseRequest { doc_ids: Some(vec![ids[5].clone()]), ..Default::default() }).unwrap();
    let group = |title: &str, courses: Vec<String>, parent: Option<String>| {
        client
            .create_group(&CreateGroupRequest { title: title.into(), course_ids: (!courses.is_empty()).then_some(courses), parent_id: parent })
            .unwrap()
    };
    let semester = group("2026-2학기", vec![], None);
    group("전공", vec![os.id.clone(), cc.id.clone()], Some(semester.id.clone()));
    group("빈 그룹", vec![], None);
    // The semester first: a move made with the app's own layout logic, sent with the revision it was made from (the
    // server refuses it when that is not its arrangement's: the ported hash must match the server's).
    let courses = client.courses().unwrap();
    let layout = es_core::layout::normalize_layout(Some(&client.layout().unwrap()), &courses);
    let moved = es_core::layout::apply_group_move(
        &layout,
        &es_core::layout::GroupMove { group_id: semester.id.clone(), parent_id: None, before: layout.order.first().cloned() },
    );
    let mut put = es_core::layout::to_put_layout(&moved);
    put.base_revision = Some(es_core::revision::layout_revision(&layout));
    let saved = client.put_layout(&put).expect("the server took the revision");
    assert_eq!(saved.order.first(), Some(&es_core::types::LayoutItem::Group(semester.id)));
    put.base_revision = Some("r0".into());
    assert!(matches!(client.put_layout(&put), Err(es_api::ApiError::Status { status: 409, .. })), "a stale revision is refused");
    let deadline = Instant::now() + Duration::from_secs(120);
    while client.docs().unwrap().iter().any(|d| d.status == "processing") {
        assert!(Instant::now() < deadline, "the lectures were not converted in time");
        std::thread::sleep(Duration::from_millis(300));
    }
    Seeded { os: os.id, lectures: ids }
}

/// Runs the app's tasks (and the requests they wait for) until `done`, drawing the window.
fn settle(cx: &mut HeadlessAppContext, window: AnyWindowHandle, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        draw(cx, window);
        if cx.update(|cx| done(cx)) {
            cx.run_until_parked();
            draw(cx, window);
            return;
        }
        assert!(Instant::now() < deadline, "the app did not get there in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Images load on threads of their own: draw until a few frames in a row change nothing more.
fn wait_for_images(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    let mut last = None;
    let mut same = 0;
    let deadline = Instant::now() + Duration::from_secs(20);
    while same < 5 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(60));
        cx.run_until_parked();
        draw(cx, window);
        let image = cx.capture_screenshot(window).ok().map(|i| {
            use std::hash::{Hash, Hasher};
            let mut h = std::hash::DefaultHasher::new();
            i.as_raw().hash(&mut h);
            h.finish()
        });
        if image.is_some() && image == last {
            same += 1;
        } else {
            same = 0;
        }
        last = image;
    }
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
}

fn snapshot(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: Option<&PathBuf>, name: &str) {
    let Some(dir) = out else { return };
    match cx.capture_screenshot(window) {
        Ok(image) => {
            std::fs::create_dir_all(dir).unwrap();
            image.save(dir.join(format!("{name}.png"))).unwrap();
        }
        Err(e) => eprintln!("ui: no snapshot of {name}: {e}"),
    }
}
