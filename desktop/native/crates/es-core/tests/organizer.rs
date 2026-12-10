//! The organizer queue (src/organizer.rs) against a small in-memory server with the §12/§18 routes and their 409
//! preconditions — the cases of web/tests/organizer.test.ts, with the same request lines.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use es_core::layout::{CourseMove, GroupMove, LectureMove, UnitMove, UnitTarget, normalize_layout};
use es_core::organizer::{Done, Failure, FailKind, Gone, Move, Op, Organizer, OrganizerApi, run};
use es_core::revision::layout_revision;
use es_core::types::*;
use es_core::units::{normalize_units, same_units, units_by_membership};

#[derive(Debug)]
struct ApiErr {
    status: u16,
    message: String,
}

impl std::fmt::Display for ApiErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn conflict() -> ApiErr {
    ApiErr { status: 409, message: "changed elsewhere".into() }
}

fn course(id: &str, title: &str, day: u32, docs: &str) -> Course {
    Course {
        id: id.into(),
        title: title.into(),
        created_at: format!("2026-09-0{day}T00:00:00Z"),
        doc_ids: docs.chars().map(String::from).collect(),
        units: vec![],
    }
}

fn c(id: &str) -> LayoutItem {
    LayoutItem::Course(id.into())
}

fn g(id: &str) -> LayoutItem {
    LayoutItem::Group(id.into())
}

/// The errors the next calls of a route will fail with.
type Failing = HashMap<&'static str, VecDeque<fn() -> ApiErr>>;

#[derive(Default)]
struct Server {
    courses: RefCell<Vec<Course>>,
    layout: RefCell<LibraryLayout>,
    layout_missing: RefCell<bool>,
    calls: RefCell<Vec<String>>,
    failing: RefCell<Failing>,
    seq: RefCell<u32>,
}

impl Server {
    fn new() -> Self {
        let s = Server::default();
        *s.courses.borrow_mut() = vec![course("c1", "Compiler", 1, "abc"), course("c2", "OS", 2, "de"), course("c3", "DB", 3, "")];
        *s.layout.borrow_mut() = LibraryLayout {
            groups: vec![CourseGroup { id: "g1".into(), title: "2026-2학기".into(), created_at: "2026-09-04T00:00:00Z".into(), items: vec![c("c2"), c("c3")] }],
            order: vec![c("c1"), g("g1")],
        };
        s
    }

    fn enter(&self, name: &'static str, line: String) -> Result<(), ApiErr> {
        self.calls.borrow_mut().push(line);
        match self.failing.borrow_mut().get_mut(name).and_then(VecDeque::pop_front) {
            Some(error) => Err(error()),
            None => Ok(()),
        }
    }

    /// The next `times` calls of `name` fail, with an error or with 409.
    fn fail(&self, name: &'static str, conflicting: bool, times: usize) {
        let mut failing = self.failing.borrow_mut();
        let queue = failing.entry(name).or_default();
        for _ in 0..times {
            queue.push_back(if conflicting {
                conflict
            } else {
                match name {
                    "putLayout" => || ApiErr { status: 500, message: "putLayout refused".into() },
                    "deleteCourse" => || ApiErr { status: 500, message: "deleteCourse refused".into() },
                    _ => || ApiErr { status: 500, message: "refused".into() },
                }
            });
        }
    }

    fn calls_after(&self, n: usize) -> Vec<String> {
        self.calls.borrow()[n..].to_vec()
    }

    fn count(&self, prefix: &str) -> usize {
        self.calls.borrow().iter().filter(|c| c.starts_with(prefix)).count()
    }
}

fn ids(items: &[LayoutItem]) -> String {
    items.iter().map(LayoutItem::id).collect::<Vec<_>>().join(",")
}

impl OrganizerApi for Server {
    type Error = ApiErr;

    fn is_conflict(error: &ApiErr) -> bool {
        error.status == 409
    }

    fn list_courses(&self) -> Result<Vec<Course>, ApiErr> {
        self.enter("listCourses", "GET /api/courses".into())?;
        Ok(self.courses.borrow().clone())
    }

    fn get_layout(&self) -> Result<LibraryLayout, ApiErr> {
        self.enter("getLayout", "GET /api/layout".into())?;
        if *self.layout_missing.borrow() {
            return Err(ApiErr { status: 404, message: "API 경로를 찾을 수 없습니다".into() });
        }
        Ok(self.layout.borrow().clone())
    }

    fn create_course(&self, body: &CreateCourseRequest) -> Result<Course, ApiErr> {
        self.enter("createCourse", format!("POST /api/courses {}", serde_json::to_string(body).unwrap()))?;
        let n = {
            let mut seq = self.seq.borrow_mut();
            *seq += 1;
            *seq
        };
        let course = Course { id: format!("n{n}"), title: body.title.clone(), created_at: format!("2026-09-1{n}T00:00:00Z"), doc_ids: vec![], units: vec![] };
        self.courses.borrow_mut().push(course.clone());
        let mut layout = self.layout.borrow_mut();
        match &body.group_id {
            Some(gid) => {
                if let Some(group) = layout.groups.iter_mut().find(|x| &x.id == gid) {
                    group.items.push(c(&course.id));
                }
            }
            None => layout.order.push(c(&course.id)),
        }
        Ok(course)
    }

    fn update_course(&self, course_id: &str, body: &UpdateCourseRequest) -> Result<Course, ApiErr> {
        // Units only in the line when there are some (as the web test logs them).
        let shown = UpdateCourseRequest {
            base_doc_ids: None,
            base_units: None,
            units: body.units.clone().filter(|u| !u.is_empty()),
            ..body.clone()
        };
        self.enter("updateCourse", format!("PATCH {course_id} {}", serde_json::to_string(&shown).unwrap()))?;
        let mut courses = self.courses.borrow_mut();
        if let Some(current) = courses.iter().find(|x| x.id == course_id)
            && (body.base_doc_ids.as_ref().is_some_and(|b| b != &current.doc_ids)
                || body.base_units.as_ref().is_some_and(|b| !same_units(&current.units, b)))
        {
            self.calls.borrow_mut().push("→ 409".into());
            return Err(conflict());
        }
        let next: Vec<Course> = courses
            .iter()
            .map(|x| {
                if x.id == course_id {
                    let list = body.doc_ids.clone().unwrap_or_else(|| x.doc_ids.clone());
                    let shape = match &body.units {
                        Some(units) => normalize_units(&list, units),
                        None => units_by_membership(&list, &x.units),
                    };
                    Course { title: body.title.clone().unwrap_or_else(|| x.title.clone()), doc_ids: shape.doc_ids, units: shape.units, ..x.clone() }
                } else if let Some(moving) = &body.doc_ids {
                    let kept: Vec<String> = x.doc_ids.iter().filter(|d| !moving.contains(d)).cloned().collect();
                    let shape = units_by_membership(&kept, &x.units);
                    Course { doc_ids: shape.doc_ids, units: shape.units, ..x.clone() }
                } else {
                    x.clone()
                }
            })
            .collect();
        *courses = next;
        Ok(courses.iter().find(|x| x.id == course_id).unwrap().clone())
    }

    fn delete_course(&self, course_id: &str) -> Result<(), ApiErr> {
        self.enter("deleteCourse", format!("DELETE {course_id}"))?;
        self.courses.borrow_mut().retain(|x| x.id != course_id);
        Ok(())
    }

    fn put_layout(&self, body: &PutLayoutRequest) -> Result<LibraryLayout, ApiErr> {
        let groups: Vec<String> = body.groups.iter().map(|x| format!("{}:{}", x.id, ids(&x.items))).collect();
        self.enter("putLayout", format!("PUT {} | {}", ids(&body.order), groups.join(" ")))?;
        let current = normalize_layout(Some(&self.layout.borrow()), &self.courses.borrow());
        if body.base_revision.as_ref().is_some_and(|r| r != &layout_revision(&current)) {
            self.calls.borrow_mut().push("→ 409".into());
            return Err(conflict());
        }
        let mut layout = self.layout.borrow_mut();
        if body.groups.iter().any(|x| !layout.groups.iter().any(|y| y.id == x.id)) {
            return Err(ApiErr { status: 400, message: "알 수 없는 그룹".into() });
        }
        *layout = LibraryLayout {
            groups: body
                .groups
                .iter()
                .map(|x| CourseGroup { items: x.items.clone(), ..layout.groups.iter().find(|y| y.id == x.id).unwrap().clone() })
                .collect(),
            order: body.order.clone(),
        };
        Ok(layout.clone())
    }

    fn create_group(&self, body: &CreateGroupRequest) -> Result<CourseGroup, ApiErr> {
        self.enter("createGroup", format!("POST /api/groups {}", serde_json::to_string(body).unwrap()))?;
        let n = {
            let mut seq = self.seq.borrow_mut();
            *seq += 1;
            *seq
        };
        let moving = body.course_ids.clone().unwrap_or_default();
        let group = CourseGroup { id: format!("grp{n}"), title: body.title.clone(), created_at: String::new(), items: moving.iter().map(|id| c(id)).collect() };
        let keep = |i: &LayoutItem| !matches!(i, LayoutItem::Course(id) if moving.contains(id));
        let me = g(&group.id);
        let mut layout = self.layout.borrow_mut();
        let mut groups: Vec<CourseGroup> = layout
            .groups
            .iter()
            .map(|x| {
                let mut items: Vec<LayoutItem> = x.items.iter().filter(|i| keep(i)).cloned().collect();
                if Some(&x.id) == body.parent_id.as_ref() {
                    items.push(me.clone());
                }
                CourseGroup { items, ..x.clone() }
            })
            .collect();
        groups.push(group.clone());
        let mut order: Vec<LayoutItem> = layout.order.iter().filter(|i| keep(i)).cloned().collect();
        if body.parent_id.is_none() {
            order.push(me);
        }
        *layout = LibraryLayout { groups, order };
        Ok(group)
    }

    fn update_group(&self, group_id: &str, body: &UpdateGroupRequest) -> Result<CourseGroup, ApiErr> {
        self.enter("updateGroup", format!("PATCH group {group_id} {}", body.title))?;
        let mut layout = self.layout.borrow_mut();
        let group = layout.groups.iter_mut().find(|x| x.id == group_id).unwrap();
        group.title = body.title.clone();
        Ok(group.clone())
    }

    fn delete_group(&self, group_id: &str) -> Result<(), ApiErr> {
        self.enter("deleteGroup", format!("DELETE group {group_id}"))?;
        let mut layout = self.layout.borrow_mut();
        let held = layout.groups.iter().find(|x| x.id == group_id).map(|x| x.items.clone()).unwrap_or_default();
        let replace = |items: &[LayoutItem]| -> Vec<LayoutItem> {
            items.iter().flat_map(|i| if *i == g(group_id) { held.clone() } else { vec![i.clone()] }).collect()
        };
        let next = LibraryLayout {
            groups: layout.groups.iter().filter(|x| x.id != group_id).map(|x| CourseGroup { items: replace(&x.items), ..x.clone() }).collect(),
            order: replace(&layout.order),
        };
        *layout = normalize_layout(Some(&next), &self.courses.borrow());
        Ok(())
    }
}

/// The organizer with the server, and the messages the app would show ("<what failed>: <why>").
struct Setup {
    server: Server,
    org: Organizer,
    errors: Vec<String>,
}

fn failed_text(kind: FailKind) -> &'static str {
    match kind {
        FailKind::MoveCourse => "과목을 옮기지 못해 원래대로 되돌렸어요",
        FailKind::MoveLecture => "강의를 옮기지 못해 원래대로 되돌렸어요",
        FailKind::DeleteCourse => "과목을 삭제하지 못했어요",
        other => panic!("no text for {other:?} in these tests"),
    }
}

impl Setup {
    fn new() -> Self {
        Setup { server: Server::new(), org: Organizer::default(), errors: vec![] }
    }

    fn drain(&mut self) {
        let errors = &mut self.errors;
        self.org.drain(&self.server, |op, failure| {
            let why = match failure {
                Failure::Api(e) if e.status == 409 => "다른 탭이나 기기에서 먼저 바뀌었어요. 새로 불러왔으니 다시 해 주세요".to_string(),
                Failure::Api(e) => e.to_string(),
                Failure::Gone(Gone::TargetGroup) => "옮길 그룹이 다른 곳에서 삭제됐어요".to_string(),
                Failure::Gone(other) => format!("{other:?}"),
            };
            errors.push(format!("{}: {why}", failed_text(op.fail_kind())));
        });
    }

    fn refresh(&mut self) {
        self.org.enqueue(Op::Refresh);
        self.drain();
    }

    /// Queues a change and runs the queue: whether it went through (false: rolled back).
    fn apply(&mut self, op: Op) -> bool {
        let before = self.errors.len();
        self.org.enqueue(op);
        self.drain();
        self.errors.len() == before
    }

    fn docs_of(&self) -> String {
        let courses = self.org.snapshot().courses.unwrap_or_default();
        courses.iter().map(|x| format!("{}:{}", x.id, x.doc_ids.concat())).collect::<Vec<_>>().join(" ")
    }

    fn order_of(&self) -> String {
        let layout = self.org.snapshot().layout;
        layout
            .order
            .iter()
            .map(|i| match i {
                LayoutItem::Course(id) => id.clone(),
                LayoutItem::Group(id) => format!("{id}[{}]", ids(&layout.groups.iter().find(|x| &x.id == id).unwrap().items)),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn units_of(&self, course_id: &str) -> String {
        let courses = self.org.snapshot().courses.unwrap_or_default();
        let course = courses.iter().find(|x| x.id == course_id).unwrap();
        course.units.iter().map(|u| format!("{}[{}]", u.title, u.doc_ids.concat())).collect::<Vec<_>>().join(" ")
    }
}

fn lecture(doc: &str, course: Option<&str>, before: Option<&str>) -> Op {
    Op::Move(Move::Lecture(LectureMove { doc_id: doc.into(), course_id: course.map(Into::into), before_doc_id: before.map(Into::into), unit: UnitTarget::Auto }))
}

fn course_move(id: &str, group: Option<&str>, before: Option<LayoutItem>) -> Op {
    Op::Move(Move::Course(CourseMove { course_id: id.into(), group_id: group.map(Into::into), before }))
}

fn group_move(id: &str, parent: Option<&str>, before: Option<LayoutItem>) -> Op {
    Op::Move(Move::Group(GroupMove { group_id: id.into(), parent_id: parent.map(Into::into), before }))
}

#[test]
fn loads_courses_and_the_layout() {
    let mut s = Setup::new();
    assert_eq!(s.org.snapshot().courses, None);
    s.refresh();
    assert_eq!(s.org.snapshot().courses.unwrap().len(), 3);
    assert_eq!(s.order_of(), "c1 g1[c2,c3]");
    assert_eq!(s.org.snapshot().pending, 0);
}

#[test]
fn a_move_shows_at_once_and_a_second_one_is_sent_from_the_confirmed_state() {
    let mut s = Setup::new();
    s.refresh();
    s.org.enqueue(lecture("a", Some("c2"), None));
    assert_eq!(s.docs_of(), "c1:bc c2:dea c3:");
    s.org.enqueue(lecture("d", Some("c1"), Some("b")));
    assert_eq!(s.docs_of(), "c1:dbc c2:ea c3:");
    assert_eq!(s.org.snapshot().pending, 2);

    let job = s.org.next_job().unwrap();
    assert!(s.org.next_job().is_none(), "one at a time");
    let mut confirmed = job.confirmed;
    run(&mut confirmed, &job.op, &s.server).unwrap();
    assert_eq!(s.server.calls_after(2), ["PATCH c2 {\"docIds\":[\"d\",\"e\",\"a\"]}"]);
    s.org.finish(job.id, confirmed, false);
    s.drain();
    assert_eq!(s.server.calls_after(2), ["PATCH c2 {\"docIds\":[\"d\",\"e\",\"a\"]}", "PATCH c1 {\"docIds\":[\"d\",\"b\",\"c\"]}"]);
    assert_eq!(s.docs_of(), "c1:dbc c2:ea c3:");
    assert_eq!(s.org.snapshot().pending, 0);
}

#[test]
fn a_refused_change_is_rolled_back_and_the_ones_behind_it_go_through() {
    let mut s = Setup::new();
    s.refresh();
    s.server.fail("putLayout", false, 1);
    s.org.enqueue(course_move("c1", Some("g1"), None));
    s.org.enqueue(lecture("a", Some("c3"), None));
    assert_eq!(s.order_of(), "g1[c2,c3,c1]");
    assert_eq!(s.docs_of(), "c1:bc c2:de c3:a");
    s.drain();
    assert_eq!(s.order_of(), "c1 g1[c2,c3]");
    assert_eq!(s.docs_of(), "c1:bc c2:de c3:a");
    assert_eq!(s.errors, ["과목을 옮기지 못해 원래대로 되돌렸어요: putLayout refused"]);
    // …and the lists were loaded again after the failure.
    assert_eq!(s.server.count("GET /api/courses"), 2);
}

#[test]
fn moving_a_course_sends_the_whole_arrangement_and_nothing_when_nothing_changes() {
    let mut s = Setup::new();
    s.refresh();
    let before = s.server.calls.borrow().len();
    assert_eq!(s.org.enqueue(course_move("c1", None, Some(g("g1")))), None, "already there");
    assert_eq!(s.org.enqueue(lecture("b", Some("c1"), Some("c"))), None, "already there");
    assert_eq!(s.server.calls.borrow().len(), before);
    assert!(s.apply(course_move("c3", None, Some(c("c1")))));
    assert_eq!(s.server.calls.borrow().last().unwrap(), "PUT c3,c1,g1 | g1:c2");
    assert_eq!(s.order_of(), "c3 c1 g1[c2]");
    assert!(s.apply(group_move("g1", None, Some(c("c3")))));
    assert_eq!(s.order_of(), "g1[c2] c3 c1");
}

#[test]
fn groups_create_rename_a_course_inside_delete() {
    let mut s = Setup::new();
    s.refresh();
    let id = s.org.enqueue(Op::CreateGroup { title: "3학년".into(), course_ids: vec!["c1".into()], parent_id: None }).unwrap();
    let job = s.org.next_job().unwrap();
    assert_eq!(job.id, id);
    let mut confirmed = job.confirmed;
    let Ok(Done::Group(group)) = run(&mut confirmed, &job.op, &s.server) else { panic!() };
    s.org.finish(job.id, confirmed, false);
    assert_eq!(s.order_of(), format!("g1[c2,c3] {}[c1]", group.id));
    assert!(s.apply(Op::RenameGroup { group_id: group.id.clone(), title: "4학년".into() }));
    assert_eq!(s.org.snapshot().layout.groups.iter().find(|x| x.id == group.id).unwrap().title, "4학년");
    assert!(s.apply(Op::CreateCourse { title: "Compiler 2".into(), group_id: Some(group.id.clone()) }));
    assert_eq!(s.order_of(), format!("g1[c2,c3] {}[c1,n2]", group.id));
    s.org.enqueue(Op::DeleteGroup { group_id: "g1".into() });
    assert_eq!(s.order_of(), format!("c2 c3 {}[c1,n2]", group.id), "shown at once");
    s.drain();
    assert_eq!(s.order_of(), format!("c2 c3 {}[c1,n2]", group.id));
}

#[test]
fn groups_inside_groups() {
    let mut s = Setup::new();
    s.refresh();
    assert!(s.apply(Op::CreateGroup { title: "전공".into(), course_ids: vec!["c1".into()], parent_id: Some("g1".into()) }));
    assert_eq!(s.server.calls.borrow().last().unwrap(), "POST /api/groups {\"title\":\"전공\",\"courseIds\":[\"c1\"],\"parentId\":\"g1\"}");
    assert_eq!(s.order_of(), "g1[c2,c3,grp1]");
    assert!(s.apply(group_move("grp1", None, Some(g("g1")))));
    assert_eq!(s.server.calls.borrow().last().unwrap(), "PUT grp1,g1 | grp1:c1 g1:c2,c3");
    assert_eq!(s.order_of(), "grp1[c1] g1[c2,c3]");
    assert!(s.apply(group_move("g1", Some("grp1"), None)));
    assert_eq!(s.order_of(), "grp1[c1,g1]");
    // Not into itself: nothing is sent.
    assert_eq!(s.org.enqueue(group_move("grp1", Some("g1"), None)), None);
    assert!(s.apply(Op::DeleteGroup { group_id: "grp1".into() }));
    assert_eq!(s.order_of(), "c1 g1[c2,c3]");
}

#[test]
fn deleting_a_course_and_a_failure_bringing_it_back() {
    let mut s = Setup::new();
    s.refresh();
    s.server.fail("deleteCourse", false, 1);
    s.org.enqueue(Op::DeleteCourse { course_id: "c2".into() });
    assert_eq!(s.order_of(), "c1 g1[c3]");
    s.drain();
    assert_eq!(s.order_of(), "c1 g1[c2,c3]");
    assert!(s.errors[0].starts_with("과목을 삭제하지 못했어요"));
    assert!(s.apply(Op::DeleteCourse { course_id: "c2".into() }));
    assert_eq!(s.docs_of(), "c1:abc c3:");
}

#[test]
fn a_server_without_the_layout_route() {
    let mut s = Setup::new();
    *s.server.layout_missing.borrow_mut() = true;
    s.refresh();
    assert_eq!(s.order_of(), "c1 c2 c3");
    assert!(s.org.snapshot().layout_error.unwrap().contains("찾을 수 없습니다"));
    assert_eq!(s.org.snapshot().courses_error, None);
}

#[test]
fn a_course_move_made_from_stale_data_is_made_again_on_top_of_the_server() {
    let mut s = Setup::new();
    s.refresh();
    // Another device puts c1 into g1; this one still shows c1 at the top level.
    {
        let mut layout = s.server.layout.borrow_mut();
        layout.groups[0].items = vec![c("c2"), c("c3"), c("c1")];
        layout.order = vec![g("g1")];
    }
    assert!(s.apply(course_move("c3", None, Some(g("g1")))));
    assert_eq!(s.server.calls_after(2), ["PUT c1,c3,g1 | g1:c2", "→ 409", "GET /api/courses", "GET /api/layout", "PUT c3,g1 | g1:c2,c1"]);
    assert_eq!(s.order_of(), "c3 g1[c2,c1]");
    assert!(s.errors.is_empty());
}

#[test]
fn a_lecture_reorder_made_from_a_stale_list_keeps_the_lecture_added_elsewhere() {
    let mut s = Setup::new();
    s.refresh();
    {
        let mut courses = s.server.courses.borrow_mut();
        courses[0].doc_ids.push("e".into());
        courses[1].doc_ids = vec!["d".into()];
    }
    assert!(s.apply(lecture("c", Some("c1"), Some("a"))));
    assert_eq!(
        s.server.calls_after(2),
        [
            "PATCH c1 {\"docIds\":[\"c\",\"a\",\"b\"]}",
            "→ 409",
            "GET /api/courses",
            "GET /api/layout",
            "PATCH c1 {\"docIds\":[\"c\",\"a\",\"b\",\"e\"]}"
        ]
    );
    assert_eq!(s.docs_of(), "c1:cabe c2:d c3:");
}

#[test]
fn a_move_into_a_group_deleted_elsewhere_is_rolled_back_with_a_clear_message() {
    let mut s = Setup::new();
    s.refresh();
    *s.server.layout.borrow_mut() = LibraryLayout { groups: vec![], order: vec![c("c1"), c("c2"), c("c3")] };
    assert_eq!(s.order_of(), "c1 g1[c2,c3]", "not known here yet");
    assert!(!s.apply(course_move("c1", Some("g1"), None)));
    assert_eq!(s.errors, ["과목을 옮기지 못해 원래대로 되돌렸어요: 옮길 그룹이 다른 곳에서 삭제됐어요"]);
    assert_eq!(s.order_of(), "c1 c2 c3");
    assert_eq!(s.server.count("PUT"), 1, "no second PUT into a group that is gone");
}

#[test]
fn a_move_that_conflicts_again_fails_without_endless_retries() {
    let mut s = Setup::new();
    s.refresh();
    s.server.fail("updateCourse", true, 2);
    assert!(!s.apply(lecture("a", Some("c3"), None)));
    assert_eq!(s.server.count("PATCH"), 2);
    assert_eq!(s.errors, ["강의를 옮기지 못해 원래대로 되돌렸어요: 다른 탭이나 기기에서 먼저 바뀌었어요. 새로 불러왔으니 다시 해 주세요"]);
    assert_eq!(s.docs_of(), "c1:abc c2:de c3:");
    // Renames are not retried.
    s.server.fail("updateGroup", true, 1);
    s.org.enqueue(Op::RenameGroup { group_id: "g1".into(), title: "x".into() });
    let mut failures = 0;
    s.org.drain(&s.server, |_, _| failures += 1);
    assert_eq!(failures, 1);
    assert_eq!(s.server.count("PATCH group"), 1);
}

#[test]
fn a_lecture_uploaded_into_a_course_shows_until_the_next_load() {
    let mut s = Setup::new();
    s.refresh();
    s.org.add_lecture_locally("c3", "x");
    s.org.add_lecture_locally("nope", "y");
    assert_eq!(s.docs_of(), "c1:abc c2:de c3:x");
}

#[test]
fn the_libraries_own_reload_waits_for_the_queue() {
    let mut s = Setup::new();
    s.refresh();
    s.org.enqueue(lecture("a", Some("c2"), None));
    s.org.loaded(Ok(vec![]), Ok(LibraryLayout::default()));
    assert_eq!(s.docs_of(), "c1:bc c2:dea c3:", "not taken while a change waits");
    s.drain();
    assert_eq!(s.docs_of(), "c1:bc c2:dea c3:");
    s.org.loaded(Ok(vec![course("c9", "X", 9, "z")]), Ok(LibraryLayout::default()));
    assert_eq!(s.docs_of(), "c9:z");
}

#[test]
fn units_create_rename_move_delete_each_one_patch_with_the_bases() {
    let mut s = Setup::new();
    s.refresh();
    let mut n = 0u64;
    let mut random = move || {
        n += 7_919;
        n
    };
    let (_, first) = s.org.create_unit("c1", "중간", &mut random).unwrap();
    assert!(first.len() == 9 && first.starts_with('u'));
    s.drain();
    assert_eq!(s.units_of("c1"), "중간[abc]");
    let (_, second) = s.org.create_unit("c1", "기말", &mut random).unwrap();
    s.drain();
    assert_eq!(s.units_of("c1"), "중간[abc] 기말[]");
    let into_second = LectureMove { doc_id: "c".into(), course_id: Some("c1".into()), before_doc_id: None, unit: UnitTarget::Unit(second.clone()) };
    assert!(s.apply(Op::Move(Move::Lecture(into_second))));
    assert_eq!(s.units_of("c1"), "중간[ab] 기말[c]");
    assert!(s.apply(Op::Move(Move::Unit(UnitMove { course_id: "c1".into(), unit_id: second.clone(), before_unit_id: Some(first.clone()) }))));
    assert_eq!(s.units_of("c1"), "기말[c] 중간[ab]");
    assert_eq!(s.org.snapshot().courses.unwrap()[0].doc_ids, ["c", "a", "b"], "the lecture order follows the units");
    assert!(s.apply(Op::Unit { course_id: "c1".into(), change: es_core::layout::UnitChange::Rename { unit_id: first.clone(), title: "중간고사".into() } }));
    assert!(s.apply(Op::Unit { course_id: "c1".into(), change: es_core::layout::UnitChange::Delete { unit_id: second } }));
    assert_eq!(s.units_of("c1"), "중간고사[ab]", "the first unit was deleted: its lecture (c) is in no unit now, still first");
    assert_eq!(s.org.snapshot().courses.unwrap()[0].doc_ids, ["c", "a", "b"]);
    assert_eq!(s.server.courses.borrow()[0].units[0].doc_ids, ["a", "b"]);
    assert_eq!(s.server.count("PATCH c1"), 6);
    assert!(s.errors.is_empty());
}

#[test]
fn a_unit_change_made_from_stale_units_is_made_again_and_one_deleted_elsewhere_fails() {
    let mut s = Setup::new();
    s.refresh();
    let (_, unit) = s.org.create_unit("c1", "A", || 1).unwrap();
    s.drain();
    assert!(s.apply(lecture("a", Some("c2"), None)));
    assert_eq!(s.units_of("c1"), "A[bc]");
    s.server.courses.borrow_mut()[0].units[0].title = "A (renamed)".into();
    s.org.create_unit("c1", "B", || 2).unwrap();
    s.drain();
    assert_eq!(s.units_of("c1"), "A (renamed)[bc] B[]");
    assert!(s.server.calls.borrow().iter().any(|c| c == "→ 409"));
    assert!(s.errors.is_empty());
    s.server.courses.borrow_mut()[0].units.retain(|u| u.id != unit);
    s.refresh();
    s.org.enqueue(Op::Unit { course_id: "c1".into(), change: es_core::layout::UnitChange::Rename { unit_id: unit, title: "X".into() } });
    let mut gone = vec![];
    s.org.drain(&s.server, |_, f| gone.push(matches!(f, Failure::Gone(Gone::Unit))));
    assert_eq!(gone, [true]);
}
