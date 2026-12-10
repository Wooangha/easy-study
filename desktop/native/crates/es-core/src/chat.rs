//! The chat of a lecture (DESIGN §13, §15; web/src/lib/chatWindow.ts and the pure parts of MessageList.tsx,
//! ChatPanel.tsx, ChatHistory.tsx and format.ts): which messages are rendered (a long session shows only its last ones),
//! what each row of the list is (a message with its retry offers, a marker where the session's LLM changed), what an
//! answer and a priming card show, the context line of a question, and the panel's empty states. The texts are the
//! app's (es_i18n): here only which one.

use std::collections::HashSet;

use crate::types::{ChatMessage, ContextInfo, DigestInfo, LlmSwitch, MessageKind, MessageRole, MessageStatus, Recovery};

/// The optimistic messages shown until the server's `start` event names the real ones.
pub const PENDING_USER_ID: &str = "pending-user";
pub const PENDING_ASSISTANT_ID: &str = "pending-assistant";

fn failed(status: MessageStatus) -> bool {
    matches!(status, MessageStatus::Error | MessageStatus::Aborted)
}

// ---------------------------------------------------------------------------
// The window of rendered messages (DESIGN §15): every answer with KaTeX costs layout, so a long session shows its last
// messages and older ones behind "이전 메시지 보기".
// ---------------------------------------------------------------------------

/// Messages rendered when a session opens, and how many more each "이전 메시지 보기" shows.
pub const CHAT_WINDOW: usize = 20;
/// The list keeps following new content while it is scrolled this close to the bottom (px).
pub const STICK_THRESHOLD_PX: f64 = 80.;
/// A jump to a message that never appears (the session never shows it) is dropped after this long.
pub const SCROLL_TO_GIVE_UP_MS: u64 = 10_000;
/// How long the message jumped to keeps its outline.
pub const TARGET_FLASH_MS: u64 = 2000;

fn is_answer(m: Option<&ChatMessage>) -> bool {
    m.is_some_and(|m| m.role == MessageRole::Assistant)
}

/// The first message to render to show (at least) the last `limit`. The window never starts with an answer whose
/// question is hidden: it moves back to that question.
pub fn chat_window_start(messages: &[ChatMessage], limit: usize) -> usize {
    let mut start = messages.len().saturating_sub(limit);
    while start > 0 && is_answer(messages.get(start)) {
        start -= 1;
    }
    start
}

/// The first message to render so that message `index` is shown (a jump to a Q&A from a question marker, DESIGN §25):
/// `index` itself (clamped to the list), moved back to its question when it is an answer.
pub fn window_start_for(messages: &[ChatMessage], index: usize) -> usize {
    let mut start = index.min(messages.len().saturating_sub(1));
    while start > 0 && is_answer(messages.get(start)) {
        start -= 1;
    }
    start
}

/// The window's limit that renders message `index` (messages.len() - window_start_for).
pub fn limit_to_show(messages: &[ChatMessage], index: usize) -> usize {
    messages.len() - window_start_for(messages, index)
}

/// The LLM switch (its index) to show at the top of a window starting at `start` > 0: the newest one that happened
/// before the first rendered message (before any message, or after a hidden one), so the window says which LLM its
/// first messages came from. Older hidden switches show in place once the window grows.
pub fn switch_at_window_start(switches: &[LlmSwitch], messages: &[ChatMessage], start: usize) -> Option<usize> {
    let hidden: HashSet<&str> = messages[..start.min(messages.len())].iter().map(|m| m.id.as_str()).collect();
    switches.iter().rposition(|s| s.after_message_id.as_deref().is_none_or(|id| hidden.contains(id)))
}

/// The rendered window of a session and its "이전 메시지 보기" buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatWindow {
    /// The first rendered message.
    pub start: usize,
    /// Where the window starts after one more "이전 메시지 보기".
    pub next_start: usize,
}

impl ChatWindow {
    /// The window showing (at least) the last `limit` messages (CHAT_WINDOW when a session opens or a question is sent).
    pub fn new(messages: &[ChatMessage], limit: usize) -> Self {
        ChatWindow { start: chat_window_start(messages, limit), next_start: chat_window_start(messages, limit.saturating_add(CHAT_WINDOW)) }
    }

    /// "이전 메시지 보기": how many messages one click adds; None when every message is rendered.
    pub fn older(&self) -> Option<usize> {
        (self.start > 0).then(|| self.start - self.next_start)
    }

    /// "모두 보기": the hidden messages, while one click does not show them all.
    pub fn all(&self) -> Option<usize> {
        (self.start > 0 && self.next_start > 0).then_some(self.start)
    }

    /// The limit after a click on "이전 메시지 보기" (`all`: "모두 보기") in a session of `len` messages.
    pub fn limit_after(&self, len: usize, all: bool) -> usize {
        if all { len } else { len - self.next_start }
    }
}

// ---------------------------------------------------------------------------
// The rows of the message list
// ---------------------------------------------------------------------------

/// One row of the message list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRow {
    /// "여기부터 Codex · gpt-5.5": where the session's LLM changed (the index of the switch).
    Switch(usize),
    Message(MessageRow),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageRow {
    /// The message's index.
    pub index: usize,
    /// A question (or a priming card): the status of the answer paired with it; None while it has none.
    pub pair_status: Option<MessageStatus>,
    /// A failed or stopped answer: the question (its index) 다시 시도 asks again, with its attachments.
    pub retry: Option<usize>,
    /// The last priming answer failed or stopped: offer to feed the deck again.
    pub retry_prime: bool,
}

/// The rows of a session's list from message `start` on (ChatWindow): the messages, each paired with its answer's
/// status and its retry offers, and a marker after the message each LLM switch followed (or before the first message).
/// A window starting later is headed by the newest hidden switch (switch_at_window_start). 다시 시도 needs nothing
/// running; `prime_retry` = offers_prime_retry. (A session without messages shows the panel's empty state instead.)
pub fn chat_rows(messages: &[ChatMessage], switches: &[LlmSwitch], start: usize, running: bool, prime_retry: bool) -> Vec<ChatRow> {
    let last_prime_answer = messages.iter().rposition(|m| m.role == MessageRole::Assistant && m.kind == MessageKind::Prime);
    let switches_after = |rows: &mut Vec<ChatRow>, after: Option<&str>| {
        rows.extend(switches.iter().enumerate().filter(|(_, s)| s.after_message_id.as_deref() == after).map(|(i, _)| ChatRow::Switch(i)));
    };
    let mut rows = Vec::new();
    if start == 0 {
        switches_after(&mut rows, None);
    } else if let Some(i) = switch_at_window_start(switches, messages, start) {
        rows.push(ChatRow::Switch(i));
    }
    let mut last_user: Option<usize> = None;
    for (i, m) in messages.iter().enumerate() {
        if m.role == MessageRole::User {
            last_user = Some(i);
        }
        if i < start {
            continue;
        }
        let pair_status = match messages.get(i + 1) {
            Some(next) if m.role == MessageRole::User && next.role == MessageRole::Assistant && next.kind == m.kind => Some(next.status),
            _ => None,
        };
        let retry = if !running && m.role == MessageRole::Assistant && m.kind == MessageKind::Question && failed(m.status) {
            last_user.filter(|&u| messages[u].kind == MessageKind::Question)
        } else {
            None
        };
        let retry_prime = prime_retry && Some(i) == last_prime_answer && failed(m.status);
        rows.push(ChatRow::Message(MessageRow { index: i, pair_status, retry, retry_prime }));
        switches_after(&mut rows, Some(&m.id));
    }
    rows
}

// ---------------------------------------------------------------------------
// An answer, a priming card, the context line
// ---------------------------------------------------------------------------

/// What an answer shows besides its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnswerView {
    /// The 복사 button: a finished answer with text.
    pub copy: bool,
    /// The duration in the header's meta line (not while streaming).
    pub duration: bool,
    pub body: AnswerBody,
    /// Under the body while this client streams it.
    pub live: Option<LiveLine>,
    pub note: Option<AnswerNote>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerBody {
    /// The Markdown; `streaming` = still coming in here.
    Text { streaming: bool },
    /// No text yet while this client streams it (the dots and a word).
    Waiting(Waiting),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// 요청하는 중 (the optimistic answer before the server's `start`).
    Requesting,
    /// 슬라이드를 읽는 중 (a priming answer).
    ReadingSlides,
    /// 생각하는 중.
    Thinking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveLine {
    /// 멈추는 중.
    Stopping,
    /// The turn's latest status line (the live status text).
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerNote {
    /// Still streaming, but not in this client (another device or an interrupted server).
    UnfinishedElsewhere,
    /// The answer failed (with ChatMessage.error).
    Failed,
    /// The answer was stopped.
    Aborted,
}

/// What answer `m` shows: `live` = this client streams it, `live_status` = the turn has a status line, `stopping` =
/// stop was asked for.
pub fn answer_view(m: &ChatMessage, live: bool, live_status: bool, stopping: bool) -> AnswerView {
    let streaming = m.status == MessageStatus::Streaming;
    let has_text = !m.text.is_empty();
    let body = if has_text {
        AnswerBody::Text { streaming: live && streaming }
    } else if streaming && live {
        AnswerBody::Waiting(if m.id == PENDING_ASSISTANT_ID {
            Waiting::Requesting
        } else if m.kind == MessageKind::Prime {
            Waiting::ReadingSlides
        } else {
            Waiting::Thinking
        })
    } else {
        AnswerBody::Empty
    };
    let note = match m.status {
        MessageStatus::Streaming if !live => Some(AnswerNote::UnfinishedElsewhere),
        MessageStatus::Error => Some(AnswerNote::Failed),
        MessageStatus::Aborted => Some(AnswerNote::Aborted),
        _ => None,
    };
    AnswerView {
        copy: !streaming && has_text,
        duration: m.duration_ms.is_some() && !streaming,
        body,
        live: (streaming && live && (live_status || stopping)).then_some(if stopping { LiveLine::Stopping } else { LiveLine::Status }),
        note,
    }
}

/// A priming card's title (each with the slide count).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimeTitle {
    /// 전체 슬라이드 N장을 전달하는 중.
    Sending,
    /// … 전달했어요.
    Sent,
    /// … 전달하지 못했어요.
    Failed,
    /// … 전달이 중단됐어요.
    Aborted,
    /// No answer saved (an interrupted server): nothing says the deck arrived.
    Unknown,
}

/// The icon before a priming card's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimeIcon {
    Deck,
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimeTone {
    Normal,
    Failed,
    Aborted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimeCard {
    pub title: PrimeTitle,
    pub icon: PrimeIcon,
    pub tone: PrimeTone,
    /// The deck reached the model (its answer completed): only then are the context details listed.
    pub delivered: bool,
}

/// A priming card from the status of its answer (format.ts primeCardState); `pending` = the optimistic message, or one
/// without a context yet.
pub fn prime_card_state(pending: bool, answer_status: Option<MessageStatus>) -> PrimeCard {
    let card = |title, icon, tone, delivered| PrimeCard { title, icon, tone, delivered };
    if pending || answer_status == Some(MessageStatus::Streaming) {
        return card(PrimeTitle::Sending, PrimeIcon::Deck, PrimeTone::Normal, false);
    }
    match answer_status {
        Some(MessageStatus::Complete) => card(PrimeTitle::Sent, PrimeIcon::Deck, PrimeTone::Normal, true),
        Some(MessageStatus::Error) => card(PrimeTitle::Failed, PrimeIcon::Failed, PrimeTone::Failed, false),
        Some(MessageStatus::Aborted) => card(PrimeTitle::Aborted, PrimeIcon::Stopped, PrimeTone::Aborted, false),
        _ => card(PrimeTitle::Unknown, PrimeIcon::Deck, PrimeTone::Aborted, false),
    }
}

/// The priming card of user message `m` from the status of its answer: the optimistic message, or one without a
/// context yet, is still sending.
pub fn prime_card(m: &ChatMessage, answer_status: Option<MessageStatus>) -> PrimeCard {
    prime_card_state(m.id == PENDING_USER_ID || m.context.is_none(), answer_status)
}

/// One chip of a question's context line (the icon goes by the variant).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextChip {
    /// Why a new conversation was started (with a tooltip).
    Recovered(Recovery),
    /// A new version of the PDF: a new conversation with the new deck (with a tooltip).
    DeckUpdated,
    /// The session's LLM was changed: a new conversation on it (with a tooltip).
    Switched,
    /// 새 대화로 이어감.
    Rollover,
    /// 전체 슬라이드 전달.
    Primed,
    /// Overview contact sheets attached.
    Overview(u32),
    /// "p.7 첨부": the slides attached, ascending.
    Attached(Vec<u32>),
    /// "p.6·8 이미 전달됨", ascending.
    Reused(Vec<u32>),
    /// "첨부 2개" (with a tooltip).
    Attachments(u32),
    /// "메모 N개" given to the tutor (with a tooltip).
    Memos(u32),
}

/// What was sent to the LLM for a turn, one chip each (format.ts describeContext). A recovery, an LLM switch or a new
/// deck is a forced rollover: its chip replaces the plain 새 대화 one.
pub fn describe_context(ctx: Option<&ContextInfo>) -> Vec<ContextChip> {
    let Some(ctx) = ctx else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(r) = ctx.recovered_from {
        out.push(ContextChip::Recovered(r));
    } else if ctx.switched || ctx.deck_updated {
        if ctx.deck_updated {
            out.push(ContextChip::DeckUpdated);
        }
        if ctx.switched {
            out.push(ContextChip::Switched);
        }
    } else if ctx.rollover {
        out.push(ContextChip::Rollover);
    }
    if ctx.primed {
        out.push(ContextChip::Primed);
    }
    if ctx.overview_images > 0 {
        out.push(ContextChip::Overview(ctx.overview_images));
    }
    let sorted = |slides: &[u32]| {
        let mut s = slides.to_vec();
        s.sort_unstable();
        s
    };
    if !ctx.attached_slides.is_empty() {
        out.push(ContextChip::Attached(sorted(&ctx.attached_slides)));
    }
    if !ctx.reused_slides.is_empty() {
        out.push(ContextChip::Reused(sorted(&ctx.reused_slides)));
    }
    if let Some(n) = ctx.attachments.filter(|&n| n > 0) {
        out.push(ContextChip::Attachments(n));
    }
    if let Some(n) = ctx.memos.filter(|&n| n > 0) {
        out.push(ContextChip::Memos(n));
    }
    out
}

/// The details under a priming card: what was attached besides the deck, once it reached the model.
pub fn prime_card_details(ctx: Option<&ContextInfo>, card: &PrimeCard) -> Vec<ContextChip> {
    if !card.delivered {
        return Vec::new();
    }
    describe_context(ctx).into_iter().filter(|c| *c != ContextChip::Primed).collect()
}

// ---------------------------------------------------------------------------
// The panel
// ---------------------------------------------------------------------------

/// What the chat shows while its session has no messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatEmpty {
    /// A session is being made (a spinner).
    Creating,
    /// No session yet: the intro, the course note, 세션 시작 with the LLM for new chats (or why there is none), the tips.
    Start,
    /// The session is chosen but not loaded yet.
    LoadingSession,
    /// The session was never fed the deck: 전체 슬라이드 전달.
    NotPrimed,
    /// 질문을 입력하세요.
    TypeQuestion,
}

/// The empty state: `session_primed` = the open session's `primed` once it is loaded.
pub fn chat_empty(creating: bool, has_session_id: bool, session_primed: Option<bool>, running: bool) -> ChatEmpty {
    if creating {
        ChatEmpty::Creating
    } else if !has_session_id {
        ChatEmpty::Start
    } else {
        match session_primed {
            None => ChatEmpty::LoadingSession,
            Some(false) if !running => ChatEmpty::NotPrimed,
            _ => ChatEmpty::TypeQuestion,
        }
    }
}

/// A question would have to make a session but no LLM can (the composer is disabled with the providers' problem, or
/// 사용할 수 있는 LLM이 없어요).
pub fn needs_llm(has_session: bool, running: bool, has_choice: bool) -> bool {
    !has_session && !running && !has_choice
}

/// A failed or stopped priming may be tried again: the session is loaded, not primed, and nothing runs.
pub fn offers_prime_retry(session_primed: Option<bool>, running: bool) -> bool {
    session_primed == Some(false) && !running
}

/// The 정리본 tab's badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigestTabBadge {
    /// The hourglass and "done/total".
    Running { done: u32, total: u32 },
    /// Slides are missing (a new deck version changed some, or the run failed or stopped with some made).
    Partial,
    /// The check mark.
    Done,
}

/// The 정리본 tab's badge of a digest; None while it is unknown or there is nothing to say.
pub fn digest_tab_badge(info: Option<&DigestInfo>) -> Option<DigestTabBadge> {
    let info = info?;
    match info.status.as_str() {
        "running" => Some(DigestTabBadge::Running { done: info.done, total: info.total }),
        "ready" if info.done < info.total => Some(DigestTabBadge::Partial),
        "ready" => Some(DigestTabBadge::Done),
        "aborted" | "error" if !info.slides.is_empty() => Some(DigestTabBadge::Partial),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// The lecture's chats (대화 기록, 새 대화)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryTitle {
    /// 불러오는 중.
    Loading,
    /// 대화 기록이 없어요.
    NoHistory,
    /// 대화 기록 (N개).
    Count(usize),
}

/// The 대화 기록 button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryButton {
    pub title: HistoryTitle,
    pub enabled: bool,
    /// The count on the button (two chats or more).
    pub badge: Option<usize>,
}

/// The 대화 기록 button for the lecture's `sessions` (None while they load).
pub fn history_button(sessions: Option<usize>) -> HistoryButton {
    let count = sessions.unwrap_or(0);
    let title = match sessions {
        None => HistoryTitle::Loading,
        Some(0) => HistoryTitle::NoHistory,
        Some(n) => HistoryTitle::Count(n),
    };
    HistoryButton { title, enabled: count > 0, badge: (count > 1).then_some(count) }
}

/// Why 새 대화's 시작 is disabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartBlocked {
    /// A turn runs or a session is being made.
    Running,
    /// No LLM for new chats (the providers' problem, or 사용할 수 있는 LLM이 없어요).
    NoLlm,
}

pub fn start_blocked(running: bool, creating: bool, has_choice: bool) -> Option<StartBlocked> {
    if running || creating {
        Some(StartBlocked::Running)
    } else if !has_choice {
        Some(StartBlocked::NoLlm)
    } else {
        None
    }
}
