//! The top bar's lecture picker (web/src/lib/lecturePicker.ts): the lectures grouped by course in library order, a
//! search over the lecture and course names, the course neighbours of the open lecture (‹ ›), and the lectures opened
//! last on this device.

use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;

use crate::layout::layout_entries;
use crate::types::{Course, DocMeta, LibraryLayout};

#[derive(Clone, Debug, PartialEq)]
pub struct PickerCourse {
    pub id: String,
    /// "그룹 › 과목" for a grouped course.
    pub label: String,
    pub lectures: Vec<DocMeta>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerModel {
    pub courses: Vec<PickerCourse>,
    /// Lectures in no course (all of them when there are no courses).
    pub uncategorized: Vec<DocMeta>,
    /// Where a lecture sits: the index of its course in `courses` and its 1-based place there.
    pub place: HashMap<String, (usize, usize)>,
}

impl PickerModel {
    /// The courses in library order with their lectures in course order (a lecture listed by two courses — a data
    /// error — shows under the first one created), then the lectures in no course.
    pub fn new(docs: &[DocMeta], courses: &[Course], layout: &LibraryLayout) -> PickerModel {
        let by_id: HashMap<&str, &DocMeta> = docs.iter().map(|d| (d.id.as_str(), d)).collect();
        let mut owner: HashMap<&str, &str> = HashMap::new();
        for course in courses {
            for id in &course.doc_ids {
                owner.entry(id.as_str()).or_insert(course.id.as_str());
            }
        }
        let mut place = HashMap::new();
        let shown: Vec<PickerCourse> = layout_entries(layout, courses)
            .into_iter()
            .enumerate()
            .map(|(at, entry)| {
                let lectures: Vec<DocMeta> = entry
                    .course
                    .doc_ids
                    .iter()
                    .filter(|id| owner.get(id.as_str()) == Some(&entry.course.id.as_str()))
                    .filter_map(|id| by_id.get(id.as_str()).map(|d| (*d).clone()))
                    .collect();
                for (i, d) in lectures.iter().enumerate() {
                    place.insert(d.id.clone(), (at, i + 1));
                }
                PickerCourse { id: entry.course.id.clone(), label: entry.label(), lectures }
            })
            .collect();
        let uncategorized = docs.iter().filter(|d| !place.contains_key(&d.id)).cloned().collect();
        PickerModel { courses: shown, uncategorized, place }
    }

    /// The course a lecture is in and its 1-based place there.
    pub fn place_of(&self, doc_id: &str) -> Option<(&PickerCourse, usize)> {
        self.place.get(doc_id).map(|&(c, i)| (&self.courses[c], i))
    }

    /// The lecture's course and the lectures before and after it there (None: in no course).
    pub fn neighbours(&self, doc_id: &str) -> Option<Neighbours<'_>> {
        let (course, index) = self.place_of(doc_id)?;
        Some(Neighbours {
            course,
            index,
            total: course.lectures.len(),
            prev: index.checked_sub(2).and_then(|i| course.lectures.get(i)),
            next: course.lectures.get(index),
        })
    }

    /// The lectures whose title or course name contains every word of the query (any order, case-insensitive): those
    /// whose title starts with the query first, then the title matches, then the course-only matches; library order
    /// within.
    pub fn search(&self, query: &str) -> Vec<LectureMatch<'_>> {
        let whole = fold(query);
        let whole = whole.trim();
        let words: Vec<&str> = whole.split(' ').filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let all = self
            .courses
            .iter()
            .flat_map(|c| c.lectures.iter().map(move |d| (d, Some(c))))
            .chain(self.uncategorized.iter().map(|d| (d, None)));
        let mut ranked: Vec<(u8, usize, LectureMatch)> = Vec::new();
        for (order, (doc, course)) in all.enumerate() {
            let title = fold(&doc.title);
            let place = fold(course.map(|c| c.label.as_str()).unwrap_or(""));
            if !words.iter().all(|w| title.contains(w) || place.contains(w)) {
                continue;
            }
            let ranges = merge_ranges(words.iter().flat_map(|w| occurrences(&title, w)).collect());
            let rank = if title.starts_with(whole) {
                0
            } else if !ranges.is_empty() {
                1
            } else {
                2
            };
            ranked.push((rank, order, LectureMatch { doc, course, ranges }));
        }
        ranked.sort_by_key(|(rank, order, _)| (*rank, *order));
        ranked.into_iter().map(|(_, _, m)| m).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Neighbours<'a> {
    pub course: &'a PickerCourse,
    /// 1-based place of the lecture in its course.
    pub index: usize,
    pub total: usize,
    pub prev: Option<&'a DocMeta>,
    pub next: Option<&'a DocMeta>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LectureMatch<'a> {
    pub doc: &'a DocMeta,
    pub course: Option<&'a PickerCourse>,
    /// [start, end) of the title to highlight, in characters.
    pub ranges: Vec<(usize, usize)>,
}

/// A lecture title often starts with its own number ("1. Introduction", "L5-Parsing"): no course number before it.
/// (`/^\s*[A-Za-z]{0,3}\d+(?:[.\-_):\s]|$)/`.)
pub fn title_has_number(title: &str) -> bool {
    let rest = title.trim_start();
    let letters = rest.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    // A regex would back off to fewer letters, but a digit never follows a letter it gave back.
    if letters > 3 {
        return false;
    }
    let rest = &rest[letters..];
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    match rest[digits..].chars().next() {
        None => true,
        Some(c) => matches!(c, '.' | '-' | '_' | ')' | ':') || c.is_whitespace(),
    }
}

/// For matching: compatibility forms folded, lower case, spaces collapsed.
fn fold(s: &str) -> String {
    let lower = s.nfkc().collect::<String>().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut space = false;
    for c in lower.chars() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

/// Every [start, end) of `word` in `text`, in characters.
fn occurrences(text: &str, word: &str) -> Vec<(usize, usize)> {
    let len = word.chars().count();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(word) {
        let byte = from + at;
        let start = text[..byte].chars().count();
        out.push((start, start + len));
        from = byte + word.len();
    }
    out
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    ranges.sort_by_key(|r| r.0);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
            _ => out.push(r),
        }
    }
    out
}

/// The title cut into plain and highlighted parts (ranges from `search`).
pub fn highlight_parts(title: &str, ranges: &[(usize, usize)]) -> Vec<(String, bool)> {
    // Folding can change the length (a compatibility character): then nothing is highlighted rather than the wrong part.
    let chars: Vec<char> = title.chars().collect();
    if fold(title).chars().count() != chars.len() {
        return vec![(title.to_string(), false)];
    }
    let mut parts = Vec::new();
    let mut at = 0;
    for &(start, end) in ranges {
        if start > at {
            parts.push((chars[at..start].iter().collect(), false));
        }
        parts.push((chars[start..end].iter().collect(), true));
        at = end;
    }
    if at < chars.len() {
        parts.push((chars[at..].iter().collect(), false));
    }
    parts
}

/// The lectures opened last on this device, newest first.
pub const MAX_RECENT_DOCS: usize = 8;

/// `id` opened: to the front, once, at most MAX_RECENT_DOCS.
pub fn push_recent(recent: &[String], id: &str) -> Vec<String> {
    std::iter::once(id.to_string()).chain(recent.iter().filter(|r| *r != id).cloned()).take(MAX_RECENT_DOCS).collect()
}

/// The recent lectures that still exist, at most `n`.
pub fn recent_lectures<'a>(recent: &[String], docs: &'a [DocMeta], n: usize) -> Vec<&'a DocMeta> {
    recent.iter().filter_map(|id| docs.iter().find(|d| &d.id == id)).take(n).collect()
}
