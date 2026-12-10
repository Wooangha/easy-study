//! The port of the chat's JavaScript-sensitive logic gives the TypeScript's own answers (tests/golden/chat.json,
//! written by scripts/native-golden.ts): Date.parse and toISOString, the selection geometry (Math.hypot, rounding),
//! file kinds, pasted names and JavaScript's whitespace, the 413 messages, firstLine in UTF-16 units, and the limit
//! windows looked at from several moments.

use es_core::annotations::round_rect;
use es_core::attachments::{
    AttachError, ClientBox, FileLike, attach_error, classify_drag_types, clipboard_images, frame_pixels, image_content_type, image_frame, is_generic_pasted_name,
    is_image_like, is_pdf_like, moved_beyond, rect_in_box, region_from_points, to_image_point,
};
use es_core::ink::{js_hypot, js_round};
use es_core::js_date::{date_parse, iso_string};
use es_core::menu::PxSize;
use es_core::notes::first_line;
use es_core::types::{ImagePoint, RegionRect, UsageLimits};
use es_core::usage::{LimitItemKind, LimitLevel, current_windows, limit_items, limits_age, newer_limits, next_limits_change, read_usage_limits, status_holds};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn golden() -> Value {
    serde_json::from_str(include_str!("golden/chat.json")).unwrap()
}

fn list<'a>(g: &'a Value, key: &str) -> &'a Vec<Value> {
    g[key].as_array().unwrap_or_else(|| panic!("{key}"))
}

fn parse<T: DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

/// A number, or NaN for null (JSON has no NaN).
fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

fn same(a: f64, b: f64) -> bool {
    a == b || (a.is_nan() && b.is_nan())
}

fn rect(v: &Value) -> RegionRect {
    RegionRect { x: f(&v["x"]), y: f(&v["y"]), w: f(&v["w"]), h: f(&v["h"]) }
}

fn point(v: &Value) -> ImagePoint {
    ImagePoint { x: f(&v["x"]), y: f(&v["y"]) }
}

fn client_box(v: &Value) -> ClientBox {
    ClientBox { left: f(&v["left"]), top: f(&v["top"]), width: f(&v["width"]), height: f(&v["height"]) }
}

#[test]
fn date_parse_reads_timestamps_as_v8_does() {
    let g = golden();
    for case in list(&g, "dates") {
        let s = case[0].as_str().unwrap();
        assert!(same(date_parse(s), num(&case[1])), "{s:?}: {} vs {}", date_parse(s), case[1]);
    }
}

#[test]
fn iso_string_writes_times_as_v8_does() {
    let g = golden();
    for case in list(&g, "isoStrings") {
        assert_eq!(iso_string(f(&case[0])).as_deref(), case[1].as_str(), "{}", case[0]);
    }
    assert_eq!(iso_string(f64::NAN), None);
    assert_eq!(iso_string(8.64e15 + 1.), None);
}

#[test]
fn the_selection_geometry_gives_the_same_numbers() {
    let g = golden();
    for case in list(&g, "frames") {
        let image = case["image"].as_f64();
        assert_eq!(image_frame(f(&case["box"]), image), rect(&case["frame"]), "{case}");
    }
    for case in list(&g, "drags") {
        let b = client_box(&case["box"]);
        let frame = rect(&case["frame"]);
        let (from, to) = ((f(&case["from"][0]), f(&case["from"][1])), (f(&case["to"][0]), f(&case["to"][1])));
        let a = to_image_point(from.0, from.1, &b, &frame);
        let c = to_image_point(to.0, to.1, &b, &frame);
        assert_eq!(a, point(&case["a"]), "{case}");
        assert_eq!(c, point(&case["b"]), "{case}");
        let size = frame_pixels(&b, &frame);
        assert_eq!(size, PxSize { width: f(&case["size"]["width"]), height: f(&case["size"]["height"]) }, "{case}");
        let r = region_from_points(a, c, size, f(&case["minPx"]));
        assert_eq!(r, rect(&case["rect"]), "{case}");
        assert_eq!(rect_in_box(&r, &frame), rect(&case["inBox"]), "{case}");
        assert_eq!(js_hypot(&[to.0 - from.0, to.1 - from.1]), f(&case["hypot"]), "{case}");
        for (i, t) in [5., 6., 8.].into_iter().enumerate() {
            assert_eq!(Some(moved_beyond(from, to, t)), case["moved"][i].as_bool(), "{case}");
        }
    }
    for case in list(&g, "roundRects") {
        assert_eq!(round_rect(rect(&case[0])), rect(&case[1]), "{case}");
    }
}

#[test]
fn files_drags_and_pastes_are_told_apart_alike() {
    let g = golden();
    for case in list(&g, "files") {
        let file = FileLike { name: case[0].as_str().unwrap(), mime: case[1].as_str().unwrap() };
        assert_eq!(Some(is_pdf_like(&file)), case[2].as_bool(), "{case}");
        assert_eq!(Some(is_image_like(&file)), case[3].as_bool(), "{case}");
        assert_eq!(Some(image_content_type(&file)), case[4].as_str(), "{case}");
    }
    for case in list(&g, "dragTypes") {
        let types: Vec<&str> = case[0].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        let k = classify_drag_types(&types);
        assert_eq!((Some(k.pdf), Some(k.image), Some(k.unknown)), (case[1]["pdf"].as_bool(), case[1]["image"].as_bool(), case[1]["unknown"].as_bool()), "{case}");
    }
    for case in list(&g, "pastedNames") {
        assert_eq!(Some(is_generic_pasted_name(case[0].as_str().unwrap())), case[1].as_bool(), "{case}");
    }
    let shot = [FileLike { name: "a.png", mime: "image/png" }];
    for case in list(&g, "blank") {
        assert_eq!(Some(clipboard_images(case[0].as_str().unwrap(), &shot).len() == 1), case[1].as_bool(), "{case}");
    }
}

#[test]
fn a_413_keeps_only_the_servers_own_message() {
    let g = golden();
    for case in list(&g, "serverMessages") {
        let m = case[0].as_str().unwrap();
        assert_eq!(Some(!m.is_empty() && attach_error(413, m) == AttachError::Server(m)), case[1].as_bool(), "{case}");
    }
}

#[test]
fn first_line_counts_utf16_units() {
    let g = golden();
    for case in list(&g, "firstLines") {
        let max = case[1].as_u64().unwrap() as usize;
        assert_eq!(Some(first_line(case[0].as_str().unwrap(), max).as_str()), case[2].as_str(), "{case}");
    }
}

#[test]
fn limit_windows_hold_reset_and_warn_alike() {
    let g = golden();
    let reports = list(&g, "limits");
    let level = |l: LimitLevel| match l {
        LimitLevel::Ok => "ok",
        LimitLevel::Warn => "warn",
        LimitLevel::Danger => "danger",
    };
    for report in reports {
        let limits: UsageLimits = parse(&report["limits"]);
        for case in report["cases"].as_array().unwrap() {
            let now = f(&case["now"]);
            let current = current_windows(&limits, now);
            assert_eq!(current, parse::<Vec<usize>>(&case["current"]), "{report} at {now}");
            let percents: Vec<f64> = current.iter().map(|&i| js_round(limits.windows[i].used_percent)).collect();
            assert_eq!(percents, parse::<Vec<f64>>(&case["percents"]), "{report} at {now}");
            assert_eq!(Some(status_holds(&limits, now)), case["holds"].as_bool(), "{report} at {now}");
            let items = limit_items(Some(&limits), now);
            assert_eq!(items.iter().map(|i| level(i.level)).collect::<Vec<_>>(), parse::<Vec<String>>(&case["levels"]), "{report} at {now}");
            let resets: Vec<bool> = items.iter().map(|i| matches!(i.kind, LimitItemKind::Window { resets_at: Some(_), .. })).collect();
            assert_eq!(resets, parse::<Vec<bool>>(&case["resets"]), "{report} at {now}");
            assert_eq!(Some(limits_age(&limits, now).is_some()), case["aged"].as_bool(), "{report} at {now}");
            assert_eq!(next_limits_change(&limits, now), case["next"].as_f64(), "{report} at {now}");
        }
    }
    let parsed: Vec<UsageLimits> = reports.iter().map(|r| parse(&r["limits"])).collect();
    for case in list(&g, "newer") {
        let [i, j, winner] = [0, 1, 2].map(|k| case[k].as_u64().unwrap() as usize);
        let newer = newer_limits(Some(&parsed[i]), Some(&parsed[j])).unwrap();
        assert!(std::ptr::eq(newer, &parsed[winner]), "{case}");
    }
}

#[test]
fn stored_limits_are_read_alike() {
    let g = golden();
    for case in list(&g, "readLimits") {
        assert_eq!(read_usage_limits(&case[0]), parse::<Option<UsageLimits>>(&case[1]), "{case}");
    }
}
