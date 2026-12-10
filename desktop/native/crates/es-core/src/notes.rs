//! The 노트 tab (web/src/components/NotesPanel.tsx, format.ts firstLine): every Q&A of the lecture grouped by slide,
//! filtered to one slide or the focused one, each a card that opens on its own. The texts are the app's (es_i18n
//! chat.notes): here only which one.

use crate::memo_list::js_space;
use crate::types::{ChatMessage, MessageStatus, NotesResponse, SlideNotes};

/// Which slides the tab lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotesFilter {
    #[default]
    All,
    /// The focused slide (현재 슬라이드만, follows it).
    Current,
    /// One slide (opened from a slide's badge: "p.N만 보는 중" with a ✕).
    Slide(u32),
}

impl NotesFilter {
    /// The slide shown alone (`focused` = the focused slide), None for all.
    pub fn slide(self, focused: u32) -> Option<u32> {
        match self {
            NotesFilter::All => None,
            NotesFilter::Current => Some(focused),
            NotesFilter::Slide(n) => Some(n),
        }
    }
}

/// Q&As of the lecture (the 노트 tab's count, and whether 모두 펼치기 works).
pub fn note_count(notes: &NotesResponse) -> usize {
    notes.slides.iter().map(|s| s.entries.len()).sum()
}

/// What the tab's list shows (besides an error line, which the app shows above it).
#[derive(Clone, Debug, PartialEq)]
pub enum NotesBody<'a> {
    /// 불러오는 중.
    Loading,
    /// No Q&A yet (with the hint).
    Empty,
    /// "p.N에 대한 Q&A가 아직 없어요."
    NoneForSlide(u32),
    /// The slides' groups (p.N, its count, its cards).
    Groups(Vec<&'a SlideNotes>),
}

/// The list for `notes` (None until loaded) and `slide` (NotesFilter::slide); None while only the load error shows.
pub fn notes_body(notes: Option<&NotesResponse>, error: bool, slide: Option<u32>) -> Option<NotesBody<'_>> {
    let Some(notes) = notes else { return (!error).then_some(NotesBody::Loading) };
    if note_count(notes) == 0 {
        return Some(NotesBody::Empty);
    }
    let shown: Vec<&SlideNotes> = notes.slides.iter().filter(|s| slide.is_none_or(|n| s.slide == n)).collect();
    Some(if shown.is_empty() { NotesBody::NoneForSlide(slide.unwrap_or(0)) } else { NotesBody::Groups(shown) })
}

/// 모두 펼치기 / 모두 접기: `generation` counts the clicks (cards made again with the new state), `open` is the last one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Expand {
    pub open: bool,
    pub generation: u32,
}

impl Expand {
    pub fn toggled(self) -> Self {
        Expand { open: !self.open, generation: self.generation + 1 }
    }
}

/// Whether a card starts open. Cards start collapsed (an open one renders its answer); only a lone Q&A of a one-slide
/// view opens, until 모두 펼치기 / 모두 접기 decides for all.
pub fn card_open_by_default(expand: Expand, slide: Option<u32>, group_entries: usize) -> bool {
    if expand.generation == 0 { slide.is_some() && group_entries == 1 } else { expand.open }
}

/// The first line of a text (trimmed as JavaScript's trim), cut to `max` UTF-16 units with "…" (format.ts firstLine).
/// A cut never splits a character (JavaScript can leave half a surrogate pair).
pub fn first_line(text: &str, max: usize) -> String {
    let line = text.trim_matches(js_space).split('\n').next().unwrap_or_default();
    if line.encode_utf16().count() <= max {
        return line.to_string();
    }
    format!("{}…", crate::annotations::slice_utf16(line, max.saturating_sub(1)))
}

/// A card's title: "Q. " and the question's first line (at most this many UTF-16 units).
pub const QUESTION_LINE_MAX: usize = 120;

/// A question of several lines is shown whole in the open card.
pub fn multi_line(text: &str) -> bool {
    text.trim_matches(js_space).contains('\n')
}

/// What an open card shows under the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteAnswer {
    /// (답변 없음).
    Missing,
    /// The answer's Markdown.
    Complete,
    /// The Markdown so far (when there is any) and a note: failed (with its error), stopped, or not finished.
    Partial { has_text: bool, note: PartialNote },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartialNote {
    Failed,
    Aborted,
    Unfinished,
}

pub fn note_answer(answer: Option<&ChatMessage>) -> NoteAnswer {
    let Some(a) = answer else { return NoteAnswer::Missing };
    let note = match a.status {
        MessageStatus::Complete => return NoteAnswer::Complete,
        MessageStatus::Error => PartialNote::Failed,
        MessageStatus::Aborted => PartialNote::Aborted,
        MessageStatus::Streaming => PartialNote::Unfinished,
    };
    NoteAnswer::Partial { has_text: !a.text.is_empty(), note }
}
