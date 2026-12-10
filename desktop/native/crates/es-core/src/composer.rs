//! The question box under the chat (web/src/components/Composer.tsx): the slides a question is about, the student's
//! memos it carries, its placeholder, what Enter sends, and when its buttons work. The texts are the app's (es_i18n
//! chat.composer): here only which one.

use crate::attachments::{Chip, DefaultQuestion, default_question, is_uploading, ready_attachments};
use crate::memo_list::js_space;
use crate::types::{MAX_ATTACHMENTS, MemoSummary};

/// The composer grows with its text up to this height (px), then scrolls.
pub const MAX_TEXTAREA_PX: f64 = 220.;

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

/// The slides fed with a question about `target` with ±`neighbors` (`from`..=`to`, inside the deck).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideRange {
    pub from: u32,
    pub to: u32,
}

impl SlideRange {
    pub fn new(target: u32, neighbors: u32, page_count: u32) -> Self {
        SlideRange { from: target.saturating_sub(neighbors).max(1), to: target.saturating_add(neighbors).min(page_count) }
    }

    /// More than one slide: the target chip shows "±N" and its title " (p.6–8도 함께 전달)" (chat.composer.withNeighbors).
    pub fn spans(&self) -> bool {
        self.to > self.from
    }

    pub fn contains(&self, slide: u32) -> bool {
        (self.from..=self.to).contains(&slide)
    }
}

/// "메모 N개 포함" (DESIGN §25): the memos on the question's slides given to the tutor (튜터에게 보이기 on, not blank).
/// Counted only while the device's switch is on; 0 = no chip.
pub fn memos_for_tutor(memos: &[MemoSummary], range: SlideRange) -> usize {
    memos.iter().filter(|m| m.tutor && range.contains(m.slide) && !js_trim(&m.text).is_empty()).count()
}

/// The composer's placeholder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placeholder {
    /// Why nothing can be sent (the providers' problem, 사용할 수 있는 LLM이 없어요).
    Disabled,
    /// 답변을 기다리는 중… (placeholderRunning).
    Running,
    /// "첨부 N개 · 비워 두면 “…”": what Enter asks about the chips.
    Attachments { count: usize, question: DefaultQuestion },
    /// "p.N에 대해 질문하세요": a touch screen's (no Enter / Shift+Enter to explain).
    Touch(u32),
    /// "p.N에 대해 질문하세요 · Enter 전송 · Shift+Enter 줄바꿈".
    Slide(u32),
}

pub fn placeholder(disabled: bool, running: bool, chips: &[Chip], touch: bool, target: u32) -> Placeholder {
    if disabled {
        Placeholder::Disabled
    } else if running {
        Placeholder::Running
    } else if !chips.is_empty() {
        let kinds: Vec<_> = chips.iter().map(|c| c.kind).collect();
        Placeholder::Attachments { count: chips.len(), question: default_question(&kinds) }
    } else if touch {
        Placeholder::Touch(target)
    } else {
        Placeholder::Slide(target)
    }
}

/// The question Enter (or a quick prompt) sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question<'a> {
    /// The text, trimmed.
    Text(&'a str),
    /// Only attachments: ask about them (es_i18n's text of the DefaultQuestion).
    Default(DefaultQuestion),
}

/// What sending `value` does (`from_composer`: Enter or the send button, not a quick prompt; `blocked`: a turn runs or
/// nothing can be sent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendPlan<'a> {
    Nothing,
    /// The toast 첨부한 이미지를 올리는 중이에요 … (stillUploading).
    StillUploading,
    /// Send it; from the composer its text is cleared (and put back by text_after_refusal if the question is refused).
    Ask(Question<'a>),
}

pub fn send_plan<'a>(value: &'a str, from_composer: bool, blocked: bool, chips: &[Chip]) -> SendPlan<'a> {
    if blocked {
        return SendPlan::Nothing;
    }
    if is_uploading(chips) {
        return SendPlan::StillUploading;
    }
    let text = js_trim(value);
    if !text.is_empty() {
        return SendPlan::Ask(Question::Text(text));
    }
    let ready = ready_attachments(chips);
    if from_composer && !ready.is_empty() {
        let kinds: Vec<_> = ready.iter().map(|a| a.kind).collect();
        return SendPlan::Ask(Question::Default(default_question(&kinds)));
    }
    SendPlan::Nothing
}

/// The composer's text after a question it sent (`sent`) never reached the server: what was typed meanwhile, else the
/// question again.
pub fn text_after_refusal<'a>(current: &'a str, sent: &'a str) -> &'a str {
    if current.is_empty() { sent } else { current }
}

/// The send button works: nothing runs, nothing uploads, and there is text or a ready attachment.
pub fn send_enabled(blocked: bool, text: &str, chips: &[Chip]) -> bool {
    !blocked && !is_uploading(chips) && (!js_trim(text).is_empty() || !ready_attachments(chips).is_empty())
}

/// The 📎 button: off while nothing can be sent or the composer is full (its title then names the limit:
/// chat.attachments.limit(MAX_ATTACHMENTS, 0)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttachButton {
    pub enabled: bool,
    pub full: bool,
}

pub fn attach_button(disabled: bool, chips: &[Chip]) -> AttachButton {
    let full = chips.len() >= MAX_ATTACHMENTS;
    AttachButton { enabled: !disabled && !full, full }
}
