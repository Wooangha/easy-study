//! Units (섹션) of a course (shared/courseUnits.ts): named, collapsible sections of its lecture list. A course keeps
//! its full lecture order in `doc_ids`; its units list parts of it. In normal form a lecture is in at most one unit,
//! units list only lectures of the course, and `doc_ids` is the lectures in no unit ("loose", shown first without a
//! header), then each unit's lectures in unit order.

use std::collections::{HashMap, HashSet};

use crate::types::CourseUnit;

/// Most units a course can have.
pub const MAX_UNITS: usize = 100;

/// A lecture list and its units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitsShape {
    pub doc_ids: Vec<String>,
    pub units: Vec<CourseUnit>,
}

/// The normal form: each unit keeps the lectures of `doc_ids` it lists, in its own order (a lecture listed by two
/// units stays in the first), and `doc_ids` becomes the loose lectures (in their order) followed by the units'.
pub fn normalize_units(doc_ids: &[String], units: &[CourseUnit]) -> UnitsShape {
    let in_course: HashSet<&str> = doc_ids.iter().map(String::as_str).collect();
    let mut placed: HashSet<&str> = HashSet::new();
    let next: Vec<CourseUnit> = units
        .iter()
        .map(|unit| {
            let mut ids = Vec::new();
            for id in &unit.doc_ids {
                if !in_course.contains(id.as_str()) || !placed.insert(id.as_str()) {
                    continue;
                }
                ids.push(id.clone());
            }
            CourseUnit { id: unit.id.clone(), title: unit.title.clone(), doc_ids: ids }
        })
        .collect();
    let mut all: Vec<String> = doc_ids.iter().filter(|id| !placed.contains(id.as_str())).cloned().collect();
    all.extend(next.iter().flat_map(|u| u.doc_ids.iter().cloned()));
    UnitsShape { doc_ids: all, units: next }
}

/// The units after the lecture list became `doc_ids` without saying where its lectures go: each unit keeps the
/// lectures it had that are still listed, in the order of `doc_ids`; lectures new to the course are loose.
pub fn units_by_membership(doc_ids: &[String], units: &[CourseUnit]) -> UnitsShape {
    // Each id's position; the last one when it is listed twice, as the TypeScript's Map keeps.
    let mut position: HashMap<&str, usize> = HashMap::new();
    for (i, id) in doc_ids.iter().enumerate() {
        position.insert(id.as_str(), i);
    }
    let kept: Vec<CourseUnit> = units
        .iter()
        .map(|unit| {
            let mut ids: Vec<String> = unit.doc_ids.iter().filter(|id| position.contains_key(id.as_str())).cloned().collect();
            ids.sort_by_key(|id| position.get(id.as_str()).copied().unwrap_or(0));
            CourseUnit { doc_ids: ids, ..unit.clone() }
        })
        .collect();
    normalize_units(doc_ids, &kept)
}

/// The unit a lecture is in (None: in none).
pub fn unit_of<'a>(units: &'a [CourseUnit], doc_id: &str) -> Option<&'a CourseUnit> {
    units.iter().find(|u| u.doc_ids.iter().any(|id| id == doc_id))
}

/// The lectures in no unit, in order.
pub fn loose_doc_ids(doc_ids: &[String], units: &[CourseUnit]) -> Vec<String> {
    let in_units: HashSet<&str> = units.iter().flat_map(|u| u.doc_ids.iter().map(String::as_str)).collect();
    doc_ids.iter().filter(|id| !in_units.contains(id.as_str())).cloned().collect()
}

/// Same units: ids, titles and lectures in the same order.
pub fn same_units(a: &[CourseUnit], b: &[CourseUnit]) -> bool {
    a == b
}
