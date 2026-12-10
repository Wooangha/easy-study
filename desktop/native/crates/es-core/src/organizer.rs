//! Courses, groups and their arrangement as the library shows them while changes are being saved — the web client's
//! store (web/src/lib/organizer.ts), without its timing: the app runs the jobs, one at a time, on a thread of its own.
//!
//! Every change goes through one queue: requests reach the server one after another, in the order the user made them.
//! Moves, renames and deletions show at once: what the library shows is the last state the server confirmed with the
//! waiting changes applied on top. A change is turned into its request only when its turn comes, from the confirmed
//! state at that moment, so a failed change never drags the ones behind it along: it drops out of the queue (= rolled
//! back), the app says so, and the lists are loaded again.
//!
//! Other devices change the same library. A move's request says what it was made from (PutLayoutRequest.baseRevision,
//! UpdateCourseRequest.baseDocIds); when the server has something else (409), the lists are loaded again and the same
//! move — anchored, so it still means the same place — is made once more on top of them.

use std::collections::VecDeque;
use std::fmt::Display;

use crate::layout::{
    CourseMove, CoursePatch, GroupMove, LectureMove, UnitChange, UnitMove, apply_course_move, apply_course_update,
    apply_group_move, apply_lecture_move, apply_unit_change, apply_unit_move, find_group, lecture_move_patch,
    new_unit_id, normalize_layout, same_layout, to_put_layout, with_course_added, with_group_appended,
    with_group_title, without_courses, without_group,
};
use crate::revision::layout_revision;
use crate::types::{
    Course, CourseGroup, CreateCourseRequest, CreateGroupRequest, LibraryLayout, PutLayoutRequest, UpdateCourseRequest,
    UpdateGroupRequest,
};
use crate::units::same_units;

/// The server's routes the organizer uses (es-api's Client; a fake server in the tests). Blocking.
pub trait OrganizerApi {
    type Error: Display;
    /// The server refused a change because its data changed in the meantime (HTTP 409).
    fn is_conflict(error: &Self::Error) -> bool;
    fn list_courses(&self) -> Result<Vec<Course>, Self::Error>;
    fn get_layout(&self) -> Result<LibraryLayout, Self::Error>;
    fn create_course(&self, body: &CreateCourseRequest) -> Result<Course, Self::Error>;
    fn update_course(&self, course_id: &str, body: &UpdateCourseRequest) -> Result<Course, Self::Error>;
    fn delete_course(&self, course_id: &str) -> Result<(), Self::Error>;
    fn put_layout(&self, body: &PutLayoutRequest) -> Result<LibraryLayout, Self::Error>;
    fn create_group(&self, body: &CreateGroupRequest) -> Result<CourseGroup, Self::Error>;
    fn update_group(&self, group_id: &str, body: &UpdateGroupRequest) -> Result<CourseGroup, Self::Error>;
    fn delete_group(&self, group_id: &str) -> Result<(), Self::Error>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Move {
    Lecture(LectureMove),
    Unit(UnitMove),
    Course(CourseMove),
    Group(GroupMove),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Move(Move),
    RenameCourse { course_id: String, title: String },
    RenameGroup { group_id: String, title: String },
    DeleteCourse { course_id: String },
    DeleteGroup { group_id: String },
    CreateCourse { title: String, group_id: Option<String> },
    CreateGroup { title: String, course_ids: Vec<String>, parent_id: Option<String> },
    Unit { course_id: String, change: UnitChange },
    Refresh,
}

/// What a change that failed was (the app's message: "과목을 옮기지 못해 원래대로 되돌렸어요").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailKind {
    UncategorizeLecture,
    MoveLecture,
    MoveCourse,
    MoveGroup,
    RenameCourse,
    RenameGroup,
    DeleteCourse,
    DeleteGroup,
    CreateCourse,
    CreateGroup,
    MoveUnit,
    CreateUnit,
    RenameUnit,
    DeleteUnit,
    Refresh,
}

impl Op {
    pub fn fail_kind(&self) -> FailKind {
        match self {
            Op::Move(Move::Lecture(m)) if m.course_id.is_none() => FailKind::UncategorizeLecture,
            Op::Move(Move::Lecture(_)) => FailKind::MoveLecture,
            Op::Move(Move::Unit(_)) => FailKind::MoveUnit,
            Op::Move(Move::Course(_)) => FailKind::MoveCourse,
            Op::Move(Move::Group(_)) => FailKind::MoveGroup,
            Op::Unit { change: UnitChange::Create { .. }, .. } => FailKind::CreateUnit,
            Op::Unit { change: UnitChange::Rename { .. }, .. } => FailKind::RenameUnit,
            Op::Unit { change: UnitChange::Delete { .. }, .. } => FailKind::DeleteUnit,
            Op::RenameCourse { .. } => FailKind::RenameCourse,
            Op::RenameGroup { .. } => FailKind::RenameGroup,
            Op::DeleteCourse { .. } => FailKind::DeleteCourse,
            Op::DeleteGroup { .. } => FailKind::DeleteGroup,
            Op::CreateCourse { .. } => FailKind::CreateCourse,
            Op::CreateGroup { .. } => FailKind::CreateGroup,
            Op::Refresh => FailKind::Refresh,
        }
    }
}

/// A move into (or of) something that was deleted elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    TargetCourse,
    Course,
    TargetGroup,
    Group,
    Unit,
}

#[derive(Debug)]
pub enum Failure<E> {
    Api(E),
    Gone(Gone),
}

impl<E> From<E> for Failure<E> {
    fn from(e: E) -> Self {
        Failure::Api(e)
    }
}

/// What a change made on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Nothing,
    Course(Course),
    Group(CourseGroup),
    Unit(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub courses: Vec<Course>,
    pub layout: LibraryLayout,
}

/// The last state the server confirmed. None courses: not loaded yet; None layout: unknown (every course top level).
#[derive(Clone, Debug, Default)]
pub struct Confirmed {
    pub courses: Option<Vec<Course>>,
    pub raw_layout: Option<LibraryLayout>,
    pub courses_error: Option<String>,
    /// GET /api/layout failed (a server from before §18): courses are shown ungrouped, oldest first.
    pub layout_error: Option<String>,
}

impl Confirmed {
    pub fn state(&self) -> State {
        let courses = self.courses.clone().unwrap_or_default();
        State { layout: normalize_layout(self.raw_layout.as_ref(), &courses), courses }
    }

    /// The answers of GET /api/courses and GET /api/layout.
    pub fn loaded(&mut self, courses: Result<Vec<Course>, String>, layout: Result<LibraryLayout, String>) {
        match courses {
            Ok(c) => {
                self.courses = Some(c);
                self.courses_error = None;
            }
            Err(e) => {
                self.courses_error = Some(e);
                self.courses.get_or_insert_with(Vec::new);
            }
        }
        match layout {
            Ok(l) => {
                self.raw_layout = Some(l);
                self.layout_error = None;
            }
            Err(e) => self.layout_error = Some(e),
        }
    }
}

/// What the library shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// Waiting changes applied; None until the first load.
    pub courses: Option<Vec<Course>>,
    /// Normalised against `courses`.
    pub layout: LibraryLayout,
    pub courses_error: Option<String>,
    pub layout_error: Option<String>,
    /// Changes waiting for or being saved to the server.
    pub pending: usize,
}

/// A change as it shows before the server confirmed it (creations only show once they exist).
pub fn apply_op(state: State, op: &Op) -> State {
    match op {
        Op::Move(Move::Lecture(m)) => State { courses: apply_lecture_move(&state.courses, m), ..state },
        Op::Move(Move::Unit(m)) => State { courses: apply_unit_move(&state.courses, m), ..state },
        Op::Move(Move::Course(m)) => State { layout: apply_course_move(&state.layout, m), ..state },
        Op::Move(Move::Group(m)) => State { layout: apply_group_move(&state.layout, m), ..state },
        Op::Unit { course_id, change } => State {
            courses: state.courses.iter().map(|c| if &c.id == course_id { apply_unit_change(c, change) } else { c.clone() }).collect(),
            ..state
        },
        Op::RenameCourse { course_id, title } => State {
            courses: state.courses.iter().map(|c| if &c.id == course_id { Course { title: title.clone(), ..c.clone() } } else { c.clone() }).collect(),
            ..state
        },
        Op::RenameGroup { group_id, title } => State { layout: with_group_title(&state.layout, group_id, title), ..state },
        Op::DeleteCourse { course_id } => State {
            layout: without_courses(&state.layout, std::slice::from_ref(course_id)),
            courses: state.courses.into_iter().filter(|c| &c.id != course_id).collect(),
        },
        Op::DeleteGroup { group_id } => State { layout: without_group(&state.layout, group_id), ..state },
        Op::CreateCourse { .. } | Op::CreateGroup { .. } | Op::Refresh => state,
    }
}

/// The PATCH of a course whose units changed in `next` (None: they did not).
fn changed_course(next: &[Course], course_id: &str, state: &State) -> Option<CoursePatch> {
    let before = state.courses.iter().find(|c| c.id == course_id)?;
    let after = next.iter().find(|c| c.id == course_id)?;
    if same_units(&before.units, &after.units) {
        return None;
    }
    Some(CoursePatch { course_id: course_id.to_string(), doc_ids: after.doc_ids.clone(), units: after.units.clone() })
}

/// A move that changes nothing (already there): it is not sent.
fn changes_nothing(state: &State, m: &Move) -> bool {
    match m {
        Move::Lecture(m) => lecture_move_patch(&state.courses, m).is_none(),
        Move::Unit(m) => changed_course(&apply_unit_move(&state.courses, m), &m.course_id, state).is_none(),
        Move::Course(m) => same_layout(&apply_course_move(&state.layout, m), &state.layout),
        Move::Group(m) => same_layout(&apply_group_move(&state.layout, m), &state.layout),
    }
}

fn check_still_there(m: &Move, state: &State) -> Result<(), Gone> {
    let has_course = |id: &str| state.courses.iter().any(|c| c.id == id);
    match m {
        Move::Lecture(m) => {
            if let Some(id) = &m.course_id
                && !has_course(id)
            {
                return Err(Gone::TargetCourse);
            }
        }
        Move::Unit(m) => {
            let course = state.courses.iter().find(|c| c.id == m.course_id).ok_or(Gone::Course)?;
            if !course.units.iter().any(|u| u.id == m.unit_id) {
                return Err(Gone::Unit);
            }
        }
        Move::Course(m) => {
            if !has_course(&m.course_id) {
                return Err(Gone::Course);
            }
            if let Some(g) = &m.group_id
                && find_group(&state.layout, g).is_none()
            {
                return Err(Gone::TargetGroup);
            }
        }
        Move::Group(m) => {
            if find_group(&state.layout, &m.group_id).is_none() {
                return Err(Gone::Group);
            }
            if let Some(p) = &m.parent_id
                && find_group(&state.layout, p).is_none()
            {
                return Err(Gone::TargetGroup);
            }
        }
    }
    Ok(())
}

/// Sends one change, computed from the confirmed state now, and records what the server answered.
fn execute<A: OrganizerApi>(confirmed: &mut Confirmed, op: &Op, api: &A) -> Result<Done, Failure<A::Error>> {
    let state = confirmed.state();
    match op {
        Op::Refresh => {
            let courses = api.list_courses().map_err(|e| e.to_string());
            let layout = api.get_layout().map_err(|e| e.to_string());
            confirmed.loaded(courses, layout);
        }
        Op::Move(m) => {
            check_still_there(m, &state).map_err(Failure::Gone)?;
            match m {
                Move::Lecture(m) => save_course(confirmed, lecture_move_patch(&state.courses, m), &state, api)?,
                Move::Unit(m) => {
                    let patch = changed_course(&apply_unit_move(&state.courses, m), &m.course_id, &state);
                    save_course(confirmed, patch, &state, api)?
                }
                Move::Course(_) | Move::Group(_) => {
                    let next = match m {
                        Move::Course(m) => apply_course_move(&state.layout, m),
                        Move::Group(m) => apply_group_move(&state.layout, m),
                        _ => unreachable!(),
                    };
                    if !same_layout(&next, &state.layout) {
                        let mut body = to_put_layout(&next);
                        body.base_revision = Some(layout_revision(&state.layout));
                        confirmed.raw_layout = Some(api.put_layout(&body)?);
                    }
                }
            }
        }
        Op::RenameCourse { course_id, title } => {
            let saved = api.update_course(course_id, &UpdateCourseRequest { title: Some(title.clone()), ..Default::default() })?;
            confirmed.courses = Some(apply_course_update(confirmed.courses.as_deref().unwrap_or(&[]), &saved));
        }
        Op::RenameGroup { group_id, title } => {
            let saved = api.update_group(group_id, &UpdateGroupRequest { title: title.clone() })?;
            confirmed.raw_layout = Some(with_group_title(&state.layout, group_id, &saved.title));
        }
        Op::DeleteCourse { course_id } => {
            api.delete_course(course_id)?;
            confirmed.courses = Some(state.courses.iter().filter(|c| &c.id != course_id).cloned().collect());
            confirmed.raw_layout = Some(without_courses(&state.layout, std::slice::from_ref(course_id)));
        }
        Op::DeleteGroup { group_id } => {
            api.delete_group(group_id)?;
            confirmed.raw_layout = Some(without_group(&state.layout, group_id));
        }
        Op::CreateCourse { title, group_id } => {
            let course = api.create_course(&CreateCourseRequest { title: title.clone(), group_id: group_id.clone() })?;
            confirmed.courses = Some(apply_course_update(confirmed.courses.as_deref().unwrap_or(&[]), &course));
            confirmed.raw_layout = Some(with_course_added(&state.layout, &course.id, group_id.as_deref()));
            return Ok(Done::Course(course));
        }
        Op::CreateGroup { title, course_ids, parent_id } => {
            let group = api.create_group(&CreateGroupRequest {
                title: title.clone(),
                course_ids: (!course_ids.is_empty()).then(|| course_ids.clone()),
                parent_id: parent_id.clone(),
            })?;
            confirmed.raw_layout = Some(with_group_appended(&state.layout, &group, parent_id.as_deref()));
            return Ok(Done::Group(group));
        }
        Op::Unit { course_id, change } => {
            let course = state.courses.iter().find(|c| &c.id == course_id).ok_or(Failure::Gone(Gone::Course))?;
            let unit_id = match change {
                UnitChange::Create { unit_id, .. } | UnitChange::Rename { unit_id, .. } | UnitChange::Delete { unit_id } => unit_id,
            };
            if !matches!(change, UnitChange::Create { .. }) && !course.units.iter().any(|u| &u.id == unit_id) {
                return Err(Failure::Gone(Gone::Unit));
            }
            let next = apply_unit_change(course, change);
            let patch = CoursePatch { course_id: course.id.clone(), doc_ids: next.doc_ids, units: next.units };
            save_course(confirmed, Some(patch), &state, api)?;
            return Ok(Done::Unit(unit_id.clone()));
        }
    }
    Ok(Done::Nothing)
}

/// Sends a course's new lectures and units, made from what the confirmed state shows (409 when that is stale).
fn save_course<A: OrganizerApi>(confirmed: &mut Confirmed, patch: Option<CoursePatch>, state: &State, api: &A) -> Result<(), A::Error> {
    let Some(patch) = patch else { return Ok(()) };
    let base = state.courses.iter().find(|c| c.id == patch.course_id);
    let saved = api.update_course(
        &patch.course_id,
        &UpdateCourseRequest {
            doc_ids: Some(patch.doc_ids),
            units: Some(patch.units),
            base_doc_ids: Some(base.map(|c| c.doc_ids.clone()).unwrap_or_default()),
            base_units: Some(base.map(|c| c.units.clone()).unwrap_or_default()),
            ..Default::default()
        },
    )?;
    confirmed.courses = Some(apply_course_update(confirmed.courses.as_deref().unwrap_or(&[]), &saved));
    Ok(())
}

/// Runs one change, and for a move the server refused because it was made from stale data (409): loads the lists
/// again and makes the same move on top of them, once. `confirmed` is the queue's confirmed state; the app takes it
/// back whatever the result.
pub fn run<A: OrganizerApi>(confirmed: &mut Confirmed, op: &Op, api: &A) -> Result<Done, Failure<A::Error>> {
    match execute(confirmed, op, api) {
        Err(Failure::Api(e)) if matches!(op, Op::Move(_) | Op::Unit { .. }) && A::is_conflict(&e) => {}
        other => return other,
    }
    execute(confirmed, &Op::Refresh, api)?;
    execute(confirmed, op, api)
}

pub struct Job {
    pub id: u64,
    pub op: Op,
    /// The confirmed state to run it from (a copy: the queue's own until `finish`).
    pub confirmed: Confirmed,
}

/// The queue: the confirmed state and the changes waiting on top of it.
#[derive(Default)]
pub struct Organizer {
    confirmed: Confirmed,
    pending: VecDeque<(u64, Op)>,
    next_id: u64,
    running: Option<u64>,
}

impl Organizer {
    pub fn snapshot(&self) -> Snapshot {
        let shown = self.pending.iter().fold(self.confirmed.state(), |state, (_, op)| apply_op(state, op));
        let loaded = self.confirmed.courses.is_some();
        Snapshot {
            layout: if loaded { normalize_layout(Some(&shown.layout), &shown.courses) } else { LibraryLayout::default() },
            courses: loaded.then_some(shown.courses),
            courses_error: self.confirmed.courses_error.clone(),
            layout_error: self.confirmed.layout_error.clone(),
            pending: self.pending.iter().filter(|(_, op)| *op != Op::Refresh).count(),
        }
    }

    /// Nothing waiting or running.
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty()
    }

    /// Queues a change; None when it is a move that changes nothing (not sent, as if it was made).
    pub fn enqueue(&mut self, op: Op) -> Option<u64> {
        if let Op::Move(m) = &op {
            let shown = self.snapshot();
            let courses = shown.courses?;
            if changes_nothing(&State { courses, layout: shown.layout }, m) {
                return None;
            }
        }
        self.next_id += 1;
        self.pending.push_back((self.next_id, op));
        Some(self.next_id)
    }

    /// A new unit at the end of a course, its id from `random` (64 random bits).
    pub fn create_unit(&mut self, course_id: &str, title: &str, random: impl FnMut() -> u64) -> Option<(u64, String)> {
        let course = self.snapshot().courses?.into_iter().find(|c| c.id == course_id)?;
        let unit_id = new_unit_id(&course, random);
        let id = self.enqueue(Op::Unit {
            course_id: course_id.to_string(),
            change: UnitChange::Create { unit_id: unit_id.clone(), title: title.to_string() },
        })?;
        Some((id, unit_id))
    }

    /// The change whose turn it is, unless one is running.
    pub fn next_job(&mut self) -> Option<Job> {
        if self.running.is_some() {
            return None;
        }
        let (id, op) = self.pending.front().cloned()?;
        self.running = Some(id);
        Some(Job { id, op, confirmed: self.confirmed.clone() })
    }

    /// The job ended: its confirmed state is the queue's now. A failed change has dropped out (rolled back) and the
    /// lists are loaded again after the changes still waiting.
    pub fn finish(&mut self, id: u64, confirmed: Confirmed, failed: bool) {
        self.confirmed = confirmed;
        if self.running == Some(id) {
            self.running = None;
        }
        let op = self.pending.iter().position(|(x, _)| *x == id).and_then(|at| self.pending.remove(at)).map(|(_, op)| op);
        if failed && op.is_some_and(|op| op != Op::Refresh) {
            self.enqueue(Op::Refresh);
        }
    }

    /// The lists as loaded outside the queue (the library's own reload), taken only when nothing is waiting: otherwise
    /// they are loaded again after the changes.
    pub fn loaded(&mut self, courses: Result<Vec<Course>, String>, layout: Result<LibraryLayout, String>) {
        if self.is_idle() {
            self.confirmed.loaded(courses, layout);
        } else {
            self.enqueue(Op::Refresh);
        }
    }

    /// Shows a lecture the server just added to a course (an upload with X-Course-Id) until the next load.
    pub fn add_lecture_locally(&mut self, course_id: &str, doc_id: &str) {
        let Some(courses) = &self.confirmed.courses else { return };
        let Some(course) = courses.iter().find(|c| c.id == course_id) else { return };
        if course.doc_ids.iter().any(|d| d == doc_id) {
            return;
        }
        let mv = LectureMove {
            doc_id: doc_id.to_string(),
            course_id: Some(course_id.to_string()),
            before_doc_id: None,
            unit: crate::layout::UnitTarget::Auto,
        };
        self.confirmed.courses = Some(apply_lecture_move(courses, &mv));
    }

    /// Runs every waiting change here, one after another (the tests; the app runs them on a thread of its own).
    pub fn drain<A: OrganizerApi>(&mut self, api: &A, mut on_failure: impl FnMut(&Op, Failure<A::Error>)) {
        while let Some(job) = self.next_job() {
            let mut confirmed = job.confirmed;
            let result = run(&mut confirmed, &job.op, api);
            let failed = result.is_err();
            self.finish(job.id, confirmed, failed);
            if let Err(e) = result
                && job.op != Op::Refresh
            {
                on_failure(&job.op, e);
            }
        }
    }
}
