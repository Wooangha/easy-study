//! The chat panel (es_core::chat, composer, notes, course_context): the cases of web/tests/memory.test.ts (chat
//! windowing), qa-jump.test.ts and the chat parts of ui-logic.test.ts, and the rest of MessageList.tsx, ChatPanel.tsx,
//! ChatHistory.tsx, Composer.tsx and NotesPanel.tsx.

use es_core::attachments::{Chip, DefaultQuestion};
use es_core::chat::{
    AnswerBody, AnswerNote, CHAT_WINDOW, ChatEmpty, ChatRow, ChatWindow, ContextChip, DigestTabBadge, HistoryButton, HistoryTitle, LiveLine, MessageRow,
    PENDING_ASSISTANT_ID, PENDING_USER_ID, PrimeIcon, PrimeTitle, PrimeTone, StartBlocked, Waiting, answer_view, chat_empty, chat_rows, chat_window_start,
    describe_context, digest_tab_badge, history_button, limit_to_show, needs_llm, offers_prime_retry, prime_card, prime_card_details, prime_card_state,
    start_blocked, switch_at_window_start, window_start_for,
};
use es_core::composer::{AttachButton, Placeholder, Question, SendPlan, SlideRange, attach_button, memos_for_tutor, placeholder, send_enabled, send_plan, text_after_refusal};
use es_core::course_context::{CourseBadgeTitle, CourseSentence, EarlierLectures, can_open_files, course_badge_title, course_sentence, earlier_lectures};
use es_core::notes::{Expand, NoteAnswer, NotesBody, NotesFilter, PartialNote, card_open_by_default, first_line, multi_line, note_answer, note_count, notes_body};
use es_core::types::{
    AnnotationColor, Attachment, AttachmentKind, ChatMessage, ContextInfo, Course, DigestInfo, DigestSlide, DocMeta, LlmChoice, LlmSwitch, MemoSummary, MessageKind,
    MessageRole, MessageStatus, NoteEntry, NotesResponse, ProviderInfo, Recovery, SlideNotes,
};

fn message(id: &str, role: MessageRole, kind: MessageKind, status: MessageStatus) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        role,
        text: String::new(),
        slide: 1,
        removed_from: None,
        kind,
        created_at: "2026-09-26T00:00:00.000Z".into(),
        status,
        error: None,
        context: None,
        attachments: Vec::new(),
        provider: None,
        model: None,
        effort: None,
        duration_ms: None,
        usage: None,
    }
}

fn question(id: &str) -> ChatMessage {
    message(id, MessageRole::User, MessageKind::Question, MessageStatus::Complete)
}

fn answer(id: &str, status: MessageStatus) -> ChatMessage {
    message(id, MessageRole::Assistant, MessageKind::Question, status)
}

/// n questions each with its answer: m0 (user), m1 (assistant), …
fn pairs(n: usize) -> Vec<ChatMessage> {
    (0..n * 2).map(|i| if i % 2 == 0 { question(&format!("m{i}")) } else { answer(&format!("m{i}"), MessageStatus::Complete) }).collect()
}

fn switch(after: Option<&str>) -> LlmSwitch {
    let llm = |p: &str| LlmChoice { provider: p.into(), model: String::new(), effort: None };
    LlmSwitch { at: "2026-09-29T00:00:00.000Z".into(), after_message_id: after.map(str::to_string), from: llm("claude-code"), to: llm("codex") }
}

// ---------------------------------------------------------------------------
// memory.test.ts: chat windowing
// ---------------------------------------------------------------------------

#[test]
fn short_sessions_render_everything() {
    assert_eq!(chat_window_start(&pairs(3), CHAT_WINDOW), 0);
    assert_eq!(chat_window_start(&[], CHAT_WINDOW), 0);
    assert_eq!(chat_window_start(&pairs(10), CHAT_WINDOW), 0);
}

#[test]
fn long_sessions_render_only_the_last_messages() {
    let list = pairs(31); // 62 messages
    assert_eq!(chat_window_start(&list, CHAT_WINDOW), 42);
    assert_eq!(chat_window_start(&list, CHAT_WINDOW * 2), 22);
    assert_eq!(chat_window_start(&list, list.len()), 0);
    assert_eq!(chat_window_start(&list, 1000), 0);
}

#[test]
fn the_newest_llm_switch_hidden_behind_show_older_heads_the_window() {
    let list = pairs(31);
    let start = chat_window_start(&list, CHAT_WINDOW); // 42: m41 is the last hidden answer
    // A switch always follows an answer, so with enough turns on the new LLM it lands exactly on the boundary.
    assert_eq!(switch_at_window_start(&[switch(Some("m41"))], &list, start), Some(0));
    assert_eq!(switch_at_window_start(&[switch(Some("m3")), switch(Some("m41"))], &list, start), Some(1), "only the newest hidden one");
    assert_eq!(switch_at_window_start(&[switch(None)], &list, start), Some(0), "before the first message: hidden as well");
    assert_eq!(switch_at_window_start(&[switch(Some("m3")), switch(Some("m43"))], &list, start), Some(0), "m43 is rendered: that one shows in place");
    assert_eq!(switch_at_window_start(&[switch(Some("m43"))], &list, start), None);
    assert_eq!(switch_at_window_start(&[], &list, start), None);
}

#[test]
fn the_window_never_starts_with_an_answer_whose_question_is_hidden() {
    let list = pairs(31);
    assert_eq!(chat_window_start(&list, 21), 40, "41 is an answer: include its question");
    assert_eq!(list[chat_window_start(&list, 21)].role, MessageRole::User);
    // A pending question (user message without an answer yet) at the end.
    let mut pending = pairs(15);
    pending.push(question("q"));
    assert_eq!(chat_window_start(&pending, CHAT_WINDOW), 10);
    // Unusual histories (answers in a row) still end on a question or at the start.
    let odd = [answer("a", MessageStatus::Complete), answer("b", MessageStatus::Complete), answer("c", MessageStatus::Complete)];
    assert_eq!(chat_window_start(&odd, 1), 0);
}

#[test]
fn show_older_and_show_all() {
    let list = pairs(31);
    let w = ChatWindow::new(&list, CHAT_WINDOW);
    assert_eq!((w.start, w.next_start), (42, 22));
    assert_eq!(w.older(), Some(20));
    assert_eq!(w.all(), Some(42));
    assert_eq!(w.limit_after(list.len(), false), 40);
    assert_eq!(w.limit_after(list.len(), true), 62);
    let last = ChatWindow::new(&list, 50); // starts at 12: one more click shows everything
    assert_eq!((last.start, last.next_start), (12, 0));
    assert_eq!(last.older(), Some(12));
    assert_eq!(last.all(), None, "no 모두 보기 when one click shows all");
    assert_eq!(ChatWindow::new(&pairs(3), CHAT_WINDOW).older(), None);
}

// ---------------------------------------------------------------------------
// qa-jump.test.ts: windowStartFor
// ---------------------------------------------------------------------------

#[test]
fn a_question_the_window_starts_at_it_an_answer_at_its_question() {
    let list = pairs(31);
    assert_eq!(window_start_for(&list, 10), 10);
    assert_eq!(window_start_for(&list, 11), 10);
    assert_eq!(window_start_for(&list, 0), 0);
    assert_eq!(window_start_for(&list, 1), 0);
}

#[test]
fn out_of_range_indexes_are_clamped() {
    let list = pairs(3);
    assert_eq!(window_start_for(&list, 99), 4);
    assert_eq!(window_start_for(&[], 3), 0);
}

#[test]
fn the_limit_derived_from_it_makes_chat_window_start_render_the_message() {
    let list = pairs(40);
    for index in [0, 7, 8, 33, 79] {
        let start = chat_window_start(&list, limit_to_show(&list, index));
        assert!(start <= index, "index {index} rendered");
        assert_eq!(list[start].role, MessageRole::User);
    }
    // A message already inside the default window needs no widening.
    assert!(chat_window_start(&list, CHAT_WINDOW) <= 79 - CHAT_WINDOW + 1);
}

// ---------------------------------------------------------------------------
// The rows of the message list (MessageList.tsx)
// ---------------------------------------------------------------------------

fn row(index: usize, pair_status: Option<MessageStatus>, retry: Option<usize>, retry_prime: bool) -> ChatRow {
    ChatRow::Message(MessageRow { index, pair_status, retry, retry_prime })
}

#[test]
fn rows_pair_questions_with_their_answers_and_offer_retries() {
    use MessageStatus::*;
    let prime_q = message("p0", MessageRole::User, MessageKind::Prime, Complete);
    let prime_a = message("p1", MessageRole::Assistant, MessageKind::Prime, Error);
    let list = vec![prime_q, prime_a, question("q2"), answer("a3", Aborted), question("q4"), answer("a5", Streaming)];
    let rows = chat_rows(&list, &[switch(None), switch(Some("a3"))], 0, false, true);
    assert_eq!(
        rows,
        vec![
            ChatRow::Switch(0),
            row(0, Some(Error), None, false),
            row(1, None, None, true),
            row(2, Some(Aborted), None, false),
            row(3, None, Some(2), false),
            ChatRow::Switch(1),
            row(4, Some(Streaming), None, false),
            row(5, None, None, false),
        ]
    );
    // While a turn runs nothing is retried; a primed session offers no priming again.
    let running = chat_rows(&list, &[], 0, true, false);
    assert!(running.iter().all(|r| !matches!(r, ChatRow::Message(MessageRow { retry: Some(_), .. } | MessageRow { retry_prime: true, .. }))));
    // A failed answer after a priming question only (no question asked yet) has nothing to retry.
    let only_prime = vec![message("p0", MessageRole::User, MessageKind::Prime, Complete), answer("x", Error)];
    assert_eq!(chat_rows(&only_prime, &[], 1, false, false), vec![row(1, None, None, false)]);
}

#[test]
fn a_later_window_is_headed_by_the_newest_hidden_switch() {
    let list = pairs(31);
    let rows = chat_rows(&list, &[switch(None), switch(Some("m3")), switch(Some("m43"))], 42, false, false);
    assert_eq!(rows[0], ChatRow::Switch(1));
    assert_eq!(rows[1], row(42, Some(MessageStatus::Complete), None, false));
    assert!(rows.contains(&ChatRow::Switch(2)), "m43 is rendered: its switch shows in place");
    assert!(!rows.contains(&ChatRow::Switch(0)));
}

#[test]
fn what_an_answer_shows() {
    let mut a = answer(PENDING_ASSISTANT_ID, MessageStatus::Streaming);
    let v = answer_view(&a, true, false, false);
    assert_eq!(v.body, AnswerBody::Waiting(Waiting::Requesting));
    assert!(!v.copy && !v.duration && v.live.is_none() && v.note.is_none());
    a.id = "a1".into();
    assert_eq!(answer_view(&a, true, false, false).body, AnswerBody::Waiting(Waiting::Thinking));
    assert_eq!(answer_view(&a, true, true, false).live, Some(LiveLine::Status));
    assert_eq!(answer_view(&a, true, true, true).live, Some(LiveLine::Stopping));
    assert_eq!(answer_view(&a, true, false, true).live, Some(LiveLine::Stopping));
    let prime = message("p", MessageRole::Assistant, MessageKind::Prime, MessageStatus::Streaming);
    assert_eq!(answer_view(&prime, true, false, false).body, AnswerBody::Waiting(Waiting::ReadingSlides));
    // Streaming elsewhere (another device, an interrupted server).
    let elsewhere = answer_view(&a, false, false, false);
    assert_eq!((elsewhere.body, elsewhere.note), (AnswerBody::Empty, Some(AnswerNote::UnfinishedElsewhere)));
    a.text = "partial".into();
    a.duration_ms = Some(1200);
    let streaming = answer_view(&a, true, false, false);
    assert_eq!(streaming.body, AnswerBody::Text { streaming: true });
    assert!(!streaming.copy && !streaming.duration);
    a.status = MessageStatus::Complete;
    let done = answer_view(&a, false, false, false);
    assert_eq!(done.body, AnswerBody::Text { streaming: false });
    assert!(done.copy && done.duration && done.note.is_none());
    a.status = MessageStatus::Error;
    assert_eq!(answer_view(&a, false, false, false).note, Some(AnswerNote::Failed));
    a.status = MessageStatus::Aborted;
    a.text.clear();
    let stopped = answer_view(&a, false, false, false);
    assert_eq!((stopped.body, stopped.note, stopped.copy), (AnswerBody::Empty, Some(AnswerNote::Aborted), false));
}

// ---------------------------------------------------------------------------
// ui-logic.test.ts: describeContext, primeCardState
// ---------------------------------------------------------------------------

fn ctx() -> ContextInfo {
    ContextInfo { attached_slides: vec![7], reused_slides: vec![8, 6], ..ContextInfo::default() }
}

#[test]
fn ordinary_turn() {
    assert_eq!(describe_context(Some(&ctx())), vec![ContextChip::Attached(vec![7]), ContextChip::Reused(vec![6, 8])]);
    assert_eq!(describe_context(None), vec![]);
}

#[test]
fn a_recovered_turn_says_why_a_new_conversation_was_started() {
    let lost = describe_context(Some(&ContextInfo { primed: true, rollover: true, recovered_from: Some(Recovery::ResumeInvalid), ..ctx() }));
    assert_eq!(lost, vec![ContextChip::Recovered(Recovery::ResumeInvalid), ContextChip::Primed, ContextChip::Attached(vec![7]), ContextChip::Reused(vec![6, 8])]);
    let long = describe_context(Some(&ContextInfo { primed: true, recovered_from: Some(Recovery::ContextOverflow), ..ctx() }));
    assert_eq!(long[0], ContextChip::Recovered(Recovery::ContextOverflow));
    assert_eq!(describe_context(Some(&ContextInfo { primed: true, rollover: true, ..ctx() }))[..2], [ContextChip::Rollover, ContextChip::Primed]);
}

#[test]
fn the_first_turn_after_the_sessions_llm_was_changed_says_so() {
    let chips = describe_context(Some(&ContextInfo { primed: true, rollover: true, switched: true, ..ctx() }));
    assert_eq!(chips[..2], [ContextChip::Switched, ContextChip::Primed]);
    assert_eq!(chips.len(), 4);
    // A recovery reported on top of it still wins (it says what actually happened last).
    let lost = describe_context(Some(&ContextInfo { primed: true, rollover: true, switched: true, recovered_from: Some(Recovery::ResumeInvalid), ..ctx() }));
    assert_eq!(lost[0], ContextChip::Recovered(Recovery::ResumeInvalid));
    // A new deck and a new LLM at once: both.
    let both = describe_context(Some(&ContextInfo { rollover: true, switched: true, deck_updated: true, ..ContextInfo::default() }));
    assert_eq!(both, vec![ContextChip::DeckUpdated, ContextChip::Switched]);
    let extras = describe_context(Some(&ContextInfo { overview_images: 2, attachments: Some(2), memos: Some(3), ..ContextInfo::default() }));
    assert_eq!(extras, vec![ContextChip::Overview(2), ContextChip::Attachments(2), ContextChip::Memos(3)]);
    let zero = describe_context(Some(&ContextInfo { attachments: Some(0), memos: Some(0), ..ctx() }));
    assert_eq!(zero.len(), 2);
}

#[test]
fn the_deck_only_counts_as_delivered_when_the_priming_answer_completed() {
    let done = prime_card_state(false, Some(MessageStatus::Complete));
    assert_eq!((done.title, done.icon, done.tone, done.delivered), (PrimeTitle::Sent, PrimeIcon::Deck, PrimeTone::Normal, true));
    let failed = prime_card_state(false, Some(MessageStatus::Error));
    assert_eq!((failed.title, failed.icon, failed.delivered), (PrimeTitle::Failed, PrimeIcon::Failed, false));
    let aborted = prime_card_state(false, Some(MessageStatus::Aborted));
    assert_eq!((aborted.title, aborted.icon), (PrimeTitle::Aborted, PrimeIcon::Stopped));
    assert_eq!(prime_card_state(false, Some(MessageStatus::Streaming)).title, PrimeTitle::Sending);
    assert_eq!(prime_card_state(true, None).title, PrimeTitle::Sending);
    assert!(!prime_card_state(false, None).delivered);
    assert_eq!(prime_card_state(false, None).title, PrimeTitle::Unknown);
    // The optimistic message, or one without a context yet, is still sending; the details only once delivered.
    let mut q = message(PENDING_USER_ID, MessageRole::User, MessageKind::Prime, MessageStatus::Complete);
    assert_eq!(prime_card(&q, Some(MessageStatus::Complete)).title, PrimeTitle::Sending);
    q.id = "p0".into();
    assert_eq!(prime_card(&q, Some(MessageStatus::Complete)).title, PrimeTitle::Sending);
    q.context = Some(ContextInfo { primed: true, overview_images: 3, attached_slides: vec![2], ..ContextInfo::default() });
    let card = prime_card(&q, Some(MessageStatus::Complete));
    assert_eq!(card.title, PrimeTitle::Sent);
    assert_eq!(prime_card_details(q.context.as_ref(), &card), vec![ContextChip::Overview(3), ContextChip::Attached(vec![2])]);
    assert_eq!(prime_card_details(q.context.as_ref(), &prime_card(&q, Some(MessageStatus::Error))), vec![]);
}

// ---------------------------------------------------------------------------
// The panel (ChatPanel.tsx, ChatHistory.tsx)
// ---------------------------------------------------------------------------

#[test]
fn the_empty_chat() {
    assert_eq!(chat_empty(true, true, Some(true), true), ChatEmpty::Creating);
    assert_eq!(chat_empty(false, false, None, false), ChatEmpty::Start);
    assert_eq!(chat_empty(false, true, None, false), ChatEmpty::LoadingSession);
    assert_eq!(chat_empty(false, true, Some(false), false), ChatEmpty::NotPrimed);
    assert_eq!(chat_empty(false, true, Some(false), true), ChatEmpty::TypeQuestion, "priming runs");
    assert_eq!(chat_empty(false, true, Some(true), false), ChatEmpty::TypeQuestion);
    assert!(needs_llm(false, false, false));
    assert!(!needs_llm(true, false, false));
    assert!(!needs_llm(false, false, true));
    assert!(offers_prime_retry(Some(false), false));
    assert!(!offers_prime_retry(Some(false), true));
    assert!(!offers_prime_retry(None, false));
}

#[test]
fn the_digest_tab_badge() {
    let info = |status: &str, done: u32, total: u32, made: u32| DigestInfo {
        doc_id: "d".into(),
        status: status.into(),
        provider: None,
        model: None,
        effort: None,
        done,
        total,
        error: None,
        started_at: None,
        updated_at: None,
        slides: (1..=made).map(|slide| DigestSlide { slide, title: String::new(), markdown: String::new(), failed: false }).collect(),
        summary: None,
        markdown_path: String::new(),
        usage: None,
    };
    assert_eq!(digest_tab_badge(None), None);
    assert_eq!(digest_tab_badge(Some(&info("running", 3, 10, 3))), Some(DigestTabBadge::Running { done: 3, total: 10 }));
    assert_eq!(digest_tab_badge(Some(&info("ready", 10, 10, 10))), Some(DigestTabBadge::Done));
    assert_eq!(digest_tab_badge(Some(&info("ready", 8, 10, 8))), Some(DigestTabBadge::Partial), "a new version changed some slides");
    assert_eq!(digest_tab_badge(Some(&info("aborted", 4, 10, 4))), Some(DigestTabBadge::Partial));
    assert_eq!(digest_tab_badge(Some(&info("error", 0, 10, 0))), None);
    assert_eq!(digest_tab_badge(Some(&info("none", 0, 0, 0))), None);
}

#[test]
fn the_lectures_chats() {
    assert_eq!(history_button(None), HistoryButton { title: HistoryTitle::Loading, enabled: false, badge: None });
    assert_eq!(history_button(Some(0)), HistoryButton { title: HistoryTitle::NoHistory, enabled: false, badge: None });
    assert_eq!(history_button(Some(1)), HistoryButton { title: HistoryTitle::Count(1), enabled: true, badge: None });
    assert_eq!(history_button(Some(3)).badge, Some(3));
    assert_eq!(start_blocked(true, false, true), Some(StartBlocked::Running));
    assert_eq!(start_blocked(false, true, false), Some(StartBlocked::Running));
    assert_eq!(start_blocked(false, false, false), Some(StartBlocked::NoLlm));
    assert_eq!(start_blocked(false, false, true), None);
}

// ---------------------------------------------------------------------------
// The composer (Composer.tsx)
// ---------------------------------------------------------------------------

fn chip(key: &str, kind: AttachmentKind, ready: bool) -> Chip {
    let mut c = Chip::image(0, "a.png", false);
    c.key = key.into();
    c.kind = kind;
    if ready {
        c.status = es_core::attachments::ChipStatus::Ready;
        c.attachment = Some(Attachment {
            id: format!("att-{key}"),
            kind,
            slide: None,
            rect: None,
            name: None,
            width: 10,
            height: 10,
            text: None,
            annotation: None,
            removed_from: None,
            inked: false,
            created_at: String::new(),
        });
    }
    c
}

#[test]
fn the_slides_a_question_is_about() {
    let r = SlideRange::new(7, 1, 49);
    assert_eq!((r.from, r.to, r.spans()), (6, 8, true));
    assert_eq!(SlideRange::new(1, 2, 49), SlideRange { from: 1, to: 3 });
    assert_eq!(SlideRange::new(49, 3, 49), SlideRange { from: 46, to: 49 });
    assert!(!SlideRange::new(5, 0, 49).spans());
    assert!(!SlideRange::new(1, 3, 1).spans(), "a one-slide deck");
    let memo = |slide: u32, tutor: bool, text: &str| MemoSummary {
        id: format!("an-{slide}"),
        slide,
        color: AnnotationColor::Yellow,
        text: text.into(),
        tags: Vec::new(),
        tutor,
        created_at: String::new(),
        updated_at: String::new(),
        recorded_at: None,
        links: Vec::new(),
    };
    let memos = [memo(5, true, "far"), memo(6, true, "before"), memo(7, false, "hidden"), memo(7, true, " \u{3000}\n"), memo(8, true, "after"), memo(9, true, "far")];
    assert_eq!(memos_for_tutor(&memos, r), 2);
    assert_eq!(memos_for_tutor(&memos, SlideRange::new(7, 0, 49)), 0);
}

#[test]
fn the_placeholder_and_what_enter_sends() {
    let region = chip("r", AttachmentKind::Region, true);
    let image = chip("i", AttachmentKind::Image, true);
    assert_eq!(placeholder(true, true, &[], false, 7), Placeholder::Disabled);
    assert_eq!(placeholder(false, true, &[], false, 7), Placeholder::Running);
    assert_eq!(placeholder(false, false, std::slice::from_ref(&region), true, 7), Placeholder::Attachments { count: 1, question: DefaultQuestion::ExplainRegion });
    assert_eq!(placeholder(false, false, &[region.clone(), image.clone()], false, 7), Placeholder::Attachments { count: 2, question: DefaultQuestion::ExplainImage });
    assert_eq!(placeholder(false, false, &[], true, 7), Placeholder::Touch(7));
    assert_eq!(placeholder(false, false, &[], false, 7), Placeholder::Slide(7));

    assert_eq!(send_plan("  왜?  ", true, false, &[]), SendPlan::Ask(Question::Text("왜?")));
    assert_eq!(send_plan("x", true, true, &[]), SendPlan::Nothing, "blocked");
    assert_eq!(send_plan(" ", true, false, &[]), SendPlan::Nothing);
    // Only attachments: ask about them (not from a quick prompt).
    assert_eq!(send_plan("", true, false, std::slice::from_ref(&region)), SendPlan::Ask(Question::Default(DefaultQuestion::ExplainRegion)));
    assert_eq!(send_plan("", false, false, std::slice::from_ref(&region)), SendPlan::Nothing);
    let uploading = chip("u", AttachmentKind::Image, false);
    assert_eq!(send_plan("x", true, false, &[region.clone(), uploading.clone()]), SendPlan::StillUploading);
    // Default question from the READY attachments only.
    assert_eq!(send_plan("", true, false, &[region.clone(), image.clone()]), SendPlan::Ask(Question::Default(DefaultQuestion::ExplainImage)));

    assert!(send_enabled(false, "x", &[]));
    assert!(!send_enabled(false, " ", &[]));
    assert!(send_enabled(false, "", std::slice::from_ref(&region)));
    assert!(!send_enabled(false, "x", std::slice::from_ref(&uploading)));
    assert!(!send_enabled(true, "x", &[]));
    assert_eq!(text_after_refusal("", "질문"), "질문");
    assert_eq!(text_after_refusal("typed meanwhile", "질문"), "typed meanwhile");

    assert_eq!(attach_button(false, &[]), AttachButton { enabled: true, full: false });
    assert_eq!(attach_button(true, &[]), AttachButton { enabled: false, full: false });
    let six: Vec<Chip> = (0..6).map(|i| chip(&i.to_string(), AttachmentKind::Image, true)).collect();
    assert_eq!(attach_button(false, &six), AttachButton { enabled: false, full: true });
}

// ---------------------------------------------------------------------------
// The 노트 tab (NotesPanel.tsx)
// ---------------------------------------------------------------------------

fn entry(id: &str, text: &str, answer: Option<ChatMessage>) -> NoteEntry {
    let mut q = question(id);
    q.text = text.into();
    NoteEntry { session_id: "s".into(), session_title: "대화".into(), provider: "codex".into(), question: q, answer }
}

#[test]
fn the_notes_tab_lists_and_filters() {
    let notes = NotesResponse {
        doc_id: "d".into(),
        slides: vec![
            SlideNotes { slide: 2, entries: vec![entry("q1", "a", None), entry("q2", "b", None)] },
            SlideNotes { slide: 5, entries: vec![entry("q3", "c", None)] },
        ],
        markdown_path: "/lib/d/STUDY_NOTES.md".into(),
    };
    assert_eq!(note_count(&notes), 3);
    assert_eq!(NotesFilter::All.slide(5), None);
    assert_eq!(NotesFilter::Current.slide(5), Some(5));
    assert_eq!(NotesFilter::Slide(2).slide(5), Some(2));
    assert_eq!(notes_body(None, false, None), Some(NotesBody::Loading));
    assert_eq!(notes_body(None, true, None), None, "only the error");
    let Some(NotesBody::Groups(all)) = notes_body(Some(&notes), true, None) else { panic!() };
    assert_eq!(all.iter().map(|s| s.slide).collect::<Vec<_>>(), [2, 5]);
    let Some(NotesBody::Groups(one)) = notes_body(Some(&notes), false, Some(5)) else { panic!() };
    assert_eq!(one.len(), 1);
    assert_eq!(notes_body(Some(&notes), false, Some(3)), Some(NotesBody::NoneForSlide(3)));
    let empty = NotesResponse { slides: vec![SlideNotes { slide: 1, entries: vec![] }], ..notes.clone() };
    assert_eq!(notes_body(Some(&empty), false, Some(1)), Some(NotesBody::Empty));
}

#[test]
fn cards_start_collapsed_but_a_lone_qa_of_one_slide() {
    let start = Expand::default();
    assert!(!card_open_by_default(start, None, 1));
    assert!(card_open_by_default(start, Some(4), 1));
    assert!(!card_open_by_default(start, Some(4), 2));
    let open = start.toggled();
    assert_eq!(open, Expand { open: true, generation: 1 });
    assert!(card_open_by_default(open, None, 5));
    assert!(!card_open_by_default(open.toggled(), Some(4), 1), "모두 접기 decides for all");
}

#[test]
fn a_notes_card() {
    assert_eq!(first_line("  첫 줄\n둘째 줄", 120), "첫 줄");
    assert_eq!(first_line("abcdef", 5), "abcd…");
    assert_eq!(first_line("abcde", 5), "abcde");
    assert_eq!(first_line(&"😀".repeat(3), 4), "😀…", "never half a character");
    assert!(multi_line("a\nb"));
    assert!(!multi_line("  a\n\n"));
    assert_eq!(note_answer(None), NoteAnswer::Missing);
    let mut a = answer("a", MessageStatus::Complete);
    assert_eq!(note_answer(Some(&a)), NoteAnswer::Complete);
    a.status = MessageStatus::Error;
    assert_eq!(note_answer(Some(&a)), NoteAnswer::Partial { has_text: false, note: PartialNote::Failed });
    a.status = MessageStatus::Streaming;
    a.text = "so far".into();
    assert_eq!(note_answer(Some(&a)), NoteAnswer::Partial { has_text: true, note: PartialNote::Unfinished });
    a.status = MessageStatus::Aborted;
    assert_eq!(note_answer(Some(&a)), NoteAnswer::Partial { has_text: true, note: PartialNote::Aborted });
}

// ---------------------------------------------------------------------------
// ui-logic.test.ts: course context copy
// ---------------------------------------------------------------------------

fn doc(id: &str, status: &str, digest_status: &str) -> DocMeta {
    DocMeta {
        id: id.into(),
        title: id.to_uppercase(),
        file_name: format!("{id}.pdf"),
        page_count: 10,
        aspect_ratio: 16. / 9.,
        status: status.into(),
        progress: 10,
        error: None,
        created_at: "2026-09-01T00:00:00.000Z".into(),
        course_id: Some("c".into()),
        digest_status: digest_status.into(),
        deck_rev: None,
        last_change: None,
    }
}

fn course() -> Course {
    Course { id: "c".into(), title: "Compiler".into(), created_at: String::new(), doc_ids: ["l1", "l2", "l3", "l4", "l5"].map(String::from).to_vec(), units: Vec::new() }
}

fn docs() -> Vec<DocMeta> {
    vec![doc("l1", "ready", "ready"), doc("l2", "ready", "running"), doc("l3", "ready", "aborted"), doc("l4", "error", "none"), doc("l5", "ready", "none")]
}

#[test]
fn earlier_lectures_counts_only_what_is_really_sent() {
    let (course, docs) = (course(), docs());
    let e = earlier_lectures(&course, 5, &docs);
    assert_eq!((e.total, e.with_summary, e.running), (4, 1, 1));
    assert_eq!(e.missing.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), ["l3"], "l4 failed to convert: nothing to digest");
    assert_eq!(earlier_lectures(&course, 1, &docs).total, 0);
    assert_eq!(earlier_lectures(&course, 0, &docs).total, 0);
    assert_eq!(earlier_lectures(&course, 9, &docs).total, 5);
    assert_eq!(earlier_lectures(&course, 3, &[]).total, 2, "lectures the library lacks still count");
}

#[test]
fn the_sentence_never_promises_summaries_that_do_not_exist() {
    let none = EarlierLectures { total: 2, ..EarlierLectures::default() };
    assert_eq!(course_sentence(&none, false), CourseSentence::NoSummaries { total: 2, running: 0, opens_files: false });
    let (course, docs) = (course(), docs());
    let earlier = earlier_lectures(&course, 5, &docs);
    assert_eq!(course_sentence(&earlier, true), CourseSentence::SomeSummaries { total: 4, with_summary: 1, running: 1, opens_files: true });
    let all = EarlierLectures { total: 1, with_summary: 1, ..EarlierLectures::default() };
    assert_eq!(course_sentence(&all, false), CourseSentence::AllSummaries { total: 1, opens_files: false });
    assert_eq!(course_sentence(&EarlierLectures::default(), true), CourseSentence::First);
    assert_eq!(course_badge_title(&earlier), CourseBadgeTitle::Summaries { total: 4, with_summary: 1 });
    assert_eq!(course_badge_title(&EarlierLectures::default()), CourseBadgeTitle::Position);
}

#[test]
fn only_cli_providers_can_open_the_other_lectures_files() {
    assert!(can_open_files(&[], "claude-code"));
    assert!(can_open_files(&[], "codex"));
    assert!(can_open_files(&[], "agy"));
    assert!(!can_open_files(&[], "anthropic-api"));
    assert!(!can_open_files(&[], "openai-api"));
    let api = ProviderInfo {
        id: "codex".into(),
        label: "Codex".into(),
        kind: "api".into(),
        available: true,
        reason: None,
        version: None,
        models: Vec::new(),
        default_model: String::new(),
        efforts: None,
    };
    assert!(!can_open_files(&[api], "codex"), "the server's kind wins");
}

