//! The top bar's lecture picker (es_core::picker), the cases of web/tests/lecture-picker.test.ts.

use es_core::layout::normalize_layout;
use es_core::picker::{MAX_RECENT_DOCS, PickerModel, highlight_parts, push_recent, recent_lectures, title_has_number};
use es_core::types::{Course, CourseGroup, DocMeta, LayoutItem, LibraryLayout};

const AT: &str = "2026-10-01T00:00:00.000Z";

fn doc(id: &str, title: &str) -> DocMeta {
    DocMeta {
        id: id.into(),
        title: title.into(),
        file_name: format!("{id}.pdf"),
        page_count: 10,
        aspect_ratio: 16. / 9.,
        status: "ready".into(),
        progress: 10,
        error: None,
        created_at: AT.into(),
        course_id: None,
        digest_status: "none".into(),
        deck_rev: None,
        last_change: None,
    }
}

fn course(id: &str, title: &str, doc_ids: &[&str]) -> Course {
    Course { id: id.into(), title: title.into(), created_at: AT.into(), doc_ids: doc_ids.iter().map(|s| s.to_string()).collect(), units: vec![] }
}

fn docs() -> Vec<DocMeta> {
    vec![
        doc("db1", "POSTECH_DBLAB_Introduction"),
        doc("db2", "Relational Model"),
        doc("os1", "01-Introduction"),
        doc("p5", "L5-Parsing-1"),
        doc("p6", "L6-Parsing-2"),
        doc("loose", "그냥 PDF"),
    ]
}

fn courses() -> Vec<Course> {
    vec![course("c-os", "운영체제", &["os1"]), course("c-db", "데이터베이스", &["db1", "db2"]), course("c-cc", "컴파일러", &["p5", "p6"])]
}

/// The app normalizes the layout before the pickers see it (every course placed, creation order for the unplaced).
fn flat(courses: &[Course]) -> LibraryLayout {
    normalize_layout(None, courses)
}

fn model() -> PickerModel {
    let courses = courses();
    PickerModel::new(&docs(), &courses, &flat(&courses))
}

fn ids(m: &[es_core::picker::LectureMatch]) -> Vec<String> {
    m.iter().map(|h| h.doc.id.clone()).collect()
}

#[test]
fn courses_in_library_order_then_the_lectures_in_no_course() {
    let model = model();
    let shown: Vec<(String, Vec<String>)> =
        model.courses.iter().map(|c| (c.label.clone(), c.lectures.iter().map(|d| d.id.clone()).collect())).collect();
    let want = [("운영체제", vec!["os1"]), ("데이터베이스", vec!["db1", "db2"]), ("컴파일러", vec!["p5", "p6"])];
    assert_eq!(shown, want.map(|(l, d)| (l.to_string(), d.into_iter().map(String::from).collect::<Vec<_>>())));
    assert_eq!(model.uncategorized.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["loose"]);
    assert_eq!(model.place_of("db2").map(|(_, i)| i), Some(2));
    assert!(model.place_of("loose").is_none());
}

#[test]
fn a_lecture_listed_by_two_courses_shows_under_the_first_created_and_a_missing_one_is_skipped() {
    let two = vec![course("a", "A", &["db1", "gone"]), course("b", "B", &["db1", "db2"])];
    let model = PickerModel::new(&docs(), &two, &flat(&two));
    let lectures: Vec<Vec<&str>> = model.courses.iter().map(|c| c.lectures.iter().map(|d| d.id.as_str()).collect()).collect();
    assert_eq!(lectures, [vec!["db1"], vec!["db2"]]);
}

#[test]
fn neighbours_the_place_in_the_course_and_the_lectures_around_it() {
    let model = model();
    let first = model.neighbours("db1").unwrap();
    assert_eq!((first.index, first.total, first.prev.map(|d| d.id.as_str()), first.next.map(|d| d.id.as_str())), (1, 2, None, Some("db2")));
    let last = model.neighbours("db2").unwrap();
    assert_eq!((last.prev.map(|d| d.id.as_str()), last.next.map(|d| d.id.as_str())), (Some("db1"), None));
    assert!(model.neighbours("loose").is_none());
}

#[test]
fn search_every_word_in_the_title_or_the_course_title_first_ranges_mark_the_title() {
    let model = model();
    assert_eq!(ids(&model.search("PARS")), ["p5", "p6"]);
    // The course name alone finds its lectures (no range in their titles).
    let by_course: Vec<(String, usize)> = model.search("데이터").iter().map(|h| (h.doc.id.clone(), h.ranges.len())).collect();
    assert_eq!(by_course, [("db1".to_string(), 0), ("db2".to_string(), 0)]);
    // Two words: one in the course, one in the title.
    assert_eq!(ids(&model.search("컴파일 2")), ["p6"]);
    // Library order among equals; a title that starts with the query comes first.
    assert_eq!(ids(&model.search("intro")), ["os1", "db1"]);
    assert_eq!(ids(&model.search("postech intro")), ["db1"]);
    assert_eq!(ids(&model.search("0")), ["os1"]);
    assert_eq!(ids(&model.search("l"))[..2], ["p5", "p6"]);
    assert!(model.search("   ").is_empty());
    assert!(model.search("zzz").is_empty());
    let hits = model.search("parsing 1");
    let p5 = &hits[0];
    let parts = highlight_parts(&p5.doc.title, &p5.ranges);
    let want = [("L5-", false), ("Parsing", true), ("-", false), ("1", true)];
    assert_eq!(parts, want.map(|(t, h)| (t.to_string(), h)));
}

#[test]
fn a_grouped_course_is_labelled_group_then_course_and_searched_by_it() {
    let courses = courses();
    let layout = LibraryLayout {
        groups: vec![CourseGroup {
            id: "g1".into(),
            title: "2학기".into(),
            created_at: AT.into(),
            items: vec![LayoutItem::Course("c-db".into()), LayoutItem::Course("c-cc".into())],
        }],
        order: vec![LayoutItem::Group("g1".into()), LayoutItem::Course("c-os".into())],
    };
    let layout = normalize_layout(Some(&layout), &courses);
    let model = PickerModel::new(&docs(), &courses, &layout);
    assert_eq!(model.courses.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["2학기 › 데이터베이스", "2학기 › 컴파일러", "운영체제"]);
    assert_eq!(ids(&model.search("2학기")), ["db1", "db2", "p5", "p6"]);
}

#[test]
fn titles_that_carry_their_own_number_get_no_course_number() {
    for t in ["01-Introduction", "L5-Parsing-1", "1. Intro", "12 Graphs", "Week3"] {
        assert_eq!(title_has_number(t), t != "Week3", "{t}");
    }
    for t in ["POSTECH_DBLAB_Introduction", "Relational Model", "그냥 PDF"] {
        assert!(!title_has_number(t), "{t}");
    }
}

#[test]
fn recent_newest_first_once_capped_only_lectures_that_still_exist() {
    let mut recent: Vec<String> = Vec::new();
    for id in ["a", "b", "a", "c"] {
        recent = push_recent(&recent, id);
    }
    assert_eq!(recent, ["c", "a", "b"]);
    for i in 0..20 {
        recent = push_recent(&recent, &format!("x{i}"));
    }
    assert_eq!(recent.len(), MAX_RECENT_DOCS);
    let docs = docs();
    let wanted: Vec<String> = ["gone", "db2", "os1", "p5"].map(String::from).to_vec();
    assert_eq!(recent_lectures(&wanted, &docs, 2).iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["db2", "os1"]);
}

#[test]
fn a_decomposed_hangul_title_is_found_by_composed_words() {
    // Titles made from macOS file names can come decomposed (NFD); the search folds both sides.
    let nfd = "운영체제".chars().flat_map(unicode_decompose).collect::<String>();
    let docs = vec![doc("d", &format!("{nfd} 1강"))];
    let model = PickerModel::new(&docs, &[], &LibraryLayout::default());
    assert_eq!(ids(&model.search("운영")), ["d"]);
}

/// A Hangul syllable as its conjoining jamo (Unicode 3.12), without a dependency in the test.
fn unicode_decompose(c: char) -> Vec<char> {
    let s = c as u32;
    if !(0xac00..=0xd7a3).contains(&s) {
        return vec![c];
    }
    let i = s - 0xac00;
    let (l, v, t) = (0x1100 + i / 588, 0x1161 + (i % 588) / 28, i % 28);
    let mut out = vec![char::from_u32(l).unwrap(), char::from_u32(v).unwrap()];
    if t > 0 {
        out.push(char::from_u32(0x11a7 + t).unwrap());
    }
    out
}
