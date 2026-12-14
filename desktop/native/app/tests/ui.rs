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
use easy_study::dnd::{Dragged, Row};
use easy_study::organize::Act;
use easy_study::picker::PickerRow;
use easy_study::versions::Phase;
use easy_study::workspace::{Screen, Shelf, Workspace};
use es_core::organizer::Op;
use es_core::types::LayoutItem;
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
    // The LLMs are the fakes of tests/fixtures (never a real model), and no 정리본 starts on its own.
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures").canonicalize().unwrap();
    // SAFETY: no other thread runs yet.
    unsafe {
        std::env::set_var("CLAUDE_BIN", fixtures.join("fake-claude.mjs"));
        std::env::set_var("CODEX_BIN", fixtures.join("fake-codex.mjs"));
        std::env::set_var("AGY_BIN", fixtures.join("fake-agy.mjs"));
        std::env::set_var("EASY_STUDY_AUTO_DIGEST", "0");
        std::env::remove_var("ANTHROPIC_API_KEY");
        std::env::remove_var("OPENAI_API_KEY");
        // Recording: a tone instead of the microphone (never the real one), the fake whisper instead of the engine.
        std::env::set_var("EASY_STUDY_FAKE_MIC", "1");
        std::env::set_var("EASY_STUDY_WHISPER", fixtures.join("fake-whisper.mjs"));
        // Uploaded files: the fake ffmpeg copies a 16 kHz WAV's samples.
        std::env::set_var("EASY_STUDY_FFMPEG", fixtures.join("fake-ffmpeg.mjs"));
        // The 녹음 tab's player plays to no device (never the speakers).
        std::env::set_var("EASY_STUDY_FAKE_AUDIO_OUT", "1");
    }
    // The models count as installed (sparse files of the catalog's sizes, server/recordings/models.ts): the fake whisper
    // needs none, and nothing is downloaded.
    std::fs::create_dir_all(home.join("models")).unwrap();
    for (file, size) in [("ggml-large-v3-turbo-q5_0.bin", 574_041_195), ("ggml-small-q5_1.bin", 190_085_487), ("ggml-silero-v6.2.0.bin", 885_098)] {
        std::fs::File::create(home.join("models").join(file)).unwrap().set_len(size).unwrap();
    }
    let (server, url) = start_server(resources, &home);
    let client = Client::new(url::Url::parse(&url).unwrap(), Auth::None, "test");
    let check = Client::new(url::Url::parse(&url).unwrap(), Auth::None, "test");
    let seeded = seed(&client);
    let health = client.health().unwrap();

    let platform = gpui_kit::platform::current_platform(true);
    let mut cx = HeadlessAppContext::with_platform(platform.text_system(), Arc::new(easy_study::assets::AppAssets), || {
        gpui_kit::platform::current_headless_renderer()
    });
    cx.allow_parking();
    let images = ServerImages::new();
    cx.update(|cx| {
        gpui_kit::init(cx);
        easy_study::palette::install(cx);
        cx.set_http_client(images.clone());
        easy_study::viewer::bind_keys(cx);
        easy_study::picker::bind_keys(cx);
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
    dark_snapshot(&mut cx, window, out.as_ref(), "library-dark");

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
    dark_snapshot(&mut cx, window, out.as_ref(), "lecture-dark");
    let viewer = match &cx.update(|cx| match &ws.read(cx).screen {
        Screen::Lecture(v) => Some(v.clone()),
        Screen::Library => None,
    }) {
        Some(v) => v.clone(),
        None => unreachable!(),
    };
    cx.update(|cx| assert_eq!(viewer.read(cx).doc.id, lecture));
    lecture_picker(&mut cx, window, &ws, &seeded, out.as_ref());
    zoom(&mut cx, window, &ws, out.as_ref());
    digest(&mut cx, window, &ws, &seeded, &home, out.as_ref());
    chat(&mut cx, window, &ws, out.as_ref());
    attachments(&mut cx, window, &ws, out.as_ref());
    annotations(&mut cx, window, &ws, &check, out.as_ref());
    settings(&mut cx, window, &ws, out.as_ref());
    recording(&mut cx, window, &ws, &check, &home, out.as_ref());

    // Back to the library: the lecture's course is chosen, and the next launch reopens it there.
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.back_to_library(window, cx))).unwrap();
    settle(&mut cx, window, |cx| matches!(ws.read(cx).screen, Screen::Library));
    cx.update(|cx| assert_eq!(ws.read(cx).shelf, Shelf::Course(seeded.os.clone())));

    organise(&mut cx, window, &ws, &check, &seeded, &home, out.as_ref());
    drag_and_drop(&mut cx, window, &ws, &check, &seeded, out.as_ref());
    new_version(&mut cx, window, &ws, &check, &home, out.as_ref());
    chooser(&mut cx, &images, &home, out.as_ref());

    drop(cx);
    let how = server.stop().expect("it was running");
    assert!(how.contains("종료 코드 0") || how.contains("exit code 0"), "{how}");
    std::fs::remove_dir_all(&home).unwrap();
    eprintln!("ui: ok");
}

/// The chooser, in a window of its own (a smoke run's app: nothing connects by itself): this computer, then another
/// computer, then dark.
fn chooser(cx: &mut HeadlessAppContext, images: &Arc<ServerImages>, home: &std::path::Path, out: Option<&PathBuf>) {
    let root = home.join("chooser");
    let dirs = es_shell::paths::Dirs { config: root.join("config"), logs: root.join("logs"), data: root.join("data") };
    let slot: Rc<RefCell<Option<Entity<easy_study::app::EasyStudy>>>> = Rc::default();
    let window = {
        let slot = slot.clone();
        let images = images.clone();
        cx.open_window(size(px(1280.), px(840.)), move |window, cx| {
            let app = cx.new(|cx| easy_study::app::EasyStudy::new(dirs, images, easy_study::smoke::Smoke::Chooser, window, cx));
            *slot.borrow_mut() = Some(app.clone());
            cx.new(|cx| gpui_kit::base::Root::new(app, window, cx))
        })
        .unwrap()
    };
    let window: AnyWindowHandle = window.into();
    let app = slot.borrow().clone().unwrap();
    settle(cx, window, |cx| app.read(cx).connection.is_none() && app.read(cx).busy.is_none());
    // 앱 설정 is folded at first (the Tauri chooser's <details>), and unfolds.
    cx.update(|cx| assert!(!app.read(cx).settings_open));
    cx.update(|cx| {
        app.update(cx, |a, cx| {
            a.settings_open = true;
            cx.notify();
        })
    });
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "chooser");
    cx.update_window(window, |_, window, cx| {
        app.update(cx, |a, cx| {
            a.mode = easy_study::app::Mode::Remote;
            a.error = Some("서버에 연결하지 못했어요.".into());
            a.set_theme(es_shell::config::Theme::Dark, window, cx);
        })
    })
    .unwrap();
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "chooser-remote-dark");
    cx.update_window(window, |_, window, cx| app.update(cx, |a, cx| a.set_theme(es_shell::config::Theme::Light, window, cx))).unwrap();

    // A newer version found: the web's banner under the top (업데이트하고 다시 시작, 변경 사항, 나중에); 나중에 hides it.
    let updates = cx.update(|cx| app.read(cx).updates.clone());
    let before = cx.update(|cx| {
        updates.update(cx, |u, cx| {
            let before = (u.phase, u.found.take(), u.install);
            u.phase = es_update::Phase::Available;
            u.install = es_update::Install::InApp;
            u.found = Some(es_update::Update {
                version: "9.9.9".into(),
                current: easy_study::VERSION.into(),
                notes: None,
                date: None,
                key: "test".into(),
                url: "http://127.0.0.1:9/none".into(),
                signature: String::new(),
            });
            cx.notify();
            before
        })
    });
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "update-banner");
    cx.update(|cx| assert!(updates.read(cx).banner().is_some_and(|(_, offers)| offers)));
    cx.update(|cx| {
        updates.update(cx, |u, cx| {
            (u.phase, u.found, u.install) = before;
            cx.notify();
        })
    });
    settle(cx, window, |_| true);
}

/// The top bar's lecture picker, by its keys: ⌘K opens it on the open lecture's course, a search narrows it, Enter
/// opens the lecture, the one left comes back under 최근, Esc closes it and the keys go back to the slides.
fn lecture_picker(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, seeded: &Seeded, out: Option<&PathBuf>) {
    let key = |cx: &mut HeadlessAppContext, k: &'static str| press(cx, window, k);
    let shortcut = if cfg!(target_os = "macos") { "cmd-k" } else { "ctrl-k" };
    let rows = |cx: &mut HeadlessAppContext| cx.update(|cx| ws.read(cx).picker_rows(cx));
    let open_doc = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| match &ws.read(cx).screen {
            Screen::Lecture(v) => Some(v.read(cx).doc.id.clone()),
            Screen::Library => None,
        })
    };
    let lecture_ids = |rows: &[PickerRow]| -> Vec<String> {
        rows.iter()
            .filter_map(|r| match r {
                PickerRow::Lecture { doc, .. } => Some(doc.id.clone()),
                PickerRow::Course { .. } => None,
            })
            .collect()
    };

    key(cx, shortcut);
    cx.update(|cx| assert!(ws.read(cx).picker.is_some(), "the shortcut opens it"));
    let (shown, recent) = rows(cx);
    assert_eq!(recent, 0, "the open lecture is not a recent one");
    match &shown[0] {
        PickerRow::Course { label, open, count, .. } => {
            assert_eq!((label.as_str(), *open, *count), ("2026-2학기 › 전공 › 운영체제", true, 4), "its course comes unfolded");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(lecture_ids(&shown[1..5]), seeded.lectures[..4]);
    wait_for_images(cx, window);
    snapshot(cx, window, out, "picker");

    // ↓↓ then ← on a lecture row moves the field's cursor, not the list; ↑ to the course row and ← folds it.
    key(cx, "down");
    key(cx, "down");
    cx.update(|cx| assert_eq!(ws.read(cx).picker.as_ref().unwrap().active, 2));
    key(cx, "up");
    key(cx, "up");
    key(cx, "left");
    assert_eq!(lecture_ids(&rows(cx).0), Vec::<String>::new(), "folded: only the courses (and 미분류)");
    key(cx, "right");

    // A search: "3" is only in 운영체제 3강; Enter opens it.
    key(cx, "3");
    let (hits, _) = rows(cx);
    assert_eq!(lecture_ids(&hits), [seeded.lectures[2].clone()]);
    match &hits[0] {
        PickerRow::Lecture { tag, ranges, .. } => {
            assert_eq!(tag.as_deref(), Some("2026-2학기 › 전공 › 운영체제"));
            assert_eq!(ranges.as_deref(), Some(&[(5, 6)][..]), "the 3 of 운영체제 3강 is marked");
        }
        other => panic!("{other:?}"),
    }
    wait_for_images(cx, window);
    snapshot(cx, window, out, "picker-search");
    key(cx, "enter");
    settle(cx, window, |cx| ws.read(cx).picker.is_none());
    assert_eq!(open_doc(cx), Some(seeded.lectures[2].clone()));

    // The lecture left before comes first, under 최근; Esc closes, and j is the slides' again.
    key(cx, shortcut);
    let (shown, recent) = rows(cx);
    assert_eq!((recent, lecture_ids(&shown[..1])), (1, vec![seeded.lectures[1].clone()]));
    key(cx, "escape");
    cx.update(|cx| assert!(ws.read(cx).picker.is_none(), "Esc closes it"));
    let focused = cx.update(|cx| match &ws.read(cx).screen {
        Screen::Lecture(v) => v.read(cx).focused,
        Screen::Library => unreachable!(),
    });
    key(cx, "j");
    cx.update(|cx| match &ws.read(cx).screen {
        Screen::Lecture(v) => assert_eq!(v.read(cx).focused, focused + 1, "the slides have the keys again"),
        Screen::Library => unreachable!(),
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "lecture-bar");
}

/// Ctrl+wheel and a trackpad pinch zoom around the pointer: the point of the slide under it stays there; the zoom is
/// kept once the wheel stops, and 맞춤 forgets it.
fn zoom(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, out: Option<&PathBuf>) {
    let viewer = cx.update(|cx| match &ws.read(cx).screen {
        Screen::Lecture(v) => v.clone(),
        Screen::Library => unreachable!(),
    });
    // Scrolled into the deck a little first, so the anchor is not at the top.
    for _ in 0..3 {
        press(cx, window, "j");
    }
    settle(cx, window, |_| true);
    let at = point(px(560.), px(430.));
    let near = |a: f32, b: f32, what: &str| assert!((a - b).abs() < 0.01, "{what}: {a} ≠ {b}");
    let before = cx.update(|cx| viewer.read(cx).point_at(at)).unwrap();
    let wheel = |cx: &mut HeadlessAppContext, dy: f32| {
        let modifiers = Modifiers { control: true, ..Default::default() };
        let event = ScrollEvent { position: at, delta: ScrollDelta::Pixels(point(px(0.), px(dy))), modifiers, ..Default::default() };
        pointer(cx, window, PlatformInput::Scroll(event));
    };
    for _ in 0..6 {
        wheel(cx, 12.);
    }
    settle(cx, window, |_| true);
    draw(cx, window);
    let (z, after) = cx.update(|cx| (viewer.read(cx).zoom(), viewer.read(cx).point_at(at).unwrap()));
    near(z, (6. * 0.12f32).exp(), "six wheel steps of 12 px in");
    let (anchor, (pitch, model), [(max_x, model_x), (max_y, model_y)]) = after;
    near(pitch, model, "the list lays a slide out where the model has it");
    near(max_x, model_x, "and scrolls as far across");
    near(max_y, model_y, "and as far down");
    assert_eq!(anchor.index, before.0.index, "the same slide under the pointer");
    near(anchor.x, before.0.x, "the same point across");
    near(anchor.y, before.0.y, "the same point down");
    wait_for_images(cx, window);
    snapshot(cx, window, out, "zoomed");
    cx.update(|cx| assert_eq!(ws.read(cx).ui.get().zoom, Some(z), "kept once the wheel stopped"));

    // A pinch out, around the same point (where the pointer is: a pinch goes to what is under it).
    pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: at, pressed_button: None, modifiers: Modifiers::default() }));
    let pinch = PinchEvent { position: at, delta: -0.2, phase: TouchPhase::Ended, ..Default::default() };
    pointer(cx, window, PlatformInput::Pinch(pinch));
    settle(cx, window, |_| true);
    draw(cx, window);
    let (pinched, again) = cx.update(|cx| (viewer.read(cx).zoom(), viewer.read(cx).point_at(at).unwrap()));
    assert!(pinched < z, "{pinched}");
    assert_eq!(again.0.index, before.0.index);
    near(again.0.y, before.0.y, "the pinch keeps it too");
    cx.update(|cx| assert_eq!(ws.read(cx).ui.get().zoom, Some(pinched)));

    press(cx, window, if cfg!(target_os = "macos") { "cmd-0" } else { "ctrl-0" });
    settle(cx, window, |cx| viewer.read(cx).zoom() == 1.);
    cx.update(|cx| assert_eq!(ws.read(cx).ui.get().zoom, None, "맞춤 is not kept"));

    // The page box: a number typed in and Enter go there (past the last: the last), and the keys go back to the slides.
    let input = cx.update(|cx| viewer.read(cx).page_input().clone());
    let jump = |cx: &mut HeadlessAppContext, typed: &'static str| {
        cx.update_window(window, |_, window, cx| {
            window.focus(&input.focus_handle(cx), cx);
            input.update(cx, |s, cx| s.set_value(typed, window, cx));
        })
        .unwrap();
        press(cx, window, "enter");
        settle(cx, window, |_| true);
    };
    jump(cx, "2");
    cx.update(|cx| assert_eq!(viewer.read(cx).focused, 2));
    jump(cx, "99");
    let last = cx.update(|cx| viewer.read(cx).doc.page_count);
    cx.update(|cx| assert_eq!(viewer.read(cx).focused, last));
    cx.update(|cx| assert_eq!(input.read(cx).value().as_ref(), last.to_string(), "the box shows where it went"));
    press(cx, window, "k");
    cx.update(|cx| assert_eq!(viewer.read(cx).focused, last - 1, "the keys are the slides' again"));

    // Home and End: the first and the last slide.
    press(cx, window, "end");
    cx.update(|cx| assert_eq!(viewer.read(cx).focused, last));
    press(cx, window, "home");
    cx.update(|cx| assert_eq!(viewer.read(cx).focused, 1));

    // "/" on the slides: the 채팅 tab's input takes the keys.
    press(cx, window, "/");
    let panel = cx.update(|cx| ws.read(cx).chat.clone().expect("a lecture is open"));
    let typing = cx.update_window(window, |_, window, cx| panel.read(cx).input.read(cx).focus_handle(cx).is_focused(window)).unwrap();
    assert!(typing, "\"/\" gives the keys to the chat's input");
    cx.update(|cx| assert_eq!(ws.read(cx).ui.layout().side_tab, easy_study::state::SideTab::Chat));
    jump(cx, "1");
}

/// The 정리본 panel beside the slides. No LLM is ever asked (the test never starts a digest): first the intro of a
/// lecture without one, then a digest written where the server keeps it — slides with math, a table, code and a remote
/// image, one slide failed, one missing, the summary — in 현재 슬라이드 and 전체, following the viewer and moving it,
/// and the panel folded away and back.
fn digest(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, seeded: &Seeded, home: &std::path::Path, out: Option<&PathBuf>) {
    use easy_study::digest::DigestEvent;
    let lecture = seeded.lectures[0].clone();
    // 빠진 슬라이드 of the lecture (for the 메모 tab): a slide 3 of rev 0 that a new version dropped, with a memo, a
    // rectangle and two 펜 strokes.
    let removed = home.join("library").join(&lecture).join("annotations").join("removed").join("r0");
    std::fs::create_dir_all(&removed).unwrap();
    let at = "2026-09-30T09:00:00.000Z";
    let item = |id: &str, color: &str, rest: serde_json::Value| {
        let mut v = serde_json::json!({ "id": id, "color": color, "createdAt": at, "updatedAt": at });
        v.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        v
    };
    let rect = serde_json::json!({ "x": 0.6, "y": 0.62, "w": 0.12, "h": 0.05 });
    let archived = serde_json::json!({
        "version": 1, "slide": 3, "rev": 4, "updatedAt": at, "removedAt": at, "hiddenMarkers": [],
        "items": [
            item("an-00000000d001", "pink", serde_json::json!({ "type": "memo", "at": { "x": 0.1, "y": 0.1 }, "text": "지워진 장의 메모", "tags": [], "collapsed": false, "tutor": true, "links": [] })),
            item("an-00000000d002", "blue", serde_json::json!({ "type": "rect", "rect": rect })),
            item("an-00000000d003", "red", serde_json::json!({ "type": "ink", "rect": rect, "width": 0.0032, "pts": "BVZmgaq5ms-qQAW" })),
            item("an-00000000d004", "red", serde_json::json!({ "type": "ink", "rect": rect, "width": 0.0032, "pts": "BVZmgaq5ms-qQAW" })),
        ],
    });
    std::fs::write(removed.join("3.json"), serde_json::to_vec(&archived).unwrap()).unwrap();
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            assert_eq!(w.ui.layout().side_tab, easy_study::state::SideTab::Chat, "채팅 first");
            w.ui.layout_mut().side_tab = easy_study::state::SideTab::Digest;
            cx.notify();
        })
    });
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.open_lecture(&lecture, window, cx))).unwrap();
    let panel = |cx: &mut HeadlessAppContext| cx.update(|cx| ws.read(cx).digest.clone().unwrap());
    settle(cx, window, |cx| ws.read(cx).digest.as_ref().is_some_and(|d| d.read(cx).info.is_some()));
    let digest = panel(cx);
    let pages = cx.update(|cx| {
        let d = digest.read(cx);
        assert_eq!(d.info.as_ref().unwrap().status, "none");
        assert!(!d.all, "현재 슬라이드 first");
        d.doc.page_count
    });
    assert!(pages >= 3, "{pages}");
    wait_for_images(cx, window);
    snapshot(cx, window, out, "digest-intro");

    // A digest, as the server writes it: every slide but the last, the second one failed.
    let entry = |slide: u32| {
        let (title, markdown) = match slide {
            1 => (
                "프로세스와 주소 공간",
                concat!(
                    "프로세스는 실행 중인 프로그램이고, 주소 공간의 크기는 \\(2^{32}\\) 바이트예요.\n\n",
                    "$$\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}$$\n\n",
                    "| 영역 | 내용 |\n|---|---|\n| text | 코드 |\n| heap | 동적 할당 ($O(1)$) |\n\n",
                    "```c\nint main(void) { return fork(); }\n```\n\n",
                    "![다이어그램](https://example.com/diagram.png)\n\n",
                    "**핵심:** 프로세스마다 주소 공간이 따로 있어요."
                ),
            ),
            2 => ("", "(이 슬라이드는 정리하지 못했습니다)"),
            _ => ("문맥 교환", "레지스터를 저장하고 복원해요: $t = t_{save} + t_{load}$."),
        };
        serde_json::json!({ "slide": slide, "title": title, "markdown": markdown, "failed": slide == 2 })
    };
    let record = serde_json::json!({
        "version": 1,
        "status": "ready",
        "provider": "claude-code",
        "model": "sonnet",
        "startedAt": "2026-09-21T03:00:00.000Z",
        "updatedAt": "2026-09-21T03:04:00.000Z",
        "error": "슬라이드 2의 정리본을 만들지 못했습니다 (이어서 만들기로 다시 시도할 수 있습니다)",
        "slides": (1..pages).map(entry).collect::<Vec<_>>(),
        "summary": "운영체제의 **프로세스** 개념: 주소 공간 $2^{32}$, 문맥 교환 비용.",
        "usage": { "input": 47213, "output": 1830 },
        "lang": "ko"
    });
    let dir = home.join("library").join(&lecture).join("digest");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("digest.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    cx.update_window(window, |_, window, cx| digest.update(cx, |d, cx| d.refresh(window, cx))).unwrap();
    settle(cx, window, |cx| digest.read(cx).info.as_ref().is_some_and(|i| !i.slides.is_empty()));
    let view = cx.update(|cx| digest.read(cx).view().unwrap());
    assert_eq!((view.total, view.done, view.failed, view.complete, view.has_any), (pages, pages - 1, 1, false, true));
    settle(cx, window, |cx| {
        easy_study::markdown::math_idle(cx) && easy_study::markdown::math_rendered("2^{32}", false, cx).is_some()
    });
    cx.update(|cx| {
        use easy_study::markdown::math_rendered;
        assert_eq!(math_rendered("2^{32}", false, cx), Some(true), "\\( \\) made inline math");
        assert_eq!(math_rendered("\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}", true, cx), Some(true), "display math");
        assert_eq!(math_rendered("O(1)", false, cx), Some(true), "math in a table cell");
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "digest-current");

    // 전체: kept for the next lectures; the viewer's slide is followed, a chip moves the viewer.
    cx.update(|cx| digest.update(cx, |d, cx| d.set_all(true, cx)));
    settle(cx, window, |_| true);
    cx.update(|cx| assert!(ws.read(cx).ui.layout().digest_all));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "digest-all");
    press(cx, window, "j");
    settle(cx, window, |cx| digest.read(cx).focused == 2);
    cx.update(|cx| digest.update(cx, |_, cx| cx.emit(DigestEvent::GoTo(3))));
    settle(cx, window, |cx| viewer_of_app(ws, cx).is_some_and(|v| v.read(cx).focused == 3) && digest.read(cx).focused == 3);

    // Folded away (kept) by the button the divider shows under the mouse, and back by the one on the strip left at
    // the edge (the web's .split-toggle).
    let width = cx.update(|cx| ws.read(cx).ui.layout().side_width).unwrap_or((1280. * 0.42f32).round().clamp(320., 900.));
    let middle = (46. + 840.) / 2.;
    let on_divider = point(px(1280. - width), px(middle));
    pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: on_divider, pressed_button: None, modifiers: Modifiers::default() }));
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "divider-hover");
    left_click(cx, window, on_divider);
    settle(cx, window, |_| true);
    cx.update(|cx| assert!(ws.read(cx).ui.layout().side_hidden));
    snapshot(cx, window, out, "digest-hidden");
    left_click(cx, window, point(px(1280. - 12.), px(middle)));
    settle(cx, window, |cx| !ws.read(cx).ui.layout().side_hidden);
    cx.update(|cx| digest.update(cx, |d, cx| d.set_all(false, cx)));
    settle(cx, window, |cx| !ws.read(cx).ui.layout().side_hidden && !ws.read(cx).ui.layout().digest_all);
}

/// The library's own changes, as its menus make them: a new course (its name field), a lecture moved into it, a PDF
/// uploaded into it, a section, a lecture renamed, the question before a deletion, a refused change.
fn organise(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    ws: &Entity<Workspace>,
    check: &Client,
    seeded: &Seeded,
    home: &std::path::Path,
    out: Option<&PathBuf>,
) {
    let act = |cx: &mut HeadlessAppContext, act: Act| {
        cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.act(act, window, cx))).unwrap();
    };
    let name = |cx: &mut HeadlessAppContext, text: &str| {
        cx.update_window(window, |_, window, cx| {
            let input = ws.read(cx).naming.as_ref().expect("a name field is open").input.clone();
            input.update(cx, |state, cx| state.set_value(text.to_string(), window, cx));
        })
        .unwrap();
    };
    let commit = |cx: &mut HeadlessAppContext| {
        cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.commit_naming(window, cx))).unwrap();
    };
    let idle = |cx: &App| {
        let w = ws.read(cx);
        w.organizer.is_idle() && w.uploading.is_empty()
    };
    let course_named = |cx: &App, title: &str| ws.read(cx).courses().iter().find(|c| c.title == title).cloned();

    // A new course: its name field at the end of the tree; once made it is the course on the shelf.
    act(cx, Act::NewCourse(None));
    name(cx, "자료구조");
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "new-course");
    commit(cx);
    settle(cx, window, |cx| idle(cx) && course_named(cx, "자료구조").is_some());
    let made = cx.update(|cx| course_named(cx, "자료구조").unwrap());
    cx.update(|cx| assert_eq!(ws.read(cx).shelf, Shelf::Course(made.id.clone())));

    // 참고 자료 (미분류) into it, then a PDF uploaded into it.
    let reference = seeded.lectures[6].clone();
    act(cx, Act::MoveLecture { doc_id: reference.clone(), course_id: Some(made.id.clone()), unit: es_core::layout::UnitTarget::Auto });
    settle(cx, window, |cx| idle(cx));
    assert_eq!(check.courses().unwrap().iter().find(|c| c.id == made.id).unwrap().doc_ids, std::slice::from_ref(&reference));
    let pdf = home.join("자료구조 1강 - 배열.pdf");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../samples/sample-lecture.pdf"), &pdf).unwrap();
    let shown = notifications(cx);
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.upload_files(vec![pdf, home.join("notes.txt")], Some(made.id.clone()), window, cx)))
        .unwrap();
    // Counted now: a message hides itself after a few seconds, and the conversion below can take longer (Windows CI).
    assert_eq!(notifications(cx), shown + 1, "not a PDF");
    settle(cx, window, |cx| idle(cx) && ws.read(cx).docs().iter().any(|d| d.title.starts_with("자료구조 1강") && d.status == "ready"));
    let uploaded = cx.update(|cx| ws.read(cx).docs().iter().find(|d| d.title.starts_with("자료구조 1강")).unwrap().id.clone());
    // The server files it by title; the app shows that once it loads the lists again (when the conversion ends).
    assert_eq!(check.courses().unwrap().iter().find(|c| c.id == made.id).unwrap().doc_ids, [uploaded.clone(), reference.clone()]);
    settle(cx, window, |cx| course_named(cx, "자료구조").is_some_and(|c| c.doc_ids == [uploaded.clone(), reference.clone()]));

    // A section (the first takes the course's lectures), a lecture renamed.
    act(cx, Act::NewUnit(made.id.clone()));
    name(cx, "1주차");
    commit(cx);
    settle(cx, window, |cx| idle(cx));
    let units = check.courses().unwrap().into_iter().find(|c| c.id == made.id).unwrap().units;
    assert_eq!(units.iter().map(|u| (u.title.as_str(), u.doc_ids.len())).collect::<Vec<_>>(), [("1주차", 2)]);
    act(cx, Act::RenameLecture(uploaded.clone()));
    name(cx, "자료구조 1강 - 배열과 리스트");
    commit(cx);
    settle(cx, window, |cx| ws.read(cx).doc(&uploaded).is_some_and(|d| d.title == "자료구조 1강 - 배열과 리스트"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while check.doc(&uploaded).unwrap().title != "자료구조 1강 - 배열과 리스트" {
        assert!(Instant::now() < deadline, "the server did not get the new name");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(30));
    }
    wait_for_images(cx, window);
    snapshot(cx, window, out, "organised");

    // The pointer on the first lecture shows its ⋯; a right click opens its menu (to look at: where the rows are
    // depends on the layout).
    let on_row = point(px(1000.), px(252.));
    pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: on_row, pressed_button: None, modifiers: Modifiers::default() }));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "hover");
    for down in [true, false] {
        let event = if down {
            PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Right, position: on_row, modifiers: Modifiers::default(), click_count: 1, first_mouse: false })
        } else {
            PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position: on_row, modifiers: Modifiers::default(), click_count: 1 })
        };
        pointer(cx, window, event);
    }
    wait_for_images(cx, window);
    snapshot(cx, window, out, "lecture-menu");
    cx.update_window(window, |_, window, cx| window.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx)).unwrap();

    // The question before a course is deleted (its lectures go to 미분류).
    act(cx, Act::DeleteCourse(made.id.clone()));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "confirm-delete");
    cx.update_window(window, |_, window, cx| {
        use gpui_kit::component::WindowExt;
        assert!(window.has_active_dialog(cx));
        window.close_all_dialogs(cx);
        ws.update(cx, |w, cx| w.organize(Op::DeleteCourse { course_id: made.id.clone() }, window, cx));
    })
    .unwrap();
    settle(cx, window, |cx| idle(cx) && course_named(cx, "자료구조").is_none());
    assert!(check.courses().unwrap().iter().all(|c| c.id != made.id));

    // A change the server refuses (the group was deleted elsewhere): undone, with a message.
    let empty = check.layout().unwrap().groups.into_iter().find(|g| g.title == "빈 그룹").unwrap();
    check.delete_group(&empty.id).unwrap();
    cx.update_window(window, |_, window, cx| {
        ws.update(cx, |w, cx| w.organize(Op::RenameGroup { group_id: empty.id.clone(), title: "새 이름".into() }, window, cx))
    })
    .unwrap();
    settle(cx, window, |cx| idle(cx));
    cx.update(|cx| assert!(es_core::layout::find_group(&ws.read(cx).lib.layout, &empty.id).is_none(), "loaded again: the group is gone"));
    assert!(notifications(cx) >= 1, "the refused rename");
    wait_for_images(cx, window);
    snapshot(cx, window, out, "refused");
}

/// Drags: one with the mouse (a lecture onto a course of the tree), then the drop rules — before a lecture in another
/// section, a section before another, a course into a group, a group out of its parent, never a group into itself.
fn drag_and_drop(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, check: &Client, seeded: &Seeded, out: Option<&PathBuf>) {
    let idle = |cx: &App| ws.read(cx).organizer.is_idle();
    let course = |title: &str| check.courses().unwrap().into_iter().find(|c| c.title == title).unwrap();
    cx.update(|cx| assert_eq!(ws.read(cx).shelf, Shelf::Course(seeded.os.clone())));
    wait_for_images(cx, window);

    // The mouse: 운영체제 1강 (the shelf's first row) onto 컴파일러 (the tree's fourth row, under PDF 올리기 and 과목).
    let (from, to) = (point(px(538.), px(206.)), point(px(86.), px(255.)));
    let none = Modifiers::default();
    pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: from, modifiers: none, click_count: 1, first_mouse: false }));
    for step in [point(px(545.), px(210.)), point(px(300.), px(195.)), to] {
        pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: step, pressed_button: Some(MouseButton::Left), modifiers: none }));
    }
    wait_for_images(cx, window);
    snapshot(cx, window, out, "dragging");
    cx.update(|cx| {
        let spot = ws.read(cx).drop_spot.clone();
        assert_eq!(spot.map(|s| s.row), Some(Row::TreeCourse(course("컴파일러").id)), "the drop would land on 컴파일러");
    });
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: to, modifiers: none, click_count: 1 }));
    settle(cx, window, |cx| idle(cx));
    assert!(course("컴파일러").doc_ids.contains(&seeded.lectures[0]), "moved by the drag");
    cx.update(|cx| assert_eq!(ws.read(cx).shelf, Shelf::Course(course("컴파일러").id), "the course it was dropped on is shown"));

    let drop = |cx: &mut HeadlessAppContext, dragged: Dragged, row: Row, rel: f32| -> bool {
        let done = cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.drop_at(&dragged, &row, rel, window, cx))).unwrap();
        settle(cx, window, |cx| idle(cx));
        done
    };
    let lecture = |i: usize| Dragged::Lecture { doc_id: seeded.lectures[i].clone(), title: String::new() };

    // 4강 (기말고사) before 2강 (중간고사): it joins 중간고사.
    assert!(drop(cx, lecture(3), Row::Lecture(seeded.lectures[1].clone()), 0.2));
    let os = course("운영체제");
    assert_eq!(os.units[0].doc_ids, [seeded.lectures[3].clone(), seeded.lectures[1].clone(), seeded.lectures[2].clone()]);
    assert!(os.units[1].doc_ids.is_empty());
    // After 3강 (the lower half): the end of 중간고사.
    assert!(drop(cx, lecture(3), Row::Lecture(seeded.lectures[2].clone()), 0.8));
    assert_eq!(course("운영체제").units[0].doc_ids.last(), Some(&seeded.lectures[3]));
    // 기말고사 before 중간고사.
    let (mid, end) = (os.units[0].id.clone(), os.units[1].id.clone());
    assert!(drop(cx, Dragged::Unit { course_id: os.id.clone(), unit_id: end.clone(), title: String::new() }, Row::Unit(os.id.clone(), mid.clone()), 0.1));
    assert_eq!(course("운영체제").units.iter().map(|u| u.id.clone()).collect::<Vec<_>>(), [end, mid]);
    // A lecture onto 미분류.
    assert!(drop(cx, lecture(4), Row::Uncategorized, 0.5));
    assert!(check.courses().unwrap().iter().all(|c| !c.doc_ids.contains(&seeded.lectures[4])));

    // 선형대수 into 전공 (the middle of its row); 전공 out, before 2026-2학기; 2026-2학기 never into 전공 once it is
    // inside it again.
    let layout = check.layout().unwrap();
    let group = |title: &str| layout.groups.iter().find(|g| g.title == title).unwrap().id.clone();
    let (semester, major) = (group("2026-2학기"), group("전공"));
    let la = course("선형대수").id;
    assert!(drop(cx, Dragged::Course { course_id: la.clone(), title: String::new() }, Row::TreeGroup(major.clone()), 0.5));
    let items = |id: &str| check.layout().unwrap().groups.into_iter().find(|g| g.id == id).unwrap().items;
    assert_eq!(items(&major).last(), Some(&LayoutItem::Course(la)));
    assert!(drop(cx, Dragged::Group { group_id: major.clone(), title: String::new() }, Row::TreeGroup(semester.clone()), 0.1));
    assert_eq!(check.layout().unwrap().order.first(), Some(&LayoutItem::Group(major.clone())));
    assert!(drop(cx, Dragged::Group { group_id: major.clone(), title: String::new() }, Row::TreeGroup(semester.clone()), 0.5));
    assert!(items(&semester).contains(&LayoutItem::Group(major.clone())));
    assert!(!drop(cx, Dragged::Group { group_id: semester.clone(), title: String::new() }, Row::TreeGroup(major), 0.5), "not into itself");
    wait_for_images(cx, window);
    snapshot(cx, window, out, "after-drags");
}

/// 새 버전 올리기: a lecture of six slides, opened on its fourth; a new version with the third dropped, one inserted
/// after the old fourth and the fifth edited (tests/versions.test.ts). The dialog shows the plan; 적용 swaps the deck,
/// the viewer comes back on the same slide in the new numbering with the banner; 되돌리기 (after its question) brings
/// the old deck back; × dismisses the banner for good. Esc drops an upload, and a file that is no PDF fails in the dialog.
fn new_version(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, check: &Client, home: &std::path::Path, out: Option<&PathBuf>) {
    use gpui_kit::component::WindowExt;
    let (old, new) = (home.join("Compilers L2.pdf"), home.join("Compilers L2 (v2).pdf"));
    std::fs::write(&old, lecture_pdf(&["A", "B", "C", "D", "E", "F"])).unwrap();
    std::fs::write(&new, lecture_pdf(&["A", "B", "D", "X", "E2", "F"])).unwrap();
    let id = check.upload_doc(std::fs::read(&old).unwrap(), "Compilers L2.pdf", None).unwrap().id;
    let deadline = Instant::now() + Duration::from_secs(60);
    while check.doc(&id).unwrap().status != "ready" {
        assert!(Instant::now() < deadline, "the lecture was not converted in time");
        std::thread::sleep(Duration::from_millis(200));
    }
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.reload(false, window, cx))).unwrap();
    settle(cx, window, |cx| ws.read(cx).doc(&id).is_some_and(|d| d.status == "ready"));
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.open_lecture(&id, window, cx))).unwrap();
    let viewer_of = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| match &ws.read(cx).screen {
            Screen::Lecture(v) => Some(v.clone()),
            Screen::Library => None,
        })
    };
    settle(cx, window, |cx| matches!(&ws.read(cx).screen, Screen::Lecture(v) if v.read(cx).doc.id == id));
    for _ in 0..3 {
        press(cx, window, "j");
    }
    settle(cx, window, |cx| ws.read(cx).ui.get().slide(&id, 0) == Some(4));
    let menu_has_it = cx.update(|cx| format!("{:?}", ws.read(cx).menu_acts(&easy_study::organize::MenuOf::Lecture(id.clone()))));
    assert!(menu_has_it.contains(&format!("NewVersion({id:?})")), "{menu_has_it}");

    // The dialog: uploading, converting, then the plan.
    let dialog = cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.new_version_from(&id, new.clone(), window, cx))).unwrap().unwrap();
    settle(cx, window, |cx| matches!(dialog.read(cx).phase, Phase::Ready { .. }));
    cx.update(|cx| {
        let Phase::Ready { view, .. } = &dialog.read(cx).phase else { unreachable!() };
        assert_eq!((view.counts.same, view.counts.changed, view.counts.added, view.counts.removed), (4, 1, 1, 1));
        assert_eq!((view.changed[0].from, view.changed[0].slide, view.added.clone(), view.removed.clone()), (5, 5, vec![4], vec![3]));
        assert!(!view.unrelated && !view.unchanged);
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "new-version");

    // 적용: the deck is swapped, the viewer is back on old slide 4 (D), now 3, with the banner and the badges.
    cx.update_window(window, |_, window, cx| dialog.update(cx, |d, cx| d.apply(window, cx))).unwrap();
    settle(cx, window, |cx| ws.read(cx).doc(&id).is_some_and(|d| d.deck_rev == Some(1)));
    settle(cx, window, |cx| viewer_of_app(ws, cx).is_some_and(|v| v.read(cx).doc.deck_rev == Some(1)));
    let viewer = viewer_of(cx).unwrap();
    let has_dialog = cx.update_window(window, |_, window, cx| window.has_active_dialog(cx)).unwrap();
    assert!(!has_dialog, "the dialog closed");
    cx.update(|cx| {
        let v = viewer.read(cx);
        assert_eq!(v.focused, 3, "old 4 is new 3");
        assert_eq!(ws.read(cx).ui.get().slide(&id, 1), Some(3));
        let banner = v.banner.clone().expect("the banner");
        assert_eq!((banner.kind.as_str(), banner.changed.clone(), banner.added.clone(), banner.removed.clone(), banner.undoable), ("apply", vec![5], vec![4], vec![3], true));
    });
    assert!(matches!(check.next_version(&id), Err(es_api::ApiError::Status { status: 404, .. })), "nothing pending once applied");
    wait_for_images(cx, window);
    snapshot(cx, window, out, "deck-banner");
    // ‹ › through the changed and new slides: 4, 5, then around to 4.
    for want in [4, 5, 4] {
        cx.update(|cx| viewer.update(cx, |v, cx| v.step_change(1, cx)));
        settle(cx, window, |_| true);
        cx.update(|cx| assert_eq!(viewer.read(cx).focused, want));
    }

    // 되돌리기: the question, then the old deck (rev 2), its banner "이전 버전으로 되돌렸어요" without 되돌리기.
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.undo_version(id.clone(), 1, window, cx))).unwrap();
    settle(cx, window, |_| true);
    let asked = cx.update_window(window, |_, window, cx| window.has_active_dialog(cx)).unwrap();
    assert!(asked, "the question");
    wait_for_images(cx, window);
    snapshot(cx, window, out, "undo-question");
    press(cx, window, "enter");
    settle(cx, window, |cx| viewer_of_app(ws, cx).is_some_and(|v| v.read(cx).doc.deck_rev == Some(2)));
    let viewer = viewer_of(cx).unwrap();
    cx.update(|cx| {
        let banner = viewer.read(cx).banner.clone().expect("the banner of the undo");
        assert_eq!((banner.kind.as_str(), banner.undoable), ("undo", false));
    });
    assert_eq!(check.doc(&id).unwrap().page_count, 6);
    // ×: dismissed for this swap, also when the lecture is opened again.
    cx.update(|cx| viewer.update(cx, |v, cx| v.dismiss_banner(cx)));
    settle(cx, window, |cx| ws.read(cx).ui.get().deck_seen.get(&id) == Some(&2));
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.open_lecture(&id, window, cx))).unwrap();
    settle(cx, window, |_| true);
    cx.update(|cx| assert!(viewer_of_app(ws, cx).unwrap().read(cx).banner.is_none()));

    // Esc while it converts or once it is ready: the upload is dropped.
    let dialog = cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.new_version_from(&id, new.clone(), window, cx))).unwrap().unwrap();
    settle(cx, window, |cx| !matches!(dialog.read(cx).phase, Phase::Uploading));
    press(cx, window, "escape");
    settle(cx, window, |cx| dialog.read(cx).done);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !matches!(check.next_version(&id), Err(es_api::ApiError::Status { status: 404, .. })) {
        assert!(Instant::now() < deadline, "the upload was not dropped");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
    }
    // Not a PDF: the dialog says why, and closes.
    let fake = home.join("fake.pdf");
    std::fs::write(&fake, b"not a pdf").unwrap();
    let dialog = cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.new_version_from(&id, fake, window, cx))).unwrap().unwrap();
    settle(cx, window, |cx| matches!(dialog.read(cx).phase, Phase::Failed(_)));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "new-version-failed");
    press(cx, window, "escape");
    settle(cx, window, |_| true);
    let open = cx.update_window(window, |_, window, cx| window.has_active_dialog(cx)).unwrap();
    assert!(!open);
}

/// 필기 (DESIGN §25, §29) on the open lecture's first slide, with the mouse: a rectangle, a 펜 stroke, a 형광펜 band, a
/// text box typed in; ⌘Z twice and ⇧⌘Z twice; the rectangle selected by its edge and deleted; what the server holds
/// after each; another device's memo coming in on the stream; the pen's ink kept per device.
fn annotations(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, check: &Client, out: Option<&PathBuf>) {
    use easy_study::viewer::Viewer;
    use es_api::{AnnotationColor, AnnotationOp, ItemKind, PatchSlideAnnotationsRequest};
    use es_core::annotations::Tool;

    let viewer = cx.update(|cx| viewer_of_app(ws, cx)).expect("a lecture is open");
    let id = cx.update(|cx| viewer.read(cx).doc.id.clone());
    let deck_rev = cx.update(|cx| viewer.read(cx).doc.deck_rev.unwrap_or(0));
    cx.update(|cx| viewer.update(cx, |v, cx| v.go_to(1, cx)));
    settle(cx, window, |cx| {
        let v = viewer.read(cx);
        v.bounds.borrow().contains_key(&1) && v.annotations.read(cx).slide(1).is_some()
    });
    let bounds = cx.update(|cx| viewer.read(cx).bounds.borrow()[&1]);
    let at = |x: f32, y: f32| point(bounds.origin.x + bounds.size.width * x, bounds.origin.y + bounds.size.height * y);
    let none = Modifiers::default();
    let drag = |cx: &mut HeadlessAppContext, path: &[(f32, f32)]| {
        let from = at(path[0].0, path[0].1);
        pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: from, modifiers: none, click_count: 1, first_mouse: false }));
        for &(x, y) in &path[1..] {
            pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: at(x, y), pressed_button: Some(MouseButton::Left), modifiers: none }));
        }
        let (x, y) = path[path.len() - 1];
        pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at(x, y), modifiers: none, click_count: 1 }));
        draw(cx, window);
    };
    let tool = |cx: &mut HeadlessAppContext, tool: Tool| {
        cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.set_tool(tool, window, cx))).unwrap();
    };
    let kinds = |items: &[es_api::AnnotationItem]| -> Vec<&'static str> { items.iter().map(|it| it.kind.name()).collect() };
    let shown = |cx: &mut HeadlessAppContext| cx.update(|cx| viewer.read(cx).annotations.read(cx).slide(1).map(|d| d.items.clone()).unwrap_or_default());
    // Written: nothing in flight or waiting, and the server holds the same items.
    let saved = |cx: &mut HeadlessAppContext| {
        settle(cx, window, |cx| !viewer.read(cx).annotations.read(cx).core.saving());
        let held = shown(cx);
        let server = check.slide_annotations(&id, 1).unwrap();
        assert_eq!(kinds(&server.items), kinds(&held), "the server holds what the slide shows");
        held
    };

    // A rectangle dragged out, a 펜 stroke, a 형광펜 band across the first line of text.
    tool(cx, Tool::Rect);
    drag(cx, &[(0.08, 0.1), (0.2, 0.18), (0.3, 0.26)]);
    tool(cx, Tool::Pen);
    drag(cx, &[(0.4, 0.5), (0.45, 0.56), (0.5, 0.52), (0.55, 0.6), (0.6, 0.55)]);
    tool(cx, Tool::Highlight);
    drag(cx, &[(0.06, 0.65), (0.3, 0.65), (0.5, 0.65)]);
    assert_eq!(kinds(&saved(cx)), ["rect", "ink", "highlight"]);

    // 텍스트 with a click: a box as wide as its text, typed in at once.
    tool(cx, Tool::Text);
    drag(cx, &[(0.62, 0.8)]);
    settle(cx, window, |cx| viewer.read(cx).editing.is_some());
    for key in ["h", "i"] {
        press(cx, window, key);
    }
    let typed = |items: &[es_api::AnnotationItem]| {
        items.iter().find_map(|it| match &it.kind {
            ItemKind::Text { text, auto_width, .. } => Some((text.clone(), *auto_width)),
            _ => None,
        })
    };
    assert_eq!(typed(&shown(cx)), Some(("hi".to_string(), Some(true))));
    cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.deselect(window, cx))).unwrap();
    assert_eq!(typed(&saved(cx)), Some(("hi".to_string(), Some(true))));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "annotations");

    // ⌘Z: the typing, then the box; ⇧⌘Z brings both back.
    let (undo, redo) = if cfg!(target_os = "macos") { ("cmd-z", "cmd-shift-z") } else { ("ctrl-z", "ctrl-shift-z") };
    press(cx, window, undo);
    assert_eq!(typed(&shown(cx)), Some((String::new(), Some(true))));
    press(cx, window, undo);
    assert_eq!(kinds(&saved(cx)), ["rect", "ink", "highlight"]);
    press(cx, window, redo);
    press(cx, window, redo);
    assert_eq!(typed(&saved(cx)), Some(("hi".to_string(), Some(true))));

    // 선택: a press inside the rectangle goes through it (only its edge holds it); on its edge it is selected, and
    // Delete removes it.
    tool(cx, Tool::Select);
    drag(cx, &[(0.19, 0.18)]);
    cx.update(|cx| assert!(viewer.read(cx).selection.is_none(), "the inside of an outline is empty slide"));
    drag(cx, &[(0.08, 0.18)]);
    cx.update(|cx| assert_eq!(viewer.read(cx).selection.as_ref().map(|s| s.ids.len()), Some(1)));
    snapshot(cx, window, out, "annotation-selected");
    press(cx, window, "backspace");
    assert_eq!(kinds(&saved(cx)), ["ink", "highlight", "text"]);

    // Another device adds a memo: it comes in on the stream.
    let rev = check.slide_annotations(&id, 1).unwrap().rev;
    let seed = es_core::annotations::ItemSeed {
        id: es_core::annotations::new_annotation_id([1, 2, 3, 4, 5, 6]),
        color: AnnotationColor::Pink,
        created_at: "2026-12-10T00:00:00.000Z".into(),
        recorded_at: None,
    };
    let memo_id = seed.id.clone();
    let mut memo = es_core::annotations::new_memo(seed, es_api::ImagePoint { x: 0.7, y: 0.08 });
    if let ItemKind::Memo { text, tags, .. } = &mut memo.kind {
        *text = "다시 보기\n스케줄러 부분".into();
        *tags = vec!["시험".into()];
    }
    let request = PatchSlideAnnotationsRequest { base_rev: rev, ops: vec![AnnotationOp::Add { item: memo }] };
    check.patch_slide_annotations(&id, 1, deck_rev, "another-device", &request).unwrap();
    settle(cx, window, |cx| viewer.read(cx).annotations.read(cx).slide(1).is_some_and(|d| d.items.iter().any(|it| it.id == memo_id)));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "annotations-remote");
    // A press on the memo selects it: its menu has the size, 튜터에게 보이기 and 접기.
    let card = cx.update(|cx| viewer.read(cx).item_boxes.borrow().get(&memo_id).copied()).expect("the memo card was drawn");
    pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: card.center(), modifiers: none, click_count: 1, first_mouse: false }));
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: card.center(), modifiers: none, click_count: 1 }));
    settle(cx, window, |cx| viewer.read(cx).selection.as_ref().is_some_and(|s| s.ids == [memo_id.clone()]));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "memo-menu");
    dark_snapshot(cx, window, out, "memo-menu-dark");
    // ⋯ in its head opens the web's memo menu (첨부, 연결, 튜터에게 숨기기, 접기, 메모 삭제); Esc closes it.
    let dots = point(card.right() - px(17.), card.top() + px(16.));
    left_click(cx, window, dots);
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "memo-dots-menu");
    press(cx, window, "escape");
    settle(cx, window, |_| true);
    cx.update(|cx| assert!(viewer.read(cx).selection.as_ref().is_some_and(|s| s.ids == [memo_id.clone()]), "Esc closed only the menu"));
    // A second press edits it: a tag typed and ended with Enter, a slide linked from 연결's panel; both saved.
    pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: card.center(), modifiers: none, click_count: 1, first_mouse: false }));
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: card.center(), modifiers: none, click_count: 1 }));
    settle(cx, window, |cx| viewer.read(cx).editing.as_ref().is_some_and(|e| e.id == memo_id && e.tags.is_some()));
    let tag_field = cx.update(|cx| viewer.read(cx).editing.as_ref().and_then(|e| e.tags.clone())).unwrap();
    cx.update_window(window, |_, window, cx| tag_field.update(cx, |s, cx| s.focus(window, cx))).unwrap();
    for key in ["r", "e", "v", "i", "e", "w", "enter"] {
        press(cx, window, key);
    }
    let memo_of = |cx: &App| {
        viewer.read(cx).annotations.read(cx).slide(1).and_then(|d| {
            d.items.iter().find_map(|it| match &it.kind {
                ItemKind::Memo { tags, links, .. } if it.id == memo_id => Some((tags.clone(), links.clone())),
                _ => None,
            })
        })
    };
    settle(cx, window, |cx| memo_of(cx).is_some_and(|(tags, _)| tags == ["시험", "review"]));
    assert!(cx.update(|cx| viewer.read(cx).editing.is_some()), "typing in the tag field keeps the memo open");
    let link_field = cx.update(|cx| {
        viewer.update(cx, |v, cx| {
            let e = v.editing.as_mut().unwrap();
            e.linking = true;
            cx.notify();
            e.link_slide.clone().unwrap()
        })
    });
    cx.update_window(window, |_, window, cx| {
        link_field.update(cx, |s, cx| {
            s.set_value("2", window, cx);
            s.focus(window, cx);
        })
    })
    .unwrap();
    press(cx, window, "enter");
    settle(cx, window, |cx| memo_of(cx).is_some_and(|(_, links)| links == [es_api::MemoLink::Slide { slide: 2 }]));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "memo-tags");
    cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.deselect(window, cx))).unwrap();

    // The 메모 tab: the memo with its tag (the summary, no slide loaded for it); a search that matches nothing; a row
    // opens the memo on its slide.
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.ui.layout_mut().side_tab = easy_study::state::SideTab::Memos;
            cx.notify();
        })
    });
    let memos = cx.update(|cx| ws.read(cx).memos.clone()).expect("the 메모 tab");
    settle(cx, window, |cx| memos.read(cx).shown(cx).len() == 1);
    // 빠진 슬라이드 under the list, unfolded: 예전 p.3 with its memo, its rectangle and its strokes as one row.
    settle(cx, window, |cx| memos.read(cx).removed().is_some_and(|r| r.len() == 1 && r[0].slide == 3 && r[0].items.len() == 4));
    cx.update(|cx| memos.update(cx, |m, cx| m.toggle_removed(cx)));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "memo-tab");
    cx.update_window(window, |_, window, cx| memos.update(cx, |m, cx| m.set_query("없는말", window, cx))).unwrap();
    settle(cx, window, |cx| memos.read(cx).shown(cx).is_empty());
    cx.update_window(window, |_, window, cx| memos.update(cx, |m, cx| m.set_query("시험", window, cx))).unwrap();
    settle(cx, window, |cx| memos.read(cx).shown(cx).len() == 1);
    cx.update(|cx| memos.update(cx, |_, cx| cx.emit(easy_study::memos::MemoListEvent::Open { slide: 1, id: memo_id.clone() })));
    settle(cx, window, |cx| viewer.read(cx).selection.as_ref().is_some_and(|s| s.ids == [memo_id.clone()]));
    cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.deselect(window, cx))).unwrap();
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.ui.layout_mut().side_tab = easy_study::state::SideTab::Digest;
            cx.notify();
        })
    });

    // 📎 첨부 of the 필기 of p.1: every 펜 stroke as one region, the rest one each; again: all attached already.
    let panel = cx.update(|cx| ws.read(cx).chat.clone().expect("a lecture is open"));
    let items = saved(cx);
    let strokes = items.iter().filter(|it| it.kind.name() == "ink").count();
    let expected = (items.len() - strokes + usize::from(strokes > 0)).min(es_core::types::MAX_ATTACHMENTS);
    let attach = |cx: &mut HeadlessAppContext, items: Vec<es_api::AnnotationItem>| {
        cx.update(|cx| viewer.update(cx, |_, cx| cx.emit(easy_study::viewer::ViewerEvent::AttachItems { slide: 1, items, ink: true })));
    };
    attach(cx, items.clone());
    settle(cx, window, |cx| panel.read(cx).chips.items.len() == expected && panel.read(cx).chips.items.iter().all(|c| c.ready()));
    cx.update(|cx| {
        let chips = &panel.read(cx).chips.items;
        assert!(chips.iter().all(|c| c.attachment.as_ref().is_some_and(|a| a.annotation.is_some() && a.slide == Some(1))));
        assert_eq!(ws.read(cx).ui.layout().side_tab, easy_study::state::SideTab::Chat);
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "annotation-chips");
    attach(cx, items.clone());
    draw(cx, window);
    cx.update(|cx| assert_eq!(panel.read(cx).chips.items.len(), expected, "attached already"));
    // Asked with them: each item gets its dot, and the item menu counts the question.
    let chat = cx.update(|cx| panel.read(cx).chat.clone());
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.send(Some("이 필기들 설명해줘"), window, cx))).unwrap();
    settle(cx, window, |cx| !chat.read(cx).any_running() && panel.read(cx).chips.items.is_empty());
    let highlight = items.iter().find(|it| it.kind.name() == "highlight").expect("a highlight on p.1").id.clone();
    let on_item = |cx: &App| {
        let v = viewer.read(cx);
        let doc = v.annotations.read(cx).slide(1).cloned();
        let markers = es_core::annotations::markers::derive_markers(v.qa_notes.as_deref(), |s| (s == 1).then_some(doc.as_ref()).flatten(), true);
        es_core::annotations::markers::questions_on_item(markers.get(&1).map(Vec::as_slice), &highlight)
    };
    settle(cx, window, |cx| on_item(cx) == 1);
    cx.update(|cx| {
        viewer.update(cx, |v, cx| {
            v.selection = Some(easy_study::annotate::Selection { slide: 1, ids: vec![highlight.clone()] });
            cx.notify();
        })
    });
    draw(cx, window);
    snapshot(cx, window, out, "item-questions");
    cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.deselect(window, cx))).unwrap();

    // The pen's ink is kept per device.
    cx.update(|cx| viewer.update(cx, |v: &mut Viewer, cx| v.set_pens(easy_study::state::Pens { ink_color: AnnotationColor::Red, ..v.pens }, cx)));
    settle(cx, window, |cx| ws.read(cx).ui.layout().pens.ink_color == AnnotationColor::Red);
}

/// The 채팅 tab: the intro; a question with no chat makes one, sends the deck (its card) and the answer streams in
/// (the fake claude's); another chat from 대화 기록; the first one again.
fn chat(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, out: Option<&PathBuf>) {
    use es_core::types::{MessageKind, MessageRole};
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.ui.layout_mut().side_tab = easy_study::state::SideTab::Chat;
            cx.notify();
        })
    });
    let panel = cx.update(|cx| ws.read(cx).chat.clone().expect("a lecture is open"));
    let chat = cx.update(|cx| panel.read(cx).chat.clone());
    settle(cx, window, |cx| chat.read(cx).sessions.is_some());
    cx.update(|cx| {
        assert_eq!(chat.read(cx).sessions.as_ref().map(Vec::len), Some(0));
        assert!(panel.read(cx).choice.is_some(), "the fake claude is there");
    });
    // The course context: the first lecture of its course; the next one gets the first one's summary or title.
    let shown = cx.update(|cx| {
        use easy_study::chat_panel::CourseInfo;
        let w = ws.read(cx);
        let doc = chat.read(cx).doc_id.clone();
        let course = panel.read(cx).course.clone().expect("the lecture is in a course");
        assert_eq!((course.index, course.earlier_total), (1, 0));
        let next = w.courses().iter().find(|c| c.doc_ids.contains(&doc)).unwrap().doc_ids[1].clone();
        let info = CourseInfo::of(&next, w.courses(), w.docs()).unwrap();
        assert_eq!((info.index, info.earlier_total), (2, 1));
        assert_eq!(info.with_summary + info.running + info.missing.len(), 1);
        assert!(info.sentence(true).contains(&course.title));
        (course, info)
    });
    // How the next lecture's chat would say it (drawn here only).
    cx.update(|cx| {
        panel.update(cx, |p, cx| {
            p.course = Some(shown.1.clone());
            cx.notify();
        })
    });
    snapshot(cx, window, out, "chat-course");
    cx.update(|cx| {
        panel.update(cx, |p, cx| {
            p.course = Some(shown.0.clone());
            cx.notify();
        })
    });
    snapshot(cx, window, out, "chat-intro");

    let answered = |cx: &App, n: usize| {
        let c = chat.read(cx);
        !c.any_running()
            && c.session.as_ref().is_some_and(|s| {
                s.messages.iter().filter(|m| m.role == MessageRole::Assistant && m.kind == MessageKind::Question && m.text.starts_with("안녕 세계")).count() == n
            })
    };
    cx.update_window(window, |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.input.update(cx, |s, cx| s.set_value("레지스터가 뭐야?", window, cx));
            p.send(None, window, cx);
        })
    })
    .unwrap();
    settle(cx, window, |cx| answered(cx, 1));
    let first = cx.update(|cx| {
        let c = chat.read(cx);
        let s = c.session.as_ref().unwrap();
        assert!(s.summary.primed, "the deck went first");
        assert_eq!(s.messages.iter().filter(|m| m.kind == MessageKind::Prime).count(), 2, "its card");
        assert!(s.messages.iter().any(|m| m.role == MessageRole::User && m.text == "레지스터가 뭐야?"));
        assert!(panel.read(cx).input.read(cx).value().is_empty(), "the composer is emptied");
        assert_eq!(panel.read(cx).placeholder, (es_i18n::msg().chat.placeholder)(3), "not 답변을 기다리는 중… any more");
        assert_eq!(c.sessions.as_ref().map(Vec::len), Some(1));
        s.summary.id.clone()
    });
    cx.update(|cx| assert_eq!(ws.read(cx).ui.get().chats.values().next(), Some(&first), "remembered for the lecture"));
    snapshot(cx, window, out, "chat-answer");
    dark_snapshot(cx, window, out, "chat-answer-dark");
    // 대화 기록 (the clock left of 새 대화) lists the chat, the shown one's dot and time in the accent.
    left_click(cx, window, point(px(1179.), px(65.)));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "chat-history");
    press(cx, window, "escape");
    // LLM 바꾸기 (the chat's LLM chip): the web's dialog, 취소 closes it.
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.open_switch(window, cx))).unwrap();
    cx.advance_clock(Duration::from_millis(300));
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "llm-switch");
    press(cx, window, "escape");
    cx.advance_clock(Duration::from_millis(300));
    settle(cx, window, |cx| !cx.windows().is_empty());

    // A quick question in the same chat.
    let quick = es_i18n::msg().chat.quick_prompts[0];
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.send(Some(quick), window, cx))).unwrap();
    settle(cx, window, |cx| answered(cx, 2));

    // 새 대화 (the deck sent to it first), then back to the first.
    cx.update(|cx| {
        let choice = panel.read(cx).choice.clone();
        chat.update(cx, |c, cx| c.new_session(choice, 1, 1, cx))
    });
    settle(cx, window, |cx| chat.read(cx).sessions.as_ref().map(Vec::len) == Some(2) && chat.read(cx).session.as_ref().is_some_and(|s| s.summary.id != first));
    cx.update(|cx| assert!(chat.read(cx).session.as_ref().unwrap().messages.iter().all(|m| m.kind == MessageKind::Prime)));
    snapshot(cx, window, out, "chat-new");
    cx.update(|cx| chat.update(cx, |c, cx| c.select(Some(first.clone()), cx)));
    settle(cx, window, |cx| answered(cx, 2) && chat.read(cx).session_id.as_deref() == Some(first.as_str()));

    // 노트: the two Q&As of p.3 (refreshed after each answer); one opened; 현재 슬라이드만 on another slide.
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.ui.layout_mut().side_tab = easy_study::state::SideTab::Notes;
            cx.notify();
        })
    });
    let notes = cx.update(|cx| ws.read(cx).notes.clone().expect("a lecture is open"));
    settle(cx, window, |cx| notes.read(cx).notes.as_ref().is_some_and(|n| es_core::notes::note_count(n) == 2));
    cx.update(|cx| {
        let n = notes.read(cx).notes.clone().unwrap();
        assert_eq!(n.slides.iter().map(|s| s.slide).collect::<Vec<_>>(), vec![3]);
        assert_eq!(n.slides[0].entries[0].question.text, "레지스터가 뭐야?");
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "notes");

    // 노트 파일 and COURSE.md: what the two buttons open, fetched as the app fetches them.
    let (client, doc_id, course) = cx.update(|cx| {
        let w = ws.read(cx);
        let doc = chat.read(cx).doc_id.clone();
        (w.client.clone(), doc.clone(), w.courses().iter().find(|c| c.doc_ids.contains(&doc)).unwrap().clone())
    });
    let notes_md = String::from_utf8(client.notes_markdown(&doc_id).unwrap()).unwrap();
    assert!(notes_md.contains("레지스터가 뭐야?"), "{notes_md}");
    let course_md = String::from_utf8(client.course_markdown(&course.id).unwrap()).unwrap();
    assert!(course_md.contains(&course.title), "{course_md}");
}

/// 선택·첨부: a drag on slide 3 selects a region, its menu attaches it (a chip, cropped by the server); an image goes
/// along; the question carries both. Then a region asked about at once (이 부분 설명해줘).
fn attachments(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, out: Option<&PathBuf>) {
    use es_core::types::{AttachmentKind, MessageKind, MessageRole};
    let viewer = cx.update(|cx| viewer_of_app(ws, cx)).expect("a lecture is open");
    let panel = cx.update(|cx| ws.read(cx).chat.clone().expect("a lecture is open"));
    let chat = cx.update(|cx| panel.read(cx).chat.clone());
    cx.update(|cx| viewer.update(cx, |v, cx| v.go_to(3, cx)));
    settle(cx, window, |cx| viewer.read(cx).bounds.borrow().contains_key(&3));
    let bounds = cx.update(|cx| viewer.read(cx).bounds.borrow()[&3]);
    let at = |x: f32, y: f32| point(bounds.origin.x + bounds.size.width * x, bounds.origin.y + bounds.size.height * y);
    let none = Modifiers::default();
    let select = |cx: &mut HeadlessAppContext, from: (f32, f32), to: (f32, f32)| {
        pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at(from.0, from.1), modifiers: none, click_count: 1, first_mouse: false }));
        pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: at(to.0, to.1), pressed_button: Some(MouseButton::Left), modifiers: none }));
        pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at(to.0, to.1), modifiers: none, click_count: 1 }));
        draw(cx, window);
        cx.update(|cx| viewer.read(cx).region).expect("a region is selected")
    };
    let questions = |cx: &App| {
        chat.read(cx).session.as_ref().map_or(0, |s| s.messages.iter().filter(|m| m.role == MessageRole::Assistant && m.kind == MessageKind::Question && m.text.starts_with("안녕 세계")).count())
    };
    let before = cx.update(|cx| questions(cx));

    let (slide, rect) = select(cx, (0.15, 0.2), (0.6, 0.55));
    assert_eq!(slide, 3);
    assert!((rect.x - 0.15).abs() < 0.01 && (rect.w - 0.45).abs() < 0.01, "{rect:?}");
    snapshot(cx, window, out, "region-menu");
    cx.update(|cx| viewer.update(cx, |v, cx| v.use_region(slide, rect, false, cx)));
    settle(cx, window, |cx| panel.read(cx).chips.items.first().is_some_and(|c| c.ready()));
    cx.update(|cx| {
        assert!(viewer.read(cx).region.is_none(), "the menu closed");
        let chip = &panel.read(cx).chips.items[0];
        let a = chip.attachment.as_ref().unwrap();
        assert_eq!((a.kind, a.slide), (AttachmentKind::Region, Some(3)));
    });

    // An image (a picked file, as a drop or a paste gives it): uploaded, its chip ready.
    let mut png = Vec::new();
    image::RgbImage::from_pixel(40, 30, image::Rgb([200, 60, 60])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.attach_images(vec![("red.png".into(), png)], false, window, cx))).unwrap();
    settle(cx, window, |cx| panel.read(cx).chips.items.len() == 2 && panel.read(cx).chips.items.iter().all(|c| c.ready()));
    snapshot(cx, window, out, "chat-chips");

    // Sent with the question; the chips go.
    cx.update_window(window, |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.input.update(cx, |s, cx| s.set_value("둘 다 설명해줘", window, cx));
            p.send(None, window, cx);
        })
    })
    .unwrap();
    settle(cx, window, |cx| !chat.read(cx).any_running() && questions(cx) == before + 1);
    cx.update(|cx| {
        assert!(panel.read(cx).chips.items.is_empty());
        let s = chat.read(cx).session.as_ref().unwrap();
        let asked = s.messages.iter().rev().find(|m| m.role == MessageRole::User).unwrap();
        assert_eq!(asked.text, "둘 다 설명해줘");
        let kinds: Vec<AttachmentKind> = asked.attachments.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, vec![AttachmentKind::Region, AttachmentKind::Image]);
    });
    snapshot(cx, window, out, "chat-attached");

    // 이 부분 설명해줘: attached and asked at once.
    let (slide, rect) = select(cx, (0.5, 0.5), (0.9, 0.8));
    cx.update(|cx| viewer.update(cx, |v, cx| v.use_region(slide, rect, true, cx)));
    settle(cx, window, |cx| !chat.read(cx).any_running() && questions(cx) == before + 2);
    cx.update(|cx| {
        let s = chat.read(cx).session.as_ref().unwrap();
        let asked = s.messages.iter().rev().find(|m| m.role == MessageRole::User).unwrap();
        assert_eq!(asked.text, es_i18n::msg().attach.explain_region);
        assert_eq!(asked.attachments.len(), 1);
        assert!(panel.read(cx).chips.items.is_empty());
    });

    // A click (no drag) selects nothing.
    pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at(0.3, 0.3), modifiers: none, click_count: 1, first_mouse: false }));
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at(0.3, 0.3), modifiers: none, click_count: 1 }));
    draw(cx, window);
    cx.update(|cx| assert!(viewer.read(cx).region.is_none()));

    // 질문 표시: the two regions asked about, from the notes; a click on a "Q" opens its question in the chat, a
    // right-click hides it (kept with the slide's 필기).
    use es_core::annotations::markers::derive_markers;
    let markers = |cx: &App| {
        let v = viewer.read(cx);
        let doc = v.annotations.read(cx).slide(3).cloned();
        derive_markers(v.qa_notes.as_deref(), |s| (s == 3).then_some(doc.as_ref()).flatten(), v.markers_shown).remove(&3).unwrap_or_default()
    };
    settle(cx, window, |cx| markers(cx).len() == 2 && viewer.read(cx).annotations.read(cx).slide(3).is_some());
    wait_for_images(cx, window);
    snapshot(cx, window, out, "question-markers");
    let first = cx.update(|cx| markers(cx)[0].clone());
    let label = at(first.rect.x as f32, first.rect.y as f32) - point(px(16.), px(-8.));
    cx.update(|cx| chat.update(cx, |c, cx| c.select(None, cx)));
    pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: label, modifiers: none, click_count: 1, first_mouse: false }));
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: label, modifiers: none, click_count: 1 }));
    settle(cx, window, |cx| chat.read(cx).session.as_ref().is_some_and(|s| s.summary.id == first.key.session_id));
    draw(cx, window);
    cx.update(|cx| assert!(viewer.read(cx).region.is_none(), "the click went to the marker, not the slide"));
    pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Right, position: label, modifiers: none, click_count: 1, first_mouse: false }));
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position: label, modifiers: none, click_count: 1 }));
    settle(cx, window, |cx| markers(cx).len() == 1 && !viewer.read(cx).annotations.read(cx).core.saving());
    cx.update(|cx| assert_eq!(viewer.read(cx).annotations.read(cx).slide(3).unwrap().hidden_markers, first.questions.iter().map(|q| q.key.clone()).collect::<Vec<_>>()));
}

/// 녹음 (DESIGN §22) with a 440 Hz tone instead of the microphone and the fake whisper: the one-time notice, then the
/// running recording in the bar (clock, meter, pause / 계속 / stop) and the strip under it. The slide moved to while
/// recording is stamped with the recording's clock; a pause keeps the clock; the stop uploads the rest, the server
/// transcribes it ("tone-440"), and nothing is left in the spool.
fn recording(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, check: &Client, home: &std::path::Path, out: Option<&PathBuf>) {
    use es_core::recording::recorder::RecorderPhase;
    use gpui_kit::component::WindowExt;
    let phase = |cx: &App| ws.read(cx).recorder.read(cx).snapshot.phase;
    let seconds = |cx: &App| ws.read(cx).recorder.read(cx).snapshot.seconds;
    let viewer = cx.update(|cx| viewer_of_app(ws, cx)).unwrap();
    let doc = cx.update(|cx| viewer.read(cx).doc.id.clone());
    cx.update(|cx| viewer.update(cx, |v, cx| v.go_to(1, cx)));
    settle(cx, window, |_| true);

    // The record button asks once about recording rules; then the tone is recorded. The settings left before have
    // faded out first (the kit's 250 ms; a dialog opened while another still fades gets no dim).
    cx.advance_clock(Duration::from_millis(300));
    settle(cx, window, |_| true);
    cx.update_window(window, |_, window, cx| ws.update(cx, |w, cx| w.start_recording(window, cx))).unwrap();
    settle(cx, window, |_| true);
    let asked = cx.update_window(window, |_, window, cx| window.has_active_dialog(cx)).unwrap();
    assert!(asked, "the notice about recording rules");
    // The notice fades in (the kit's 250 ms): the snapshot after it.
    cx.advance_clock(Duration::from_millis(300));
    settle(cx, window, |_| true);
    snapshot(cx, window, out, "recording-consent");
    press(cx, window, "enter");
    settle(cx, window, |cx| phase(cx) == RecorderPhase::Recording);
    cx.update(|cx| assert!(ws.read(cx).ui.layout().recording_consent, "asked once"));
    settle(cx, window, |cx| seconds(cx) >= 1.);
    cx.update(|cx| viewer.update(cx, |v, cx| v.go_to(2, cx)));
    settle(cx, window, |cx| seconds(cx) >= 3. && ws.read(cx).recorder.read(cx).level > 0.);
    wait_for_images(cx, window);
    snapshot(cx, window, out, "recording");

    // A pause keeps the clock (the device is released), 계속 goes on.
    cx.update(|cx| ws.update(cx, |w, cx| w.recorder.update(cx, |r, cx| r.pause(cx)).detach()));
    settle(cx, window, |cx| phase(cx) == RecorderPhase::Paused && ws.read(cx).recorder.read(cx).level == 0.);
    let at = cx.update(|cx| ws.read(cx).recorder.read(cx).clock());
    std::thread::sleep(Duration::from_millis(400));
    settle(cx, window, |_| true);
    cx.update(|cx| assert_eq!(ws.read(cx).recorder.read(cx).clock(), at, "the clock stands still during a pause"));

    // 필기 made meanwhile carries the recording's moment (그때 필기 재생).
    {
        use es_core::annotations::Tool;
        let rid = cx.update(|cx| ws.read(cx).recorder.read(cx).snapshot.recording_id.clone()).expect("the recording's id");
        settle(cx, window, |cx| viewer.read(cx).bounds.borrow().contains_key(&2) && viewer.read(cx).annotations.read(cx).slide(2).is_some());
        let bounds = cx.update(|cx| viewer.read(cx).bounds.borrow()[&2]);
        let at_slide = |x: f32, y: f32| point(bounds.origin.x + bounds.size.width * x, bounds.origin.y + bounds.size.height * y);
        let none = Modifiers::default();
        cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.set_tool(Tool::Rect, window, cx))).unwrap();
        let (from, to) = (at_slide(0.7, 0.3), at_slide(0.85, 0.45));
        pointer(cx, window, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: from, modifiers: none, click_count: 1, first_mouse: false }));
        pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), modifiers: none }));
        pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: to, modifiers: none, click_count: 1 }));
        settle(cx, window, |cx| !viewer.read(cx).annotations.read(cx).core.saving());
        let items = check.slide_annotations(&doc, 2).unwrap().items;
        let stamps: Vec<_> = items.iter().filter_map(|it| it.recorded_at.clone()).collect();
        assert_eq!(stamps.len(), 1, "{items:?}");
        assert_eq!(stamps[0].rid, rid);
        assert!((stamps[0].t - (at * 1000.).round() / 1000.).abs() < 1e-9, "stamped at {} (the clock stood at {at})", stamps[0].t);
        cx.update_window(window, |_, window, cx| viewer.update(cx, |v, cx| v.set_tool(Tool::Select, window, cx))).unwrap();
    }
    snapshot(cx, window, out, "recording-paused");
    cx.update(|cx| ws.update(cx, |w, cx| w.recorder.update(cx, |r, cx| r.resume(cx)))).unwrap();
    settle(cx, window, |cx| phase(cx) == RecorderPhase::Recording && seconds(cx) >= at.floor() + 1.);

    // 정지: the rest is uploaded and the server finishes the recording.
    cx.update(|cx| ws.update(cx, |w, cx| w.recorder.update(cx, |r, cx| r.stop(cx)).detach()));
    settle(cx, window, |cx| phase(cx) == RecorderPhase::Idle);
    snapshot(cx, window, out, "recording-saved");
    let recordings = check.recordings(&doc).unwrap();
    assert_eq!(recordings.len(), 1, "{recordings:?}");
    let rec = &recordings[0];
    assert!((3.5..30.).contains(&rec.duration_sec), "{rec:?}");
    assert!(!es_core::recording::labels::is_live(rec.status), "{rec:?}");
    let spool = home.join("recording-spool").join("local");
    assert_eq!(std::fs::read_dir(&spool).map_or(0, |d| d.count()), 0, "the spool is empty again");
    // The slides viewed, on the recording's clock: slide 1 from the start, slide 2 after about a second.
    let timeline = find_file(&home.join("library"), &rec.id, "timeline.json").expect("the slide-view events");
    let events: Vec<es_core::types::SlideViewEvent> = serde_json::from_slice(&std::fs::read(timeline).unwrap()).unwrap();
    assert_eq!((events[0].t, events[0].slide), (0., 1), "{events:?}");
    assert!(events.iter().any(|e| e.slide == 2 && (0.8..3.).contains(&e.t)), "{events:?}");

    // The 녹음 tab: the recording, and its transcript once the server has it (the fake whisper names the tone).
    cx.update(|cx| ws.update(cx, |w, cx| w.show_recordings(cx)));
    let panel = cx.update(|cx| ws.read(cx).recordings.clone()).expect("the 녹음 tab");
    let segments = |cx: &App| segments_of(ws, &doc, &rec.id, cx);
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        settle(cx, window, |_| true);
        if cx.update(|cx| segments(cx).iter().any(|s| s.text.contains("tone-440"))) {
            break;
        }
        assert!(Instant::now() < deadline, "no transcript: {:?} {:?}", check.transcript(&doc, &rec.id), check.recording(&doc, &rec.id));
        std::thread::sleep(Duration::from_millis(200));
    }
    cx.update(|cx| assert_eq!(panel.read(cx).list.list().map(|l| l.len()), Some(1)));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "recordings-tab");

    // "여기부터 p.2" on the first line: the server keeps the marker and re-aligns the transcript.
    let first = cx.update(|cx| segments(cx)[0].start);
    cx.update_window(window, |_, window, cx| {
        panel.update(cx, |p, cx| p.mark(es_core::recording::markers::MarkerAction::Add { t: first, slide: Some(2) }, window, cx))
    })
    .unwrap();
    settle(cx, window, |cx| {
        let (markers, pending) = panel.read(cx).markers();
        !pending && markers.len() == 1
    });
    settle(cx, window, |cx| segments(cx).first().is_some_and(|s| s.slide == Some(2)));
    let kept = check.transcript(&doc, &rec.id).unwrap().markers.unwrap_or_default();
    assert_eq!(kept.iter().map(|m| (m.t, m.slide)).collect::<Vec<_>>(), vec![(first, Some(2))]);
    wait_for_images(cx, window);
    snapshot(cx, window, out, "recordings-marker");

    // 이름 바꾸기: typed, then Enter.
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.start_rename(&rec.title, window, cx))).unwrap();
    let input = cx.update(|cx| panel.read(cx).rename_input().cloned()).expect("the title field");
    cx.update_window(window, |_, window, cx| input.update(cx, |s, cx| s.set_value("1주차 녹음", window, cx))).unwrap();
    press(cx, window, "enter");
    settle(cx, window, |cx| panel.read(cx).selected(cx).is_some_and(|r| r.title == "1주차 녹음"));
    assert_eq!(check.recording(&doc, &rec.id).unwrap().title, "1주차 녹음");

    // A memo's link plays the recording from its moment; 슬라이드 따라가기 brings the slide being discussed (p.2, by
    // the marker), 그때 필기 재생 shows the 필기 made up to the playhead (not the rectangle drawn later).
    cx.update(|cx| viewer.update(cx, |v, cx| v.go_to(1, cx)));
    settle(cx, window, |cx| viewer.read(cx).focused == 1);
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.play_request(&rec.id, 0.5, window, cx))).unwrap();
    let player = |cx: &App| panel.read(cx).player().map(|p| (p.read(cx).playing(), p.read(cx).time()));
    settle(cx, window, |cx| player(cx).is_some_and(|(playing, t)| playing && t >= 0.7));
    settle(cx, window, |cx| viewer.read(cx).focused == 2);
    // The viewer knows the playhead (a memo's "지금 재생 위치 연결"), and nothing is hidden before 그때 필기 재생.
    cx.update(|cx| {
        let v = viewer.read(cx);
        assert!(v.playhead.as_ref().is_some_and(|(rid, t)| *rid == rec.id && *t >= 0.5), "{:?}", v.playhead);
        assert_eq!(v.replay, None);
    });
    cx.update(|cx| panel.update(cx, |p, cx| p.set_replay(true, cx)));
    settle(cx, window, |cx| viewer.read(cx).replay.as_ref().is_some_and(|(rid, t)| *rid == rec.id && *t >= 0.5));
    cx.update(|cx| {
        let v = viewer.read(cx);
        let (rid, t) = v.replay.clone().unwrap();
        let items = v.annotations.read(cx).slide(2).map(|d| d.items.clone()).unwrap_or_default();
        let stamped = items.iter().find(|it| it.recorded_at.is_some()).expect("the rectangle drawn while recording");
        assert!(!es_core::annotations::replay_visible(stamped, Some((&rid, t))), "drawn at {:?}, the playhead at {t}", stamped.recorded_at);
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "recordings-playing");
    cx.update(|cx| panel.update(cx, |p, cx| p.set_replay(false, cx)));
    settle(cx, window, |cx| viewer.read(cx).replay.is_none());
    cx.update(|cx| panel.read(cx).player().cloned().unwrap().update(cx, |p, cx| p.pause(cx)));
    settle(cx, window, |cx| player(cx).is_some_and(|(playing, _)| !playing));

    // 녹음 파일 올리기: a WAV of a 660 Hz tone joins the list and is transcribed.
    let wav = home.join("upload-660.wav");
    write_tone_wav(&wav, 660., 3.);
    let settings = es_core::recording::uploads::UploadSettings { language: es_core::types::RecordingLanguage::Ko, model: None };
    let title = cx.update(|cx| panel.read(cx).doc.title.clone());
    cx.update_window(window, |_, window, cx| {
        let uploads = ws.read(cx).uploads.clone();
        uploads.update(cx, |u, cx| u.upload(&doc, &title, vec![wav.clone()], settings, window, cx));
    })
    .unwrap();
    settle(cx, window, |cx| {
        ws.read(cx).uploads.read(cx).list.uploads().is_empty() && panel.read(cx).list.list().is_some_and(|l| l.len() == 2)
    });
    let uploaded = check.recordings(&doc).unwrap().into_iter().find(|r| r.id != rec.id).expect("the uploaded recording");
    let deadline = Instant::now() + Duration::from_secs(90);
    while !check.transcript(&doc, &uploaded.id).unwrap().segments.iter().any(|s| s.text.contains("tone-660")) {
        assert!(Instant::now() < deadline, "the upload was not transcribed: {:?}", check.recording(&doc, &uploaded.id));
        std::thread::sleep(Duration::from_millis(200));
    }
    cx.update(|cx| panel.update(cx, |p, cx| p.pick(uploaded.id.clone(), cx)));
    settle(cx, window, |cx| segments_of(ws, &doc, &uploaded.id, cx).iter().any(|s| s.text.contains("tone-660")));
    wait_for_images(cx, window);
    snapshot(cx, window, out, "recordings-uploaded");

    // 지우기 asks first; then the recording is gone from the server and the list.
    let info = cx.update(|cx| panel.read(cx).selected(cx)).expect("the uploaded recording");
    cx.update_window(window, |_, window, cx| panel.update(cx, |p, cx| p.delete(info, window, cx))).unwrap();
    assert!(cx.update_window(window, |_, window, cx| window.has_active_dialog(cx)).unwrap());
    press(cx, window, "enter");
    settle(cx, window, |cx| panel.read(cx).list.list().is_some_and(|l| l.len() == 1));
    assert_eq!(check.recordings(&doc).unwrap().iter().map(|r| r.id.clone()).collect::<Vec<_>>(), vec![rec.id.clone()]);
}

/// The lines of a recording as its feed has them.
fn segments_of(ws: &Entity<Workspace>, doc: &str, rid: &str, cx: &App) -> Vec<es_core::types::TranscriptSegment> {
    ws.read(cx).feeds.read(cx).snapshot(doc, rid).map(|f| f.segments.clone()).unwrap_or_default()
}

/// A 16 kHz mono 16-bit WAV of a sine tone (what the fake ffmpeg takes).
fn write_tone_wav(path: &std::path::Path, hz: f64, seconds: f64) {
    let n = (16_000. * seconds) as u32;
    let mut bytes = Vec::with_capacity(44 + n as usize * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + n * 2).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&16_000u32.to_le_bytes());
    bytes.extend_from_slice(&32_000u32.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        let v = (i as f64 / 16_000. * hz * std::f64::consts::TAU).sin() * 0.4 * i16::MAX as f64;
        bytes.extend_from_slice(&(v as i16).to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// The file `name` in a folder `dir_name` somewhere under `root`.
fn find_file(root: &std::path::Path, dir_name: &str, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path.file_name().is_some_and(|n| n == dir_name) && path.join(name).is_file() {
            return Some(path.join(name));
        }
        if let Some(found) = find_file(&path, dir_name, name) {
            return Some(found);
        }
    }
    None
}

fn viewer_of_app(ws: &Entity<Workspace>, cx: &App) -> Option<Entity<easy_study::viewer::Viewer>> {
    match &ws.read(cx).screen {
        Screen::Lecture(v) => Some(v.clone()),
        Screen::Library => None,
    }
}

/// A deck of 960×540 slides, each a title and two lines (tests/versions.test.ts SLIDES), written byte by byte
/// (tests/pdfFixtures.ts).
fn lecture_pdf(keys: &[&str]) -> Vec<u8> {
    let slide = |key: &str| -> [&str; 3] {
        match key {
            "A" => ["Lexical analysis", "Tokens are the smallest units of meaning", "A scanner groups characters into lexemes"],
            "B" => ["Regular expressions", "Patterns describe the shape of every token", "The Kleene star repeats a pattern zero or more times"],
            "C" => ["Finite automata", "A DFA has exactly one transition per symbol", "Subset construction turns an NFA into a DFA"],
            "D" => ["Context free grammars", "Productions rewrite nonterminals into strings", "Derivations build parse trees from the start symbol"],
            "E" => ["Top down parsing", "Recursive descent mirrors the grammar in code", "FIRST and FOLLOW sets decide which production to use"],
            "E2" => ["Top down parsing", "Recursive descent mirrors the grammar in code", "Predictive tables are filled from the FIRST sets"],
            "F" => ["Bottom up parsing", "Shift reduce parsers build the tree from the leaves", "LR items track how much of a production was seen"],
            "X" => ["Error recovery", "Panic mode skips input until a synchronizing token", "Good messages point at the real cause of an error"],
            _ => unreachable!(),
        }
    };
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string();
    let mut objects = vec![String::new(), String::new(), font];
    let mut kids = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        let [title, a, b] = slide(key);
        let content = format!(
            "BT /F1 32 Tf 60 440 Td ({title}) Tj ET\nBT /F1 20 Tf 60 360 Td ({a}) Tj ET\nBT /F1 20 Tf 60 316 Td ({b}) Tj ET\nBT /F1 14 Tf 900 20 Td ({}) Tj ET",
            i + 1
        );
        let page = objects.len() + 1;
        kids.push(format!("{page} 0 R"));
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 960 540] /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>", page + 1));
        objects.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
    }
    objects[0] = "<< /Type /Catalog /Pages 2 0 R >>".into();
    objects[1] = format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), keys.len());
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let start = pdf.len();
    let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        xref.push_str(&format!("{offset:010} 00000 n \n"));
    }
    xref.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1));
    pdf.extend_from_slice(xref.as_bytes());
    pdf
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
    let ids: Vec<String> = names.iter().map(|n| client.upload_doc(pdf.clone(), &format!("{n}.pdf"), None).unwrap().id).collect();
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
#[track_caller]
/// The messages the window shows now.
fn notifications(cx: &mut HeadlessAppContext) -> usize {
    cx.update(|cx| easy_study::toast::shown(cx).len())
}

fn settle(cx: &mut HeadlessAppContext, window: AnyWindowHandle, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        // The test dispatcher's clock: timers (the lecture conversion polling) fire only when it moves.
        cx.advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        draw(cx, window);
        if cx.update(|cx| done(cx)) {
            cx.run_until_parked();
            draw(cx, window);
            return;
        }
        assert!(Instant::now() < deadline, "the app did not get there in time ({})", std::panic::Location::caller());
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
        // Animations (a dialog fading in, a toast sliding in) run on the test dispatcher's clock.
        cx.advance_clock(Duration::from_millis(100));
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

fn press(cx: &mut HeadlessAppContext, window: AnyWindowHandle, key: &'static str) {
    let keystroke = Keystroke::parse(key).unwrap();
    cx.update_window(window, move |_, window, cx| {
        window.dispatch_keystroke(keystroke, cx);
    })
    .unwrap();
    cx.run_until_parked();
    draw(cx, window);
}

/// The mouse moved to `at`, then a left click there.
fn left_click(cx: &mut HeadlessAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    let none = Modifiers::default();
    pointer(cx, window, PlatformInput::MouseMove(MouseMoveEvent { position: at, pressed_button: None, modifiers: none }));
    draw(cx, window);
    let down = MouseDownEvent { button: MouseButton::Left, position: at, modifiers: none, click_count: 1, first_mouse: false };
    pointer(cx, window, PlatformInput::MouseDown(down));
    pointer(cx, window, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers: none, click_count: 1 }));
}

fn pointer(cx: &mut HeadlessAppContext, window: AnyWindowHandle, event: PlatformInput) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(event, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
}

/// 설정 (⌘,): 공부 with the LLM picker (a model chosen there is kept for the server and used by 정리본), 정보.
fn settings(cx: &mut HeadlessAppContext, window: AnyWindowHandle, ws: &Entity<Workspace>, out: Option<&PathBuf>) {
    use easy_study::settings::{self, Section};
    use gpui_kit::component::WindowExt;
    let view = cx.update_window(window, |_, window, cx| settings::open(None, Some(ws.clone()), window, cx)).unwrap();
    cx.update(|cx| {
        view.update(cx, |v, cx| v.show(Section::Study, cx))
    });
    wait_for_images(cx, window);
    // One page of sections: 공부 scrolled to the top, and the list still says so after the scroll.
    draw(cx, window);
    cx.update(|cx| assert_eq!(view.read(cx).section, Section::Study));
    snapshot(cx, window, out, "settings-study");
    let providers = cx.update(|cx| ws.read(cx).health.providers.clone());
    if let Some(p) = providers.iter().find(|p| p.available && p.models.len() > 1) {
        let model = p.models.iter().map(|m| m.id.clone()).find(|id| *id != p.default_model).unwrap();
        let choice = es_core::providers::ProviderChoice { provider: p.id.clone(), model: model.clone(), effort: String::new() };
        cx.update(|cx| ws.update(cx, |w, cx| w.set_choice(choice.clone(), cx)));
        assert_eq!(cx.update(|cx| ws.read(cx).llm_choice()).map(|c| c.model), Some(model));
    }
    // 앞뒤 슬라이드 and 메모를 튜터에게: kept, and the open chat follows.
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.set_neighbors(2, cx);
            w.set_memos_to_tutor(false, cx);
        })
    });
    cx.update(|cx| {
        let w = ws.read(cx);
        assert_eq!((w.ui.layout().neighbors, w.ui.layout().memos_to_tutor), (Some(2), Some(false)));
        let p = w.chat.as_ref().unwrap().read(cx);
        assert_eq!((p.neighbors, p.memos_to_tutor), (2, false));
    });
    draw(cx, window);
    snapshot(cx, window, out, "settings-study-set");
    cx.update(|cx| {
        ws.update(cx, |w, cx| {
            w.set_neighbors(1, cx);
            w.set_memos_to_tutor(true, cx);
        })
    });
    // 녹음: the server's speech recognition (the models count as installed), the settings kept on this device.
    cx.update(|cx| {
        view.update(cx, |v, cx| v.show(Section::Recording, cx))
    });
    settle(cx, window, |cx| view.read(cx).asr.as_ref().is_some_and(|a| a.read(cx).status().is_some()));
    snapshot(cx, window, out, "settings-recording");
    cx.update(|cx| {
        view.update(cx, |v, cx| v.show(Section::About, cx))
    });
    wait_for_images(cx, window);
    snapshot(cx, window, out, "settings-about");
    cx.update_window(window, |_, window, cx| window.close_all_dialogs(cx)).unwrap();
}

/// The screen in the dark theme, then light again (only when snapshots are kept).
fn dark_snapshot(cx: &mut HeadlessAppContext, window: AnyWindowHandle, out: Option<&PathBuf>, name: &str) {
    use gpui_kit::component::{Theme, ThemeMode};
    if out.is_none() {
        return;
    }
    let set = |cx: &mut HeadlessAppContext, mode| cx.update_window(window, |_, window, cx| Theme::change(mode, Some(window), cx)).unwrap();
    set(cx, ThemeMode::Dark);
    settle(cx, window, |_| true);
    snapshot(cx, window, out, name);
    set(cx, ThemeMode::Light);
    settle(cx, window, |_| true);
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
