//! What the LLM really gets about the earlier lectures of a course (DESIGN §12; web/src/lib/courseContext.ts): the
//! lecture summary of each earlier lecture whose 정리본 is finished, only the title of the others; CLI providers can
//! also open the other lectures' files. The chat's empty state and course badge say so (es_i18n chat.course).

use crate::types::{Course, DocMeta, ProviderInfo};

/// The lectures before one in its course and the state of their summaries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EarlierLectures<'a> {
    /// Lectures before this one in the course.
    pub total: usize,
    /// Earlier lectures with a finished digest (their summary is sent).
    pub with_summary: usize,
    /// Earlier lectures whose digest is being made right now.
    pub running: usize,
    /// Earlier ready lectures without a finished digest that could be digested now (이전 강의 정리본 만들기).
    pub missing: Vec<&'a DocMeta>,
}

/// The lectures of `course` before position `index` (1-based) and the state of their summaries (`docs`: the library;
/// lectures it lacks count only in `total`).
pub fn earlier_lectures<'a>(course: &Course, index: usize, docs: &'a [DocMeta]) -> EarlierLectures<'a> {
    let earlier = &course.doc_ids[..index.saturating_sub(1).min(course.doc_ids.len())];
    let mut out = EarlierLectures { total: earlier.len(), ..EarlierLectures::default() };
    for id in earlier {
        let Some(d) = docs.iter().find(|d| d.id == *id) else { continue };
        if d.digest_status == "ready" {
            out.with_summary += 1;
        } else if d.digest_status == "running" {
            out.running += 1;
        } else if d.status == "ready" {
            out.missing.push(d);
        }
    }
    out
}

/// Whether the provider can open files (the CLI agents); API providers only get the text sent to them.
pub fn can_open_files(providers: &[ProviderInfo], id: &str) -> bool {
    match providers.iter().find(|p| p.id == id) {
        Some(p) => p.kind == "cli",
        None => matches!(id, "claude-code" | "codex" | "agy"),
    }
}

/// The sentence about the course in the chat's empty state (after a folder icon), each with the course's title and
/// the lecture's position. All but First end with chat.course.opensFiles when `opens_files`; NoSummaries and
/// SomeSummaries also with summariesLater before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourseSentence {
    /// The first lecture of the course.
    First,
    AllSummaries { total: usize, opens_files: bool },
    NoSummaries { total: usize, running: usize, opens_files: bool },
    SomeSummaries { total: usize, with_summary: usize, running: usize, opens_files: bool },
}

pub fn course_sentence(earlier: &EarlierLectures, opens_files: bool) -> CourseSentence {
    let EarlierLectures { total, with_summary, running, .. } = *earlier;
    if total == 0 {
        CourseSentence::First
    } else if with_summary == total {
        CourseSentence::AllSummaries { total, opens_files }
    } else if with_summary == 0 {
        CourseSentence::NoSummaries { total, running, opens_files }
    } else {
        CourseSentence::SomeSummaries { total, with_summary, running, opens_files }
    }
}

/// The tooltip of the course badge in the chat header (with the course's title and the lecture's position).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourseBadgeTitle {
    /// badgeTitle: the lecture's position (a click opens COURSE.md).
    Position,
    /// badgeTitleSummaries: and how many earlier summaries are sent.
    Summaries { total: usize, with_summary: usize },
}

pub fn course_badge_title(earlier: &EarlierLectures) -> CourseBadgeTitle {
    if earlier.total == 0 { CourseBadgeTitle::Position } else { CourseBadgeTitle::Summaries { total: earlier.total, with_summary: earlier.with_summary } }
}
