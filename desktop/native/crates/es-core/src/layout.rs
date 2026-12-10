//! Library organisation (DESIGN §18; web/src/lib/libraryLayout.ts): course groups, the top-level order, units (섹션) of
//! a course and moves of lectures, units, courses and groups. Pure functions on the contract types. Lecture membership,
//! order and units live in the courses (Course.doc_ids, Course.units); groups and the order of courses live in the
//! layout. A destination is an anchor ("before this item", None = at the end) rather than an index, so that a move
//! queued behind another one still means the same place when it is sent.

use std::collections::{HashMap, HashSet};

use crate::types::{Course, CourseGroup, CourseUnit, LayoutItem, LibraryLayout, PutLayoutGroup, PutLayoutRequest};
use crate::units::{loose_doc_ids, normalize_units, same_units, unit_of};

/// The layout as the server normalises it, against the courses the client knows (createdAt order), read from the top
/// level down: unknown courses and items of unknown groups are dropped, a course or group listed twice keeps its first
/// place (so no group is inside itself), groups that are nowhere are appended to the top level (with what they hold),
/// existing courses that are not mentioned too. `groups` lists every group in display order. None = every course at
/// the top level.
pub fn normalize_layout(layout: Option<&LibraryLayout>, courses: &[Course]) -> LibraryLayout {
    struct Placer<'a> {
        existing: HashSet<&'a str>,
        by_id: HashMap<&'a str, &'a CourseGroup>,
        placed_courses: HashSet<String>,
        placed_groups: HashSet<String>,
        groups: Vec<CourseGroup>,
    }
    impl Placer<'_> {
        fn place(&mut self, items: &[LayoutItem]) -> Vec<LayoutItem> {
            let mut shown = Vec::new();
            for item in items {
                match item {
                    LayoutItem::Course(id) => {
                        if !self.existing.contains(id.as_str()) || !self.placed_courses.insert(id.clone()) {
                            continue;
                        }
                        shown.push(item.clone());
                    }
                    LayoutItem::Group(id) => {
                        let Some(group) = self.by_id.get(id.as_str()).copied() else { continue };
                        if !self.placed_groups.insert(id.clone()) {
                            continue;
                        }
                        let at = self.groups.len();
                        self.groups.push(CourseGroup { items: Vec::new(), ..group.clone() });
                        let items = self.place(&group.items);
                        self.groups[at].items = items;
                        shown.push(item.clone());
                    }
                }
            }
            shown
        }
    }

    let mut order_of_groups: Vec<&str> = Vec::new();
    let mut by_id: HashMap<&str, &CourseGroup> = HashMap::new();
    for g in layout.map(|l| l.groups.as_slice()).unwrap_or(&[]) {
        if !by_id.contains_key(g.id.as_str()) {
            by_id.insert(g.id.as_str(), g);
            order_of_groups.push(g.id.as_str());
        }
    }
    let mut placer = Placer {
        existing: courses.iter().map(|c| c.id.as_str()).collect(),
        by_id,
        placed_courses: HashSet::new(),
        placed_groups: HashSet::new(),
        groups: Vec::new(),
    };
    let mut order = placer.place(layout.map(|l| l.order.as_slice()).unwrap_or(&[]));
    for id in order_of_groups {
        if !placer.placed_groups.contains(id) {
            let more = placer.place(&[LayoutItem::Group(id.to_string())]);
            order.extend(more);
        }
    }
    for c in courses {
        if !placer.placed_courses.contains(&c.id) {
            let more = placer.place(&[LayoutItem::Course(c.id.clone())]);
            order.extend(more);
        }
    }
    LibraryLayout { groups: placer.groups, order }
}

fn same_items(a: &[LayoutItem], b: &[LayoutItem]) -> bool {
    a == b
}

/// Same arrangement and titles (what the library shows).
pub fn same_layout(a: &LibraryLayout, b: &LibraryLayout) -> bool {
    if !same_items(&a.order, &b.order) || a.groups.len() != b.groups.len() {
        return false;
    }
    let by_id: HashMap<&str, &CourseGroup> = b.groups.iter().map(|g| (g.id.as_str(), g)).collect();
    a.groups.iter().all(|g| by_id.get(g.id.as_str()).is_some_and(|o| o.title == g.title && same_items(&g.items, &o.items)))
}

/// PUT /api/layout body for an arrangement.
pub fn to_put_layout(layout: &LibraryLayout) -> PutLayoutRequest {
    PutLayoutRequest {
        groups: layout.groups.iter().map(|g| PutLayoutGroup { id: g.id.clone(), items: g.items.clone() }).collect(),
        order: layout.order.clone(),
        base_revision: None,
    }
}

pub fn find_group<'a>(layout: &'a LibraryLayout, group_id: &str) -> Option<&'a CourseGroup> {
    layout.groups.iter().find(|g| g.id == group_id)
}

/// The items of a group, or of the top level (None).
pub fn children_of<'a>(layout: &'a LibraryLayout, parent_id: Option<&str>) -> &'a [LayoutItem] {
    match parent_id {
        None => &layout.order,
        Some(id) => find_group(layout, id).map(|g| g.items.as_slice()).unwrap_or(&[]),
    }
}

/// Where an item is: the top level, in a group, or nowhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parent {
    Top,
    Group(String),
    Nowhere,
}

impl Parent {
    pub fn group(&self) -> Option<&str> {
        match self {
            Parent::Group(id) => Some(id),
            _ => None,
        }
    }
}

/// The group an item is in.
pub fn parent_of(layout: &LibraryLayout, item: &LayoutItem) -> Parent {
    if layout.order.contains(item) {
        return Parent::Top;
    }
    match layout.groups.iter().find(|g| g.items.contains(item)) {
        Some(g) => Parent::Group(g.id.clone()),
        None => Parent::Nowhere,
    }
}

/// The group a course is in (None = top level or unknown).
pub fn group_of_course<'a>(layout: &'a LibraryLayout, course_id: &str) -> Option<&'a CourseGroup> {
    let item = LayoutItem::Course(course_id.to_string());
    layout.groups.iter().find(|g| g.items.contains(&item))
}

/// The groups an item is in, outermost first (empty at the top level).
pub fn group_path<'a>(layout: &'a LibraryLayout, item: &LayoutItem) -> Vec<&'a CourseGroup> {
    let mut path = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut parent = parent_of(layout, item);
    while let Parent::Group(id) = parent {
        let Some(group) = find_group(layout, &id) else { break };
        if !seen.insert(id.clone()) {
            break;
        }
        path.insert(0, group);
        parent = parent_of(layout, &LayoutItem::Group(id));
    }
    path
}

/// Whether `group_id` is `ancestor_id` or inside it (at any depth): it cannot be moved into it.
pub fn is_within(layout: &LibraryLayout, group_id: &str, ancestor_id: &str) -> bool {
    group_id == ancestor_id || group_path(layout, &LayoutItem::Group(group_id.to_string())).iter().any(|g| g.id == ancestor_id)
}

/// The courses inside a group, at any depth.
pub fn courses_inside(layout: &LibraryLayout, group_id: &str) -> Vec<String> {
    fn walk(layout: &LibraryLayout, id: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
        if !seen.insert(id.to_string()) {
            return;
        }
        for item in find_group(layout, id).map(|g| g.items.as_slice()).unwrap_or(&[]) {
            match item {
                LayoutItem::Course(c) => out.push(c.clone()),
                LayoutItem::Group(g) => walk(layout, g, seen, out),
            }
        }
    }
    let mut out = Vec::new();
    walk(layout, group_id, &mut HashSet::new(), &mut out);
    out
}

/// A row of the library tree.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutRow<'a> {
    Group { group: &'a CourseGroup, children: Vec<LayoutRow<'a>>, parent_id: Option<String> },
    Course { course: &'a Course, parent_id: Option<String> },
}

/// The rows to render, in layout order: groups (with what they hold, nested) and the courses outside groups.
pub fn layout_rows<'a>(layout: &'a LibraryLayout, courses: &'a [Course]) -> Vec<LayoutRow<'a>> {
    let by_id: HashMap<&str, &Course> = courses.iter().map(|c| (c.id.as_str(), c)).collect();
    fn rows<'a>(
        layout: &'a LibraryLayout,
        by_id: &HashMap<&str, &'a Course>,
        items: &'a [LayoutItem],
        parent_id: Option<&str>,
        seen: &mut HashSet<String>,
    ) -> Vec<LayoutRow<'a>> {
        let mut out = Vec::new();
        for item in items {
            match item {
                LayoutItem::Course(id) => {
                    if let Some(course) = by_id.get(id.as_str()) {
                        out.push(LayoutRow::Course { course, parent_id: parent_id.map(str::to_string) });
                    }
                }
                LayoutItem::Group(id) => {
                    let Some(group) = find_group(layout, id) else { continue };
                    if !seen.insert(group.id.clone()) {
                        continue;
                    }
                    let children = rows(layout, by_id, &group.items, Some(&group.id), seen);
                    out.push(LayoutRow::Group { group, children, parent_id: parent_id.map(str::to_string) });
                }
            }
        }
        out
    }
    rows(layout, &by_id, &layout.order, None, &mut HashSet::new())
}

/// A course in display order with the groups it is in.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutEntry<'a> {
    pub course: &'a Course,
    /// The groups it is in, outermost first (the last one is the group it is in).
    pub path: Vec<&'a CourseGroup>,
}

impl LayoutEntry<'_> {
    pub fn group(&self) -> Option<&CourseGroup> {
        self.path.last().copied()
    }

    /// "그룹 › 과목" ("학기 › 전공 › 과목") for a grouped course, else the course title.
    pub fn label(&self) -> String {
        self.path.iter().map(|g| g.title.as_str()).chain([self.course.title.as_str()]).collect::<Vec<_>>().join(" › ")
    }
}

/// Every course in display order with its groups (pickers, "과목으로 이동").
pub fn layout_entries<'a>(layout: &'a LibraryLayout, courses: &'a [Course]) -> Vec<LayoutEntry<'a>> {
    fn walk<'a>(rows: &[LayoutRow<'a>], path: &[&'a CourseGroup], out: &mut Vec<LayoutEntry<'a>>) {
        for row in rows {
            match row {
                LayoutRow::Course { course, .. } => out.push(LayoutEntry { course, path: path.to_vec() }),
                LayoutRow::Group { group, children, .. } => {
                    let mut inner = path.to_vec();
                    inner.push(group);
                    walk(children, &inner, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(&layout_rows(layout, courses), &[], &mut out);
    out
}

// --- moves ------------------------------------------------------------------------------------------------------

/// The unit a lecture move puts the lecture into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitTarget {
    /// The unit of the lecture it goes before; at the end of the course, the last unit.
    Auto,
    /// None: the lectures above the first unit.
    Loose,
    Unit(String),
}

/// Move a lecture into a course before `before_doc_id` (None = at the end of its unit), or out of every course
/// (`course_id` None).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LectureMove {
    pub doc_id: String,
    pub course_id: Option<String>,
    pub before_doc_id: Option<String>,
    pub unit: UnitTarget,
}

/// Move a unit within its course, before another unit (None = at the end); its lectures go with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitMove {
    pub course_id: String,
    pub unit_id: String,
    pub before_unit_id: Option<String>,
}

/// Move a course into a group or to the top level (`group_id` None), before an item there (None = at the end).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CourseMove {
    pub course_id: String,
    pub group_id: Option<String>,
    pub before: Option<LayoutItem>,
}

/// Move a group into another group or to the top level (`parent_id` None), before an item there (None = at the end).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMove {
    pub group_id: String,
    pub parent_id: Option<String>,
    pub before: Option<LayoutItem>,
}

fn insert_before<T: Clone>(list: &[T], value: T, is_anchor: impl Fn(&T) -> bool) -> Vec<T> {
    let mut next = list.to_vec();
    match list.iter().position(is_anchor) {
        Some(at) => next.insert(at, value),
        None => next.push(value),
    }
    next
}

/// A course without these lectures (in its list and its units).
fn without_lectures(course: &Course, doc_ids: &HashSet<&str>) -> Course {
    if !course.doc_ids.iter().any(|id| doc_ids.contains(id.as_str())) {
        return course.clone();
    }
    Course {
        doc_ids: course.doc_ids.iter().filter(|id| !doc_ids.contains(id.as_str())).cloned().collect(),
        units: course
            .units
            .iter()
            .map(|u| CourseUnit { doc_ids: u.doc_ids.iter().filter(|id| !doc_ids.contains(id.as_str())).cloned().collect(), ..u.clone() })
            .collect(),
        ..course.clone()
    }
}

/// Replace one course and drop its lectures from every other course (a lecture is in at most one course).
pub fn apply_course_update(courses: &[Course], updated: &Course) -> Vec<Course> {
    let taken: HashSet<&str> = updated.doc_ids.iter().map(String::as_str).collect();
    let mut known = false;
    let mut next: Vec<Course> = courses
        .iter()
        .map(|c| {
            if c.id == updated.id {
                known = true;
                updated.clone()
            } else {
                without_lectures(c, &taken)
            }
        })
        .collect();
    if !known {
        next.push(updated.clone());
    }
    next
}

/// The unit a lecture move puts the lecture into (None: none), in `course` as it is without the lecture: the move's
/// unit when it exists, else the unit of the lecture it goes before, else — at the end of the course — the last unit.
pub fn target_unit_id(course: &Course, mv: &LectureMove) -> Option<String> {
    match &mv.unit {
        UnitTarget::Loose => return None,
        UnitTarget::Unit(id) if course.units.iter().any(|u| &u.id == id) => return Some(id.clone()),
        _ => {}
    }
    if let Some(before) = &mv.before_doc_id
        && course.doc_ids.contains(before)
    {
        return unit_of(&course.units, before).map(|u| u.id.clone());
    }
    course.units.last().map(|u| u.id.clone())
}

/// `course` (without the lecture) with the lecture put where the move says: in its unit, before `before_doc_id`.
fn with_lecture_placed(course: &Course, mv: &LectureMove) -> Course {
    let put = |list: &[String]| insert_before(list, mv.doc_id.clone(), |id| Some(id) == mv.before_doc_id.as_ref());
    match target_unit_id(course, mv) {
        None => {
            let loose = loose_doc_ids(&course.doc_ids, &course.units);
            let mut ids = put(&loose);
            ids.extend(course.doc_ids.iter().filter(|id| !loose.contains(id)).cloned());
            let shape = normalize_units(&ids, &course.units);
            Course { doc_ids: shape.doc_ids, units: shape.units, ..course.clone() }
        }
        Some(unit_id) => {
            let units: Vec<CourseUnit> = course
                .units
                .iter()
                .map(|u| if u.id == unit_id { CourseUnit { doc_ids: put(&u.doc_ids), ..u.clone() } } else { u.clone() })
                .collect();
            let mut ids = course.doc_ids.clone();
            ids.push(mv.doc_id.clone());
            let shape = normalize_units(&ids, &units);
            Course { doc_ids: shape.doc_ids, units: shape.units, ..course.clone() }
        }
    }
}

/// The courses after a lecture move (unchanged when the target course does not exist).
pub fn apply_lecture_move(courses: &[Course], mv: &LectureMove) -> Vec<Course> {
    if mv.before_doc_id.as_ref() == Some(&mv.doc_id) {
        return courses.to_vec();
    }
    let moving: HashSet<&str> = [mv.doc_id.as_str()].into();
    let Some(course_id) = &mv.course_id else {
        return courses.iter().map(|c| without_lectures(c, &moving)).collect();
    };
    let Some(target) = courses.iter().find(|c| &c.id == course_id) else { return courses.to_vec() };
    apply_course_update(courses, &with_lecture_placed(&without_lectures(target, &moving), mv))
}

/// PATCH /api/courses/:id of a change to a course's lectures or units: its new lecture list and units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoursePatch {
    pub course_id: String,
    pub doc_ids: Vec<String>,
    pub units: Vec<CourseUnit>,
}

/// The single PATCH that performs a lecture move: the target course with its new lecture list and units (the server
/// removes the lecture from its old course), or — for "미분류" — the course the lecture leaves. None when nothing
/// changes.
pub fn lecture_move_patch(courses: &[Course], mv: &LectureMove) -> Option<CoursePatch> {
    let Some(course_id) = &mv.course_id else {
        let from = courses.iter().find(|c| c.doc_ids.contains(&mv.doc_id))?;
        let left = without_lectures(from, &[mv.doc_id.as_str()].into());
        return Some(CoursePatch { course_id: from.id.clone(), doc_ids: left.doc_ids, units: left.units });
    };
    let next = apply_lecture_move(courses, mv);
    let before = courses.iter().find(|c| &c.id == course_id)?;
    let after = next.iter().find(|c| &c.id == course_id)?;
    let elsewhere = courses.iter().any(|c| &c.id != course_id && c.doc_ids.contains(&mv.doc_id));
    if !elsewhere && before.doc_ids == after.doc_ids && same_units(&before.units, &after.units) {
        return None;
    }
    Some(CoursePatch { course_id: after.id.clone(), doc_ids: after.doc_ids.clone(), units: after.units.clone() })
}

// --- units (섹션) of a course ------------------------------------------------------------------------------------

/// The courses after a unit move (unchanged when the course or the unit is gone).
pub fn apply_unit_move(courses: &[Course], mv: &UnitMove) -> Vec<Course> {
    let Some(course) = courses.iter().find(|c| c.id == mv.course_id) else { return courses.to_vec() };
    let Some(unit) = course.units.iter().find(|u| u.id == mv.unit_id) else { return courses.to_vec() };
    if mv.before_unit_id.as_ref() == Some(&mv.unit_id) {
        return courses.to_vec();
    }
    let rest: Vec<CourseUnit> = course.units.iter().filter(|u| u.id != mv.unit_id).cloned().collect();
    let units = insert_before(&rest, unit.clone(), |u| Some(&u.id) == mv.before_unit_id.as_ref());
    courses
        .iter()
        .map(|c| {
            if c.id == course.id {
                let shape = normalize_units(&c.doc_ids, &units);
                Course { doc_ids: shape.doc_ids, units: shape.units, ..c.clone() }
            } else {
                c.clone()
            }
        })
        .collect()
}

/// Creating, renaming or deleting a unit of a course.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitChange {
    Create { unit_id: String, title: String },
    Rename { unit_id: String, title: String },
    Delete { unit_id: String },
}

/// A course after a unit change. A new unit goes to the end; the first unit of a course takes its lectures (a plain
/// list gets a heading), later ones start empty. A deleted unit's lectures join the unit above it (the first unit's
/// become lectures in no unit), so nothing moves on screen.
pub fn apply_unit_change(course: &Course, change: &UnitChange) -> Course {
    let id = match change {
        UnitChange::Create { unit_id, .. } | UnitChange::Rename { unit_id, .. } | UnitChange::Delete { unit_id } => unit_id,
    };
    let at = course.units.iter().position(|u| &u.id == id);
    match (change, at) {
        (UnitChange::Create { unit_id, title }, None) => {
            let docs = if course.units.is_empty() { course.doc_ids.clone() } else { Vec::new() };
            let mut units = course.units.clone();
            units.push(CourseUnit { id: unit_id.clone(), title: title.clone(), doc_ids: docs });
            let shape = normalize_units(&course.doc_ids, &units);
            Course { doc_ids: shape.doc_ids, units: shape.units, ..course.clone() }
        }
        (UnitChange::Rename { title, .. }, Some(at)) => {
            let mut next = course.clone();
            next.units[at].title = title.clone();
            next
        }
        (UnitChange::Delete { .. }, Some(at)) => {
            let gone = &course.units[at];
            let mut units = Vec::new();
            for (i, u) in course.units.iter().enumerate() {
                if i == at {
                    continue;
                }
                if at > 0 && i == at - 1 {
                    let mut ids = u.doc_ids.clone();
                    ids.extend(gone.doc_ids.iter().cloned());
                    units.push(CourseUnit { doc_ids: ids, ..u.clone() });
                } else {
                    units.push(u.clone());
                }
            }
            let shape = normalize_units(&course.doc_ids, &units);
            Course { doc_ids: shape.doc_ids, units: shape.units, ..course.clone() }
        }
        _ => course.clone(),
    }
}

/// A fresh unit id (UNIT_ID_RE: "u" and 8 base-36 digits) that no unit of the course has; `random` gives 64 random
/// bits.
pub fn new_unit_id(course: &Course, mut random: impl FnMut() -> u64) -> String {
    const SPACE: u64 = 36u64.pow(8);
    loop {
        let mut n = random() % SPACE;
        let mut digits = [b'0'; 8];
        for d in digits.iter_mut().rev() {
            let v = (n % 36) as u8;
            *d = if v < 10 { b'0' + v } else { b'a' + v - 10 };
            n /= 36;
        }
        let id = format!("u{}", std::str::from_utf8(&digits).unwrap());
        if !course.units.iter().any(|u| u.id == id) {
            return id;
        }
    }
}

// --- groups and the order of courses -----------------------------------------------------------------------------

/// The layout without these courses (wherever they are).
pub fn without_courses(layout: &LibraryLayout, course_ids: &[String]) -> LibraryLayout {
    let keep = |item: &&LayoutItem| match item {
        LayoutItem::Group(_) => true,
        LayoutItem::Course(id) => !course_ids.contains(id),
    };
    LibraryLayout {
        groups: layout.groups.iter().map(|g| CourseGroup { items: g.items.iter().filter(keep).cloned().collect(), ..g.clone() }).collect(),
        order: layout.order.iter().filter(keep).cloned().collect(),
    }
}

/// Keep `groups` in display order (a group before what it holds), like the server does.
fn in_display_order(layout: LibraryLayout) -> LibraryLayout {
    let mut by_id: HashMap<String, CourseGroup> = HashMap::new();
    for g in layout.groups {
        // JS `new Map(entries)`: a later duplicate replaces an earlier one.
        by_id.insert(g.id.clone(), g);
    }
    fn walk(items: &[LayoutItem], by_id: &mut HashMap<String, CourseGroup>, out: &mut Vec<CourseGroup>) {
        for item in items {
            let LayoutItem::Group(id) = item else { continue };
            let Some(group) = by_id.remove(id) else { continue };
            let inner = group.items.clone();
            out.push(group);
            walk(&inner, by_id, out);
        }
    }
    let mut groups = Vec::new();
    walk(&layout.order, &mut by_id, &mut groups);
    LibraryLayout { groups, order: layout.order }
}

/// `item` taken out of wherever it is and put into `parent_id`'s items (None: the top level) before `before`.
fn with_item_at(layout: &LibraryLayout, item: &LayoutItem, parent_id: Option<&str>, before: Option<&LayoutItem>) -> LibraryLayout {
    let keep = |x: &&LayoutItem| *x != item;
    let put = |items: &[LayoutItem]| insert_before(items, item.clone(), |x| Some(x) == before);
    let groups: Vec<CourseGroup> = layout
        .groups
        .iter()
        .map(|g| {
            let items: Vec<LayoutItem> = g.items.iter().filter(keep).cloned().collect();
            let items = if Some(g.id.as_str()) == parent_id { put(&items) } else { items };
            CourseGroup { items, ..g.clone() }
        })
        .collect();
    let order: Vec<LayoutItem> = layout.order.iter().filter(keep).cloned().collect();
    let order = if parent_id.is_none() { put(&order) } else { order };
    in_display_order(LibraryLayout { groups, order })
}

/// The layout after a course move (unchanged when the target group does not exist).
pub fn apply_course_move(layout: &LibraryLayout, mv: &CourseMove) -> LibraryLayout {
    let me = LayoutItem::Course(mv.course_id.clone());
    if mv.before.as_ref() == Some(&me) {
        return layout.clone();
    }
    if let Some(g) = &mv.group_id
        && find_group(layout, g).is_none()
    {
        return layout.clone();
    }
    with_item_at(layout, &me, mv.group_id.as_deref(), mv.before.as_ref())
}

/// The layout after a group move (unchanged when the group or the target is gone, or the target is inside it).
pub fn apply_group_move(layout: &LibraryLayout, mv: &GroupMove) -> LibraryLayout {
    let me = LayoutItem::Group(mv.group_id.clone());
    if mv.before.as_ref() == Some(&me) || find_group(layout, &mv.group_id).is_none() {
        return layout.clone();
    }
    if let Some(p) = &mv.parent_id
        && (find_group(layout, p).is_none() || is_within(layout, p, &mv.group_id))
    {
        return layout.clone();
    }
    with_item_at(layout, &me, mv.parent_id.as_deref(), mv.before.as_ref())
}

/// A new course at the end of a group (or of the top level), as POST /api/courses places it.
pub fn with_course_added(layout: &LibraryLayout, course_id: &str, group_id: Option<&str>) -> LibraryLayout {
    let parent = group_id.filter(|g| find_group(layout, g).is_some());
    with_item_at(layout, &LayoutItem::Course(course_id.to_string()), parent, None)
}

/// A new group at the end of `parent_id` (None: of the top level); its courses move into it from wherever they were
/// (POST /api/groups).
pub fn with_group_appended(layout: &LibraryLayout, group: &CourseGroup, parent_id: Option<&str>) -> LibraryLayout {
    let moving: Vec<String> =
        group.items.iter().filter_map(|item| if let LayoutItem::Course(id) = item { Some(id.clone()) } else { None }).collect();
    let rest = without_courses(layout, &moving);
    let mut others = LibraryLayout { groups: rest.groups.into_iter().filter(|g| g.id != group.id).collect(), order: rest.order };
    let parent = parent_id.filter(|p| find_group(&others, p).is_some()).map(str::to_string);
    others.groups.push(group.clone());
    with_item_at(&others, &LayoutItem::Group(group.id.clone()), parent.as_deref(), None)
}

/// Deleting a group moves what it held (courses and groups) to its place (DELETE /api/groups/:id).
pub fn without_group(layout: &LibraryLayout, group_id: &str) -> LibraryLayout {
    let Some(group) = find_group(layout, group_id) else { return layout.clone() };
    let replace = |items: &[LayoutItem]| -> Vec<LayoutItem> {
        items
            .iter()
            .flat_map(|item| match item {
                LayoutItem::Group(id) if id == group_id => group.items.clone(),
                _ => vec![item.clone()],
            })
            .collect()
    };
    in_display_order(LibraryLayout {
        groups: layout.groups.iter().filter(|g| g.id != group_id).map(|g| CourseGroup { items: replace(&g.items), ..g.clone() }).collect(),
        order: replace(&layout.order),
    })
}

/// Where keyboard focus goes when `item` is deleted: for a group, the first thing it held (it stays where the group
/// was); otherwise the next item of the same list, else the previous one, else — the last item of a group — the group.
/// None when nothing is left nearby.
pub fn neighbour_after_delete(layout: &LibraryLayout, item: &LayoutItem) -> Option<LayoutItem> {
    if let LayoutItem::Group(id) = item
        && let Some(first) = find_group(layout, id).and_then(|g| g.items.first())
    {
        return Some(first.clone());
    }
    let parent = parent_of(layout, item);
    let list = match &parent {
        Parent::Nowhere => return None,
        Parent::Top => children_of(layout, None),
        Parent::Group(id) => children_of(layout, Some(id)),
    };
    let i = list.iter().position(|x| x == item);
    let near = match i {
        Some(i) => list.get(i + 1).or(if i > 0 { list.get(i - 1) } else { None }),
        // JS: findIndex -1 → list[0] ?? list[-2] (undefined).
        None => list.first(),
    };
    if let Some(near) = near {
        return Some(near.clone());
    }
    parent.group().map(|id| LayoutItem::Group(id.to_string()))
}

pub fn with_group_title(layout: &LibraryLayout, group_id: &str, title: &str) -> LibraryLayout {
    LibraryLayout {
        groups: layout.groups.iter().map(|g| if g.id == group_id { CourseGroup { title: title.to_string(), ..g.clone() } } else { g.clone() }).collect(),
        order: layout.order.clone(),
    }
}

// --- collapse state (per device): keys of collapsed courses, groups and units --------------------------------------

pub mod collapse_key {
    pub fn course(course_id: &str) -> String {
        format!("course:{course_id}")
    }
    pub fn group(group_id: &str) -> String {
        format!("group:{group_id}")
    }
    pub fn unit(course_id: &str, unit_id: &str) -> String {
        format!("unit:{course_id}/{unit_id}")
    }
}

/// Every collapsible key of the library (groups, courses and units).
pub fn all_collapse_keys(layout: &LibraryLayout, courses: &[Course]) -> Vec<String> {
    layout
        .groups
        .iter()
        .map(|g| collapse_key::group(&g.id))
        .chain(courses.iter().map(|c| collapse_key::course(&c.id)))
        .chain(courses.iter().flat_map(|c| c.units.iter().map(|u| collapse_key::unit(&c.id, &u.id))))
        .collect()
}
