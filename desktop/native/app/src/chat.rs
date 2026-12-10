//! The open lecture's chats and the turns running in them (web/src/hooks/useStudySession.ts, DESIGN §5).
//!
//! The saved messages (the session) change only when a turn ends (`done`). While a turn runs, its question and the
//! growing answer live in a LiveTurn, laid over the saved messages when they are shown (`messages`); a turn keeps
//! running when another chat is shown. A turn streams on a background thread (es_api's blocking SSE reader); its
//! events come to the app in batches at most every 50 ms. Stop asks the server to abort (it keeps what was written);
//! a turn that lingers 4 s more is cut off here. What the user should hear comes as ChatEvent::Notice.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use es_api::{
    ApiError, Attachment, ChatMessage, Client, CreateSessionRequest, MessageKind, MessageRole, MessageStatus, PrimeRequest,
    SendMessageRequest, Session, SessionSummary, StreamEvent, TokenUsage, TurnError, UpdateSessionRequest, UsageLimits,
};
use es_core::providers::ProviderChoice;
use futures::channel::{mpsc, oneshot};
use futures::stream::FusedStream;
use futures::{FutureExt, StreamExt};
use gpui_kit::*;

pub use es_core::chat::{PENDING_ASSISTANT_ID, PENDING_USER_ID};
/// After 중지, the server gets this long to end the turn itself before the stream is cut.
const STOP_GRACE: Duration = Duration::from_secs(4);
/// Streamed deltas are shown at most this often.
const RENDER_EVERY: Duration = Duration::from_millis(50);
/// The ±N choices (the web's NEIGHBOR_OPTIONS) and the default.
pub const NEIGHBOR_OPTIONS: [u32; 4] = [0, 1, 2, 3];
pub const DEFAULT_NEIGHBORS: u32 = 1;

/// How a turn ended. Rejected: refused before it started (nothing saved).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Complete,
    Error,
    Aborted,
    Rejected,
    Disconnected,
}

pub struct LiveTurn {
    pub seq: u64,
    pub kind: MessageKind,
    pub slide: u32,
    pub question: String,
    pub attachments: Vec<Attachment>,
    /// Both come with `start`.
    pub user: Option<ChatMessage>,
    pub assistant: Option<ChatMessage>,
    pub text: String,
    pub status: Option<String>,
    /// Tokens so far (cleared by `done`, whose totals include them).
    pub usage: Option<TokenUsage>,
    pub limits: Option<UsageLimits>,
    pub stopping: bool,
    /// Set: the reader stops at the next event (the server then aborts the turn: the client went away).
    cancel: Arc<AtomicBool>,
    /// Cuts the wait for the stream (STOP_GRACE after 중지).
    cut: Option<oneshot::Sender<()>>,
}

impl LiveTurn {
    pub fn pending(&self) -> bool {
        self.user.is_none() || self.assistant.is_none()
    }
}

#[derive(Clone, Debug)]
pub enum ChatEvent {
    /// A notice for the user (an error unless `ok`).
    Notice { text: String, ok: bool },
    /// The chat shown changed (kept per lecture).
    Selected(Option<String>),
    /// A session was made (the server may have started the lecture's 정리본).
    SessionCreated,
    /// A turn ended, a chat was deleted or its LLM changed: the notes changed.
    NotesChanged,
}

impl EventEmitter<ChatEvent> for Chat {}

pub struct Chat {
    client: Arc<Client>,
    pub doc_id: String,
    pub page_count: u32,
    pub deck_rev: u32,
    /// None while the list loads.
    pub sessions: Option<Vec<SessionSummary>>,
    pub session_id: Option<String>,
    /// The shown chat, whole (None while it loads).
    pub session: Option<Session>,
    /// The create → prime → ask flow runs (true: still creating the session).
    flow: Option<bool>,
    turns: HashMap<String, LiveTurn>,
    /// The newest turn's seq of each chat (kept after it ends): the list jumps to the bottom when it changes.
    last_seq: HashMap<String, u64>,
    seq: u64,
    /// The newest usage limits seen of each provider (they are the account's).
    pub limits: HashMap<String, UsageLimits>,
    /// The session just made here (no need to load it).
    preloaded: Option<String>,
    load: u64,
}

impl Chat {
    /// The chats of `doc`; `saved`: the one shown last time.
    pub fn new(client: Arc<Client>, doc: &es_api::DocMeta, saved: Option<String>, cx: &mut Context<Self>) -> Self {
        let mut chat = Chat {
            client,
            doc_id: doc.id.clone(),
            page_count: doc.page_count,
            deck_rev: doc.deck_rev.unwrap_or(0),
            sessions: None,
            session_id: None,
            session: None,
            flow: None,
            turns: HashMap::new(),
            last_seq: HashMap::new(),
            seq: 0,
            limits: HashMap::new(),
            preloaded: None,
            load: 0,
        };
        chat.load_list(saved, cx);
        chat
    }

    fn notice(&self, text: String, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::Notice { text, ok: false });
    }

    /// The list, then the saved chat (or the newest).
    fn load_list(&mut self, saved: Option<String>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let doc = self.doc_id.clone();
        cx.spawn(async move |this, cx| {
            let list = cx.background_executor().spawn(async move { client.sessions(&doc) }).await;
            let _ = this.update(cx, |c, cx| match list {
                Ok(list) => {
                    // Chats made while the list loaded stay.
                    let mut merged: Vec<SessionSummary> = c.sessions.take().unwrap_or_default().into_iter().filter(|s| !list.iter().any(|x| x.id == s.id)).collect();
                    merged.extend(list);
                    if c.session_id.is_none() {
                        let pick = merged.iter().find(|s| Some(&s.id) == saved.as_ref()).or(merged.first()).map(|s| s.id.clone());
                        c.sessions = Some(merged);
                        c.select(pick, cx);
                    } else {
                        c.sessions = Some(merged);
                    }
                    c.note_limits();
                    cx.notify();
                }
                Err(e) => {
                    c.sessions = Some(Vec::new());
                    c.notice((es_i18n::msg().chat.list_failed)(&e.to_string()), cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The list again (a turn ended): kept when it fails.
    pub fn refresh_list(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let doc = self.doc_id.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(list) = cx.background_executor().spawn(async move { client.sessions(&doc) }).await {
                let _ = this.update(cx, |c, cx| {
                    c.sessions = Some(list);
                    c.note_limits();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Shows a chat (None: none, the empty state).
    pub fn select(&mut self, sid: Option<String>, cx: &mut Context<Self>) {
        if self.session_id == sid {
            return;
        }
        self.session_id = sid.clone();
        self.session = None;
        cx.emit(ChatEvent::Selected(sid.clone()));
        cx.notify();
        let Some(sid) = sid else { return };
        if self.preloaded.as_deref() == Some(&sid) {
            return;
        }
        self.load_session(sid, false, cx);
    }

    /// Loads a chat whole: shown when it is still the selected one. `quiet`: a failure says nothing.
    fn load_session(&mut self, sid: String, quiet: bool, cx: &mut Context<Self>) {
        self.load += 1;
        let load = self.load;
        let client = self.client.clone();
        let doc = self.doc_id.clone();
        cx.spawn(async move |this, cx| {
            let id = sid.clone();
            let got = cx.background_executor().spawn(async move { client.session(&doc, &id) }).await;
            let _ = this.update(cx, |c, cx| {
                if c.session_id.as_deref() != Some(&sid) {
                    return;
                }
                match got {
                    Ok(s) => {
                        if load == c.load || c.session.is_none() {
                            c.session = Some(s);
                            c.note_limits();
                        }
                    }
                    Err(e) if !quiet => {
                        c.notice((es_i18n::msg().chat.load_failed)(&e.to_string()), cx);
                        if matches!(e, ApiError::Status { status: 404, .. }) {
                            c.session_id = None;
                            cx.emit(ChatEvent::Selected(None));
                            c.refresh_list(cx);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The newest limits of each provider among the chats seen.
    fn note_limits(&mut self) {
        let mut seen: Vec<(String, UsageLimits)> = Vec::new();
        for s in self.sessions.iter().flatten() {
            if let Some(l) = &s.limits {
                seen.push((s.provider.clone(), l.clone()));
            }
        }
        if let Some(s) = &self.session
            && let Some(l) = &s.summary.limits
        {
            seen.push((s.summary.provider.clone(), l.clone()));
        }
        for (provider, l) in seen {
            self.note_limit(&provider, l);
        }
    }

    fn note_limit(&mut self, provider: &str, limits: UsageLimits) {
        // The server's ISO times (UTC, one format) order as text.
        let newer = self.limits.get(provider).is_none_or(|old| limits.at > old.at);
        if newer {
            self.limits.insert(provider.to_string(), limits);
        }
    }

    // --- What the panel shows -------------------------------------------------------------------------------------

    pub fn live(&self) -> Option<&LiveTurn> {
        self.turns.get(self.session_id.as_ref()?)
    }

    /// A turn (or the create → prime → ask flow) runs in the shown chat.
    pub fn running(&self) -> bool {
        self.live().is_some() || self.flow.is_some()
    }

    pub fn creating(&self) -> bool {
        self.flow == Some(true)
    }

    pub fn any_running(&self) -> bool {
        !self.turns.is_empty() || self.flow.is_some()
    }

    /// Changes when the list should jump to the bottom: another chat, or a turn started in it.
    pub fn scroll_key(&self) -> (Option<String>, Option<u64>) {
        let seq = self.session_id.as_ref().and_then(|s| self.last_seq.get(s)).copied();
        (self.session_id.clone(), seq)
    }

    /// The saved messages with the live turn laid over them.
    pub fn messages(&self) -> Vec<ChatMessage> {
        let mut out: Vec<ChatMessage> = self.session.as_ref().map(|s| s.messages.clone()).unwrap_or_default();
        let Some(turn) = self.live() else { return out };
        match (&turn.user, &turn.assistant) {
            (Some(user), Some(assistant)) => {
                out.retain(|m| m.id != user.id && m.id != assistant.id);
                out.push(user.clone());
                let mut answer = assistant.clone();
                answer.text = turn.text.clone();
                answer.status = MessageStatus::Streaming;
                if turn.usage.is_some() {
                    answer.usage = turn.usage;
                }
                out.push(answer);
            }
            _ => {
                let pending = |id: &str, role: MessageRole, text: String, attachments: Vec<Attachment>| ChatMessage {
                    id: id.into(),
                    role,
                    text,
                    slide: turn.slide,
                    removed_from: None,
                    kind: turn.kind,
                    created_at: String::new(),
                    status: MessageStatus::Streaming,
                    error: None,
                    context: None,
                    attachments,
                    provider: None,
                    model: None,
                    effort: None,
                    duration_ms: None,
                    usage: None,
                };
                out.push(pending(PENDING_USER_ID, MessageRole::User, turn.question.clone(), turn.attachments.clone()));
                out.push(pending(PENDING_ASSISTANT_ID, MessageRole::Assistant, String::new(), Vec::new()));
            }
        }
        out
    }

    /// The id of the answer being written (the pending one before `start`).
    pub fn live_answer_id(&self) -> Option<String> {
        let turn = self.live()?;
        Some(turn.assistant.as_ref().map(|a| a.id.clone()).unwrap_or_else(|| PENDING_ASSISTANT_ID.into()))
    }

    /// The newest limits of the shown chat's provider (the live turn's are newer still).
    pub fn usage_limits(&self) -> Option<UsageLimits> {
        let provider = &self.session.as_ref()?.summary.provider;
        self.live().and_then(|t| t.limits.clone()).or_else(|| self.limits.get(provider).cloned())
    }

    pub fn client(&self) -> &Arc<Client> {
        &self.client
    }

    // --- Actions --------------------------------------------------------------------------------------------------

    /// ＋ 새 대화: made with `choice` and primed at once.
    pub fn new_session(&mut self, choice: Option<ProviderChoice>, slide: u32, neighbors: u32, cx: &mut Context<Self>) {
        if self.flow.is_some() {
            return;
        }
        self.flow = Some(true);
        cx.notify();
        cx.spawn(async move |this, cx| {
            create_and_prime(&this, choice, slide, neighbors, cx).await;
            let _ = this.update(cx, |c, cx| {
                c.flow = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// A question about `slide`; without a chat one is made and primed first. `done` gets whether the server took it
    /// (false: nothing was saved, the composer gets the question back).
    pub fn ask(&mut self, ask: Ask, choice: Option<ProviderChoice>, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut Context<Self>) {
        if self.flow.is_some() {
            return done(false, cx);
        }
        let (slide, neighbors) = (ask.slide, ask.neighbors);
        if let Some(sid) = self.session_id.clone() {
            cx.spawn(async move |this, cx| {
                let outcome = run_turn(&this, sid, Some(ask), slide, neighbors, cx).await;
                cx.update(|cx| done(outcome != Outcome::Rejected, cx));
            })
            .detach();
            return;
        }
        self.flow = Some(true);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let started = create_and_prime(&this, choice, slide, neighbors, cx).await;
            let accepted = match started {
                Some((sid, Outcome::Complete)) => {
                    let _ = this.update(cx, |c, cx| {
                        c.flow = None;
                        cx.notify();
                    });
                    run_turn(&this, sid, Some(ask), slide, neighbors, cx).await != Outcome::Rejected
                }
                Some((_, outcome)) => {
                    if outcome != Outcome::Aborted {
                        let _ = this.update(cx, |c, cx| c.notice(es_i18n::msg().chat.prime_failed.into(), cx));
                    }
                    false
                }
                None => false,
            };
            let _ = this.update(cx, |c, cx| {
                c.flow = None;
                cx.notify();
            });
            cx.update(|cx| done(accepted, cx));
        })
        .detach();
    }

    /// 전체 슬라이드 전달하기 / 다시 전달하기: primes the shown chat.
    pub fn prime(&mut self, slide: u32, neighbors: u32, cx: &mut Context<Self>) {
        let Some(sid) = self.session_id.clone() else { return };
        cx.spawn(async move |this, cx| {
            run_turn(&this, sid, None, slide, neighbors, cx).await;
        })
        .detach();
    }

    /// 중지: the server aborts the turn (keeping what it wrote); the stream is cut if it lingers.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.session_id.clone() else { return };
        let Some(turn) = self.turns.get_mut(&sid) else { return };
        if turn.stopping {
            return;
        }
        turn.stopping = true;
        let seq = turn.seq;
        let pending = turn.pending();
        cx.notify();
        let client = self.client.clone();
        let doc = self.doc_id.clone();
        let id = sid.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = client.abort_turn(&doc, &id);
            })
            .detach();
        if pending {
            // The server may not know the turn yet: going away aborts it for sure.
            self.cut(&sid, seq);
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STOP_GRACE).await;
            let _ = this.update(cx, |c, _| c.cut(&sid, seq));
        })
        .detach();
    }

    fn cut(&mut self, sid: &str, seq: u64) {
        if let Some(turn) = self.turns.get_mut(sid).filter(|t| t.seq == seq) {
            turn.cancel.store(true, Ordering::Relaxed);
            if let Some(cut) = turn.cut.take() {
                let _ = cut.send(());
            }
        }
    }

    /// The shown chat's LLM (PATCH): the next turn starts a new conversation on it. `done` gets the saved chat.
    pub fn switch_llm(&mut self, next: ProviderChoice, done: impl FnOnce(Option<Session>, &mut App) + 'static, cx: &mut Context<Self>) {
        let Some(sid) = self.session_id.clone() else { return done(None, cx) };
        if self.turns.contains_key(&sid) || self.flow.is_some() {
            self.notice(es_i18n::msg().chat.switch_while_running.into(), cx);
            return done(None, cx);
        }
        let client = self.client.clone();
        let doc = self.doc_id.clone();
        cx.spawn(async move |this, cx| {
            let id = sid.clone();
            let request = UpdateSessionRequest { provider: next.provider, model: Some(next.model).filter(|m| !m.is_empty()), effort: Some(next.effort).filter(|e| !e.is_empty()) };
            let updated = cx.background_executor().spawn(async move { client.update_session(&doc, &id, &request) }).await;
            let result = this
                .update(cx, |c, cx| match updated {
                    Ok(s) => {
                        if c.session_id.as_deref() == Some(&sid) {
                            c.session = Some(s.clone());
                        }
                        c.upsert(s.summary.clone());
                        cx.emit(ChatEvent::NotesChanged);
                        cx.notify();
                        Some(s)
                    }
                    Err(e) => {
                        c.notice((es_i18n::msg().chat.switch_failed)(&e.to_string()), cx);
                        None
                    }
                })
                .ok()
                .flatten();
            cx.update(|cx| done(result, cx));
        })
        .detach();
    }

    pub fn delete_session(&mut self, sid: String, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().chat;
        if self.turns.contains_key(&sid) {
            return self.notice(m.delete_while_running.into(), cx);
        }
        let client = self.client.clone();
        let doc = self.doc_id.clone();
        cx.spawn(async move |this, cx| {
            let id = sid.clone();
            let deleted = cx.background_executor().spawn(async move { client.delete_session(&doc, &id) }).await;
            let _ = this.update(cx, |c, cx| {
                if let Err(e) = deleted {
                    return c.notice((m.delete_failed)(&e.to_string()), cx);
                }
                if let Some(list) = &mut c.sessions {
                    list.retain(|s| s.id != sid);
                }
                if c.session_id.as_deref() == Some(&sid) {
                    let next = c.sessions.as_ref().and_then(|l| l.first()).map(|s| s.id.clone());
                    c.session_id = None;
                    c.select(next, cx);
                }
                cx.emit(ChatEvent::Notice { text: m.deleted.into(), ok: true });
                cx.emit(ChatEvent::NotesChanged);
                cx.notify();
            });
        })
        .detach();
    }

    /// The shown chat again (its messages were renumbered: a new version of the PDF).
    pub fn reload_open(&mut self, cx: &mut Context<Self>) {
        if let Some(sid) = self.session_id.clone() {
            self.load_session(sid, true, cx);
        }
    }

    fn upsert(&mut self, summary: SessionSummary) {
        let list = self.sessions.get_or_insert_with(Vec::new);
        match list.iter_mut().find(|s| s.id == summary.id) {
            Some(s) => *s = summary,
            None => list.insert(0, summary),
        }
    }

    /// One event of a running turn.
    fn apply(&mut self, sid: &str, event: StreamEvent, state: &mut TurnState, cx: &mut Context<Self>) {
        let Some(turn) = self.turns.get_mut(sid) else { return };
        match event {
            StreamEvent::Start { user_message, assistant_message } => {
                turn.text = assistant_message.text.clone();
                turn.user = Some(*user_message);
                turn.assistant = Some(*assistant_message);
            }
            StreamEvent::Delta { text } => turn.text.push_str(&text),
            StreamEvent::Status { text } => turn.status = Some(text).filter(|t| !t.is_empty()),
            StreamEvent::Usage { usage, limits } => {
                if usage.is_some() {
                    turn.usage = usage;
                }
                if limits.is_some() {
                    turn.limits = limits;
                }
            }
            StreamEvent::Done { assistant_message, session } => {
                state.finished = true;
                state.got_done = true;
                turn.usage = None;
                state.outcome = match assistant_message.status {
                    MessageStatus::Complete => Outcome::Complete,
                    MessageStatus::Aborted => Outcome::Aborted,
                    _ => Outcome::Error,
                };
                turn.assistant = Some(*assistant_message);
                let session = *session;
                if let Some(l) = turn.limits.clone() {
                    self.note_limit(&session.summary.provider, l);
                }
                self.upsert(session.summary.clone());
                if self.session_id.as_deref() == Some(sid) {
                    self.session = Some(session);
                }
            }
            StreamEvent::Error { message } => {
                state.finished = true;
                state.outcome = if turn.user.is_some() { Outcome::Error } else { Outcome::Rejected };
                self.notice(message, cx);
            }
        }
    }
}

/// A question: about `slide` (with ±`neighbors`), its attachments, and whether the memos go along.
pub struct Ask {
    pub text: String,
    pub slide: u32,
    pub attachments: Vec<Attachment>,
    pub neighbors: u32,
    pub memos: bool,
}

struct TurnState {
    outcome: Outcome,
    finished: bool,
    got_done: bool,
}

/// Makes a chat with `choice`, shows it (while its lecture is open) and primes it.
async fn create_and_prime(this: &WeakEntity<Chat>, choice: Option<ProviderChoice>, slide: u32, neighbors: u32, cx: &mut AsyncApp) -> Option<(String, Outcome)> {
    let m = &es_i18n::msg().chat;
    let Some(choice) = choice else {
        let _ = this.update(cx, |c, cx| c.notice(es_i18n::msg().llm.no_llm.into(), cx));
        return None;
    };
    let (client, doc) = this.update(cx, |c, _| (c.client.clone(), c.doc_id.clone())).ok()?;
    let request = CreateSessionRequest {
        provider: choice.provider,
        model: Some(choice.model).filter(|m| !m.is_empty()),
        effort: Some(choice.effort).filter(|e| !e.is_empty()),
        title: None,
    };
    let created = cx.background_executor().spawn(async move { client.create_session(&doc, &request) }).await;
    let sid = this
        .update(cx, |c, cx| match created {
            Ok(s) => {
                cx.emit(ChatEvent::SessionCreated);
                let sid = s.summary.id.clone();
                c.upsert(s.summary.clone());
                c.preloaded = Some(sid.clone());
                c.select(Some(sid.clone()), cx);
                c.session = Some(s);
                c.flow = c.flow.map(|_| false);
                cx.notify();
                Some(sid)
            }
            Err(e) => {
                c.notice((m.create_failed)(&e.to_string()), cx);
                None
            }
        })
        .ok()
        .flatten()?;
    let outcome = run_turn(this, sid.clone(), None, slide, neighbors, cx).await;
    Some((sid, outcome))
}

/// Runs one turn in `sid`: a question (`ask`) or priming (None).
async fn run_turn(this: &WeakEntity<Chat>, sid: String, ask: Option<Ask>, slide: u32, neighbors: u32, cx: &mut AsyncApp) -> Outcome {
    let m = &es_i18n::msg().chat;
    let (cut_tx, cut_rx) = oneshot::channel::<()>();
    let cancel = Arc::new(AtomicBool::new(false));
    let kind = if ask.is_some() { MessageKind::Question } else { MessageKind::Prime };
    let started = this.update(cx, |c, cx| {
        if c.turns.contains_key(&sid) {
            c.notice(m.busy_answering.into(), cx);
            return None;
        }
        c.seq += 1;
        let turn = LiveTurn {
            seq: c.seq,
            kind,
            slide,
            question: ask.as_ref().map(|a| a.text.clone()).unwrap_or_default(),
            attachments: ask.as_ref().map(|a| a.attachments.clone()).unwrap_or_default(),
            user: None,
            assistant: None,
            text: String::new(),
            status: None,
            usage: None,
            limits: None,
            stopping: false,
            cancel: cancel.clone(),
            cut: Some(cut_tx),
        };
        c.last_seq.insert(sid.clone(), c.seq);
        c.turns.insert(sid.clone(), turn);
        cx.notify();
        Some((c.client.clone(), c.doc_id.clone(), c.deck_rev))
    });
    let Ok(Some((client, doc, deck_rev))) = started else { return Outcome::Rejected };

    let (tx, mut rx) = mpsc::unbounded::<StreamEvent>();
    let stream_cancel = cancel.clone();
    let id = sid.clone();
    let reading = cx.background_executor().spawn(async move {
        let on_event = move |event: StreamEvent| {
            let _ = tx.unbounded_send(event);
            !stream_cancel.load(Ordering::Relaxed)
        };
        match ask {
            Some(a) => {
                let request = SendMessageRequest {
                    text: a.text,
                    slide: a.slide,
                    neighbors: Some(a.neighbors),
                    attachments: a.attachments.iter().map(|x| x.id.clone()).collect(),
                    // 학생의 메모를 튜터에게 보이기: only an off switch travels.
                    memos: (!a.memos).then_some(false),
                };
                client.send_message(&doc, &id, deck_rev, &request, on_event)
            }
            None => client.prime(&doc, &id, deck_rev, &PrimeRequest { slide, neighbors: Some(neighbors) }, on_event),
        }
    });

    let mut state = TurnState { outcome: Outcome::Disconnected, finished: false, got_done: false };
    let mut cut = cut_rx.fuse();
    let was_cut;
    loop {
        // Drained to its end by try_recv: select! would skip it (a finished stream) and wait for `cut` alone.
        if rx.is_terminated() {
            was_cut = false;
            break;
        }
        let next = futures::select_biased! {
            _ = cut => None,
            event = rx.next() => Some(event),
        };
        let Some(Some(first)) = next else {
            was_cut = next.is_none();
            break;
        };
        let mut batch = vec![first];
        while let Ok(event) = rx.try_recv() {
            batch.push(event);
        }
        let alive = this.update(cx, |c, cx| {
            for event in batch {
                c.apply(&sid, event, &mut state, cx);
            }
            cx.notify();
        });
        if alive.is_err() {
            cancel.store(true, Ordering::Relaxed);
            return Outcome::Aborted;
        }
        cx.background_executor().timer(RENDER_EVERY).await;
    }
    let result = if was_cut {
        // The reader ends at its next event (it was told to stop); its result does not matter any more.
        reading.detach();
        Ok(())
    } else {
        reading.await
    };

    let _ = this.update(cx, |c, cx| {
        let had_start = c.turns.get(&sid).is_some_and(|t| t.user.is_some());
        match result {
            _ if was_cut => {
                if !state.finished {
                    state.outcome = Outcome::Aborted;
                }
            }
            Ok(()) => {
                if !state.finished {
                    c.notice(m.connection_lost_reload.into(), cx);
                }
            }
            Err(e) if !state.finished && !had_start => {
                state.outcome = Outcome::Rejected;
                c.notice(e.to_string(), cx);
            }
            Err(e) if !state.finished => c.notice((m.connection_lost)(&turn_message(&e)), cx),
            Err(_) => {}
        }
        c.turns.remove(&sid);
        cx.notify();
    });
    let Ok(()) = this.update(cx, |c, cx| {
        // Without `done` the saved messages never came: what the server saved (it saves an aborted turn shortly after).
        if !state.got_done && state.outcome != Outcome::Rejected {
            resync(c, sid.clone(), cx);
        }
        c.refresh_list(cx);
        cx.emit(ChatEvent::NotesChanged);
    }) else {
        return state.outcome;
    };
    state.outcome
}

fn turn_message(e: &TurnError) -> String {
    e.to_string()
}

/// Loads the chat a few times until no answer is still being written.
fn resync(chat: &mut Chat, sid: String, cx: &mut Context<Chat>) {
    let client = chat.client.clone();
    let doc = chat.doc_id.clone();
    cx.spawn(async move |this, cx| {
        for attempt in 0..6 {
            cx.background_executor().timer(Duration::from_millis(if attempt == 0 { 300 } else { 700 })).await;
            let (client, doc, id) = (client.clone(), doc.clone(), sid.clone());
            let Ok(s) = cx.background_executor().spawn(async move { client.session(&doc, &id) }).await else { return };
            let streaming = s.messages.iter().any(|m| m.status == MessageStatus::Streaming);
            let shown = this.update(cx, |c, cx| {
                if c.session_id.as_deref() == Some(&sid) {
                    c.session = Some(s);
                    cx.notify();
                }
            });
            if shown.is_err() || !streaming {
                return;
            }
        }
    })
    .detach();
}
