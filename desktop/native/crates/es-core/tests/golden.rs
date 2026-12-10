//! The port of the web client's library logic gives the TypeScript's own answers (tests/golden/library.json, written by
//! scripts/native-golden.ts over a grid of inputs; the text forms here are the script's).

use es_core::layout::*;
use es_core::revision::layout_revision;
use es_core::types::{Course, CourseGroup, CourseUnit, LayoutItem, LibraryLayout};
use es_core::units::{loose_doc_ids, normalize_units, units_by_membership};
use serde_json::Value;

const GOLDEN: &str = include_str!("golden/library.json");

fn item_text(item: Option<&LayoutItem>) -> String {
    match item {
        None => "-".into(),
        Some(LayoutItem::Group(id)) => format!("g:{id}"),
        Some(LayoutItem::Course(id)) => format!("c:{id}"),
    }
}

fn parse_item(text: &str) -> Option<LayoutItem> {
    match text {
        "-" => None,
        t if t.starts_with("g:") => Some(LayoutItem::Group(t[2..].into())),
        t => Some(LayoutItem::Course(t[2..].into())),
    }
}

fn layout_text(layout: &LibraryLayout) -> String {
    let order: Vec<String> = layout.order.iter().map(|i| item_text(Some(i))).collect();
    let groups: Vec<String> = layout
        .groups
        .iter()
        .map(|g| format!("{}[{}]={}", g.id, g.title, g.items.iter().map(|i| item_text(Some(i))).collect::<Vec<_>>().join(",")))
        .collect();
    format!("{} / {}", order.join(","), groups.join("; "))
}

fn units_text(units: &[CourseUnit]) -> String {
    units.iter().map(|u| format!("{}[{}]:{}", u.id, u.title, u.doc_ids.join(","))).collect::<Vec<_>>().join(";")
}

fn courses_text(courses: &[Course]) -> String {
    courses
        .iter()
        .map(|c| {
            let mut parts = vec![format!("{}={}", c.id, c.doc_ids.join(","))];
            parts.extend(c.units.iter().map(|u| format!("{}[{}]:{}", u.id, u.title, u.doc_ids.join(","))));
            parts.join(";")
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn rows_text(rows: &[LayoutRow]) -> String {
    rows.iter()
        .map(|row| match row {
            LayoutRow::Course { course, .. } => format!("c:{}", course.id),
            LayoutRow::Group { group, children, .. } => format!("g:{}({})", group.id, rows_text(children)),
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("not a string: {v}"))
}

fn opt(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| s(x).to_string()).collect()
}

#[test]
fn library_logic_matches_the_typescript() {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let courses: Vec<Course> = serde_json::from_value(golden["courses"].clone()).unwrap();
    let mut checked = 0usize;
    let mut check = |what: &str, got: String, want: &str| {
        assert_eq!(got, want, "{what}");
        checked += 1;
    };

    for case in golden["layouts"].as_array().unwrap() {
        let raw: Option<LibraryLayout> = serde_json::from_value(case["raw"].clone()).unwrap();
        let layout = normalize_layout(raw.as_ref(), &courses);
        let name = format!("layout {}", s(&case["normalized"]));
        check(&format!("normalize {:?}", raw.as_ref().map(layout_text)), layout_text(&layout), s(&case["normalized"]));
        check(&format!("{name}: revision"), layout_revision(&layout), s(&case["revision"]));
        if let Some(raw) = &raw {
            check(&format!("{name}: same"), same_layout(&layout, raw).to_string(), &case["sameAsRaw"].to_string());
        }
        check(&format!("{name}: rows"), rows_text(&layout_rows(&layout, &courses)), s(&case["rows"]));
        let entries: Vec<String> = layout_entries(&layout, &courses)
            .iter()
            .map(|e| format!("{}@{}={}", e.course.id, e.group().map(|g| g.id.as_str()).unwrap_or("-"), e.label()))
            .collect();
        check(&format!("{name}: entries"), entries.join("\n"), &strings(&case["entries"]).join("\n"));
        check(&format!("{name}: collapse keys"), all_collapse_keys(&layout, &courses).join(","), &strings(&case["collapseKeys"]).join(","));

        for it in case["items"].as_array().unwrap() {
            let item = parse_item(s(&it["item"])).unwrap();
            let what = format!("{name}: {}", s(&it["item"]));
            let parent = match parent_of(&layout, &item) {
                Parent::Nowhere => "?".to_string(),
                Parent::Top => "-".to_string(),
                Parent::Group(id) => id,
            };
            check(&format!("{what} parent"), parent, s(&it["parent"]));
            let path: Vec<String> = group_path(&layout, &item).iter().map(|g| g.id.clone()).collect();
            check(&format!("{what} path"), path.join(","), &strings(&it["path"]).join(","));
            check(&format!("{what} neighbour"), item_text(neighbour_after_delete(&layout, &item).as_ref()), s(&it["neighbour"]));
            if let LayoutItem::Group(id) = &item {
                check(&format!("{what} inside"), courses_inside(&layout, id).join(","), &strings(&it["inside"]).join(","));
            }
        }
        for w in case["within"].as_array().unwrap() {
            let text = s(w);
            let (pair, want) = text.split_once('=').unwrap();
            let (a, b) = pair.split_once('<').unwrap();
            check(&format!("{name}: within {pair}"), is_within(&layout, a, b).to_string(), want);
        }
        for m in case["courseMoves"].as_array().unwrap() {
            let mv = CourseMove { course_id: s(&m["courseId"]).into(), group_id: opt(&m["groupId"]), before: parse_item(s(&m["before"])) };
            check(&format!("{name}: {mv:?}"), layout_text(&apply_course_move(&layout, &mv)), s(&m["out"]));
        }
        for m in case["groupMoves"].as_array().unwrap() {
            let mv = GroupMove { group_id: s(&m["groupId"]).into(), parent_id: opt(&m["parentId"]), before: parse_item(s(&m["before"])) };
            check(&format!("{name}: {mv:?}"), layout_text(&apply_group_move(&layout, &mv)), s(&m["out"]));
        }
        for a in case["added"].as_array().unwrap() {
            let parent = opt(&a["groupId"]);
            check(&format!("{name}: add to {parent:?}"), layout_text(&with_course_added(&layout, "cn", parent.as_deref())), s(&a["out"]));
        }
        for a in case["appended"].as_array().unwrap() {
            let parent = opt(&a["parentId"]);
            let group = CourseGroup {
                id: "gn".into(),
                title: "그룹 gn".into(),
                created_at: "2026-01-01T00:00:00.000Z".into(),
                items: vec![LayoutItem::Course("c1".into()), LayoutItem::Course("c3".into())],
            };
            check(&format!("{name}: append in {parent:?}"), layout_text(&with_group_appended(&layout, &group, parent.as_deref())), s(&a["out"]));
        }
        for w in case["withoutGroup"].as_array().unwrap() {
            let id = s(&w["groupId"]);
            check(&format!("{name}: without {id}"), layout_text(&without_group(&layout, id)), s(&w["out"]));
        }
        for w in case["withoutCourses"].as_array().unwrap() {
            let ids = strings(&w["ids"]);
            check(&format!("{name}: without {ids:?}"), layout_text(&without_courses(&layout, &ids)), s(&w["out"]));
        }
        for t in case["titled"].as_array().unwrap() {
            let id = s(&t["groupId"]);
            check(&format!("{name}: title {id}"), layout_text(&with_group_title(&layout, id, "새 이름")), s(&t["out"]));
        }
    }

    for m in golden["lectures"].as_array().unwrap() {
        let unit = match &m["unitId"] {
            Value::Null => UnitTarget::Loose,
            Value::String(u) if u == "?" => UnitTarget::Auto,
            Value::String(u) => UnitTarget::Unit(u.clone()),
            other => panic!("unitId {other}"),
        };
        let mv = LectureMove { doc_id: s(&m["docId"]).into(), course_id: opt(&m["courseId"]), before_doc_id: opt(&m["beforeDocId"]), unit };
        let what = format!("{mv:?}");
        check(&format!("{what}: courses"), courses_text(&apply_lecture_move(&courses, &mv)), s(&m["out"]));
        let patch = lecture_move_patch(&courses, &mv).map(|p| format!("{}={};{}", p.course_id, p.doc_ids.join(","), units_text(&p.units)));
        check(&format!("{what}: patch"), format!("{patch:?}"), &format!("{:?}", opt(&m["patch"])));
        if let Some(target) = mv.course_id.as_ref().and_then(|id| courses.iter().find(|c| &c.id == id)) {
            check(&format!("{what}: target unit"), format!("{:?}", target_unit_id(target, &mv)), &format!("{:?}", opt(&m["target"])));
        }
    }

    for c in golden["units"]["changes"].as_array().unwrap() {
        let course = courses.iter().find(|x| x.id == s(&c["courseId"])).unwrap();
        let ch = &c["change"];
        let unit_id = s(&ch["unitId"]).to_string();
        let change = match s(&ch["kind"]) {
            "create" => UnitChange::Create { unit_id, title: s(&ch["title"]).into() },
            "rename" => UnitChange::Rename { unit_id, title: s(&ch["title"]).into() },
            _ => UnitChange::Delete { unit_id },
        };
        check(&format!("{}: {change:?}", course.id), courses_text(&[apply_unit_change(course, &change)]), s(&c["out"]));
    }
    for m in golden["units"]["moves"].as_array().unwrap() {
        let mv = UnitMove { course_id: s(&m["courseId"]).into(), unit_id: s(&m["unitId"]).into(), before_unit_id: opt(&m["beforeUnitId"]) };
        check(&format!("{mv:?}"), courses_text(&apply_unit_move(&courses, &mv)), s(&m["out"]));
    }
    for l in golden["units"]["loose"].as_array().unwrap() {
        let course = courses.iter().find(|x| x.id == s(&l["courseId"])).unwrap();
        check(&format!("loose {}", course.id), loose_doc_ids(&course.doc_ids, &course.units).join(","), &strings(&l["out"]).join(","));
    }

    for c in golden["shapes"].as_array().unwrap() {
        let doc_ids = strings(&c["docIds"]);
        let units: Vec<CourseUnit> = serde_json::from_value(c["units"].clone()).unwrap();
        let n = normalize_units(&doc_ids, &units);
        check(&format!("normalize {doc_ids:?} {units:?}"), format!("{};{}", n.doc_ids.join(","), units_text(&n.units)), s(&c["normalized"]));
        let m = units_by_membership(&doc_ids, &units);
        check(&format!("by membership {doc_ids:?} {units:?}"), format!("{};{}", m.doc_ids.join(","), units_text(&m.units)), s(&c["byMembership"]));
    }

    for r in golden["revisions"].as_array().unwrap() {
        let layout: LibraryLayout = serde_json::from_value(r["layout"].clone()).unwrap();
        check(&format!("revision of {}", layout_text(&layout)), layout_revision(&layout), s(&r["out"]));
    }

    assert!(checked > 2500, "only {checked} answers checked");
    eprintln!("{checked} answers match the TypeScript");
}

#[test]
fn new_unit_ids_are_fresh_and_well_formed() {
    let course = Course {
        id: "c".into(),
        title: "c".into(),
        created_at: String::new(),
        doc_ids: vec![],
        units: vec![CourseUnit { id: "u00000000".into(), title: "x".into(), doc_ids: vec![] }],
    };
    let mut draws = [0u64, 0, 36u64.pow(8) + 35].into_iter();
    // The first two draws give the unit that exists; the third wraps around to "u0000000z".
    assert_eq!(new_unit_id(&course, || draws.next().unwrap()), "u0000000z");
}
