//! The 채팅 tab (web ChatPanel.tsx, MessageList.tsx, Composer.tsx, ChatHistory.tsx, LlmSwitchDialog.tsx): the header
//! (the slide a question is about — the viewed one or the pinned one —, ±N neighbors, 대화 기록 and 새 대화, the chat's
//! LLM, which opens the switch dialog), the messages (questions; answers in Markdown while they stream; the card of
//! the deck sent to the LLM; where the LLM changed), the empty states and the composer (Enter sends, Shift+Enter is a
//! new line; 중지 while an answer is written).

use std::collections::HashMap;
use std::rc::Rc;

use es_api::{ChatMessage, MessageKind, MessageRole, MessageStatus, ProviderInfo};
use es_core::providers::ProviderChoice;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::chat::{Ask, Chat, ChatEvent, NEIGHBOR_OPTIONS, PENDING_ASSISTANT_ID};
use crate::digest::llm_label;
use crate::markdown;

/// Near the bottom by this much: a streaming answer keeps the list at the bottom.
const STICK_PX: f32 = 80.;

pub enum ChatPanelEvent {
    GoTo(u32),
    /// The pinned slide (None: the viewed one).
    Pinned(Option<u32>),
    NeighborsChanged(u32),
    /// The chat shown (kept per lecture).
    Selected(Option<String>),
    SessionCreated,
    NotesChanged,
}

impl EventEmitter<ChatPanelEvent> for ChatPanel {}

pub struct ChatPanel {
    pub chat: Entity<Chat>,
    pub focused: u32,
    pub pinned: Option<u32>,
    pub neighbors: u32,
    pub memos_to_tutor: bool,
    pub providers: Vec<ProviderInfo>,
    /// The LLM of new chats (설정 › 공부).
    pub choice: Option<ProviderChoice>,
    pub digest_ready: bool,
    pub input: Entity<TextareaState>,
    scroll: ScrollHandle,
    scroll_key: (Option<String>, Option<u64>),
    /// Markdown of the answers by message id, with the text it holds.
    views: HashMap<String, (String, Entity<TextViewState>)>,
    extensions: MarkdownExtensions,
    /// The notice after the chat's LLM changed: the chat it belongs to and the new LLM.
    switched: Option<(String, String)>,
    was_running: bool,
    /// The composer's placeholder (as set).
    pub placeholder: String,
    _subs: Vec<Subscription>,
}

impl ChatPanel {
    pub fn new(chat: Entity<Chat>, focused: u32, neighbors: u32, providers: Vec<ProviderInfo>, choice: Option<ProviderChoice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let m = &es_i18n::msg().chat;
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 10).submit_on_enter(true).placeholder((m.placeholder)(focused)));
        let subs = vec![
            cx.observe_in(&chat, window, |this, chat, window, cx| {
                // The composer says whether an answer is being written.
                let running = chat.read(cx).running();
                if running != this.was_running {
                    this.was_running = running;
                    this.update_placeholder(window, cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&chat, window, |this, _, event: &ChatEvent, window, cx| match event {
                ChatEvent::Notice { text, ok } => {
                    let note = if *ok { Notification::success(text.clone()) } else { Notification::error(text.clone()) };
                    window.push_notification(note, cx);
                }
                ChatEvent::Selected(sid) => {
                    this.switched = None;
                    cx.emit(ChatPanelEvent::Selected(sid.clone()));
                }
                ChatEvent::SessionCreated => cx.emit(ChatPanelEvent::SessionCreated),
                ChatEvent::NotesChanged => cx.emit(ChatPanelEvent::NotesChanged),
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { secondary: _, shift: false } = event {
                    this.send(None, window, cx);
                }
            }),
        ];
        ChatPanel {
            chat,
            focused,
            pinned: None,
            neighbors,
            memos_to_tutor: true,
            providers,
            choice,
            digest_ready: false,
            input,
            scroll: ScrollHandle::new(),
            scroll_key: (None, None),
            views: HashMap::new(),
            extensions: markdown::extensions(),
            switched: None,
            was_running: false,
            placeholder: (m.placeholder)(focused),
            _subs: subs,
        }
    }

    /// The slide a question is about.
    pub fn target(&self) -> u32 {
        self.pinned.unwrap_or(self.focused)
    }

    pub fn set_focused(&mut self, slide: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.focused = slide;
        self.update_placeholder(window, cx);
        cx.notify();
    }

    fn update_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().chat;
        let text = if self.chat.read(cx).running() { m.placeholder_running.to_string() } else { (m.placeholder)(self.target()) };
        if text != self.placeholder {
            self.placeholder = text.clone();
            self.input.update(cx, |s, cx| s.set_placeholder(text, window, cx));
        }
    }

    /// Sends the composer's question (or `quick`, a quick question).
    pub fn send(&mut self, quick: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value().to_string();
        let text = quick.map(str::to_string).unwrap_or_else(|| typed.trim().to_string());
        if text.is_empty() || self.chat.read(cx).running() {
            return;
        }
        if self.chat.read(cx).session_id.is_none() && self.choice.is_none() {
            window.push_notification(Notification::error(es_i18n::msg().llm.no_llm), cx);
            return;
        }
        if quick.is_none() {
            self.input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let ask = Ask { text, slide: self.target(), attachments: Vec::new(), neighbors: self.neighbors, memos: self.memos_to_tutor };
        let (choice, input, restore) = (self.choice.clone(), self.input.downgrade(), quick.is_none().then_some(typed));
        let window_handle = window.window_handle();
        self.chat.update(cx, |c, cx| {
            c.ask(
                ask,
                choice,
                move |accepted, cx| {
                    // Not taken: the question comes back (unless something else was typed meanwhile).
                    if let (false, Some(typed)) = (accepted, restore) {
                        let _ = window_handle.update(cx, |_, window, cx| {
                            let _ = input.update(cx, |s, cx| {
                                if s.value().is_empty() {
                                    s.set_value(typed, window, cx);
                                }
                            });
                        });
                    }
                },
                cx,
            )
        });
        self.update_placeholder(window, cx);
    }

    fn new_session(&mut self, cx: &mut Context<Self>) {
        let (choice, slide, neighbors) = (self.choice.clone(), self.target(), self.neighbors);
        self.chat.update(cx, |c, cx| c.new_session(choice, slide, neighbors, cx));
    }

    fn open_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.chat.read(cx).session.as_ref().map(|s| s.summary.clone()) else { return };
        let current = ProviderChoice { provider: session.provider.clone(), model: session.model.clone(), effort: session.effort.clone().unwrap_or_default() };
        let dialog = cx.new(|_| SwitchDialog { providers: self.providers.clone(), current: current.clone(), choice: current });
        let (panel, chat, sid) = (cx.entity().downgrade(), self.chat.downgrade(), session.id.clone());
        let providers = self.providers.clone();
        let m = es_i18n::msg();
        window.open_dialog(cx, move |d, _, _| {
            let (dialog, panel, chat, sid, providers) = (dialog.clone(), panel.clone(), chat.clone(), sid.clone(), providers.clone());
            d.title(m.chat.switch_dialog_title).w(px(460.)).child(dialog.clone()).footer({
                h_flex().w_full().justify_end().gap_2().children([
                    Button::new("switch-cancel").label(m.common.cancel).on_click(|_, window, cx| window.close_dialog(cx)).into_any_element(),
                    Button::new("switch-apply")
                        .primary()
                        .label(m.chat.switch_apply)
                        .on_click(move |_, window, cx| {
                            let next = dialog.read(cx).choice.clone();
                            if next == dialog.read(cx).current {
                                window.close_dialog(cx);
                                return;
                            }
                            let (panel, sid, providers) = (panel.clone(), sid.clone(), providers.clone());
                            let label = llm_label(&providers, &next.provider, &next.model, &next.effort);
                            let _ = chat.update(cx, |c, cx| {
                                c.switch_llm(
                                    next,
                                    move |saved, cx| {
                                        if saved.is_some() {
                                            let _ = panel.update(cx, |p, cx| {
                                                p.switched = Some((sid, label));
                                                cx.notify();
                                            });
                                        }
                                    },
                                    cx,
                                )
                            });
                            window.close_dialog(cx);
                        })
                        .into_any_element(),
                ])
            })
        });
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let chat = self.chat.read(cx);
        let page_count = chat.page_count;
        let running = chat.running();
        let session = chat.session.as_ref().map(|s| s.summary.clone());
        let pinned = self.pinned;
        let focused = self.focused;
        let neighbors = self.neighbors;
        let neighbor_menu = {
            let panel = cx.entity().downgrade();
            move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                NEIGHBOR_OPTIONS.iter().fold(menu, |menu, n| {
                    let (panel, n) = (panel.clone(), *n);
                    menu.item(PopupMenuItem::new(format!("±{n}")).checked(n == neighbors).on_click(move |_, _, cx| {
                        let _ = panel.update(cx, |p, cx| {
                            p.neighbors = n;
                            cx.emit(ChatPanelEvent::NeighborsChanged(n));
                            cx.notify();
                        });
                    }))
                })
            }
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .px_3()
            .py_1p5()
            .gap_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("chat-viewed")
                    .xsmall()
                    .ghost()
                    .label(format!("p.{focused} / {page_count}"))
                    .tooltip(m.viewed_slide)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(focused)))),
            )
            .child(
                Button::new("chat-pin")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Pin)
                    .label(match pinned {
                        Some(s) => (m.pinned)(s),
                        None => m.pin.to_string(),
                    })
                    .selected(pinned.is_some())
                    .tooltip(if pinned.is_some() { m.unpin_title } else { m.pin_title })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pinned = match this.pinned {
                            Some(_) => None,
                            None => Some(this.focused),
                        };
                        cx.emit(ChatPanelEvent::Pinned(this.pinned));
                        this.update_placeholder(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("chat-neighbors")
                    .xsmall()
                    .ghost()
                    .label(format!("{} ±{neighbors}", m.neighbors))
                    .dropdown_caret(true)
                    .tooltip(m.neighbors_title)
                    .dropdown_menu(neighbor_menu),
            )
            .child(div().flex_1())
            .child(self.history_button(cx))
            .when_some(session, |row, s| {
                let label = llm_label(&self.providers, &s.provider, &s.model, s.effort.as_deref().unwrap_or(""));
                let title = if running { (m.switch_title_running)(&label) } else { (m.switch_title)(&label) };
                let provider = es_core::providers::provider_label(&self.providers, &s.provider);
                row.child(
                    Button::new("chat-llm")
                        .xsmall()
                        .outline()
                        .label(es_core::llm_choice::short_provider_label(&provider).to_string())
                        .dropdown_caret(true)
                        .disabled(running)
                        .tooltip(title)
                        .on_click(cx.listener(|this, _, window, cx| this.open_switch(window, cx))),
                )
            })
    }

    /// 대화 기록: the chats (newest first), the shown one checked, each deletable; 새 대화 at the end.
    fn history_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().chat;
        let chat = self.chat.read(cx);
        let sessions = chat.sessions.clone();
        let current = chat.session_id.clone();
        let running = chat.running();
        let can_start = !running && self.choice.is_some();
        let label = match &sessions {
            Some(list) if !list.is_empty() => (m.history_title)(list.len()),
            _ => m.history.to_string(),
        };
        let panel = cx.entity().downgrade();
        let chat_entity = self.chat.downgrade();
        let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let mut menu = menu;
            match &sessions {
                None => menu = menu.item(PopupMenuItem::new(m.loading).disabled(true)),
                Some(list) if list.is_empty() => menu = menu.item(PopupMenuItem::new(m.no_history).disabled(true)),
                Some(list) => {
                    for s in list {
                        let when = es_i18n::format_time(&s.created_at);
                        let row = format!("{} · {} · {}", if s.title.is_empty() { when.clone() } else { s.title.clone() }, (m.message_count)(s.message_count), when);
                        let (chat, id) = (chat_entity.clone(), s.id.clone());
                        menu = menu.item(PopupMenuItem::new(row).checked(current.as_deref() == Some(s.id.as_str())).on_click(move |_, _, cx| {
                            let _ = chat.update(cx, |c, cx| c.select(Some(id.clone()), cx));
                        }));
                    }
                    if let Some(id) = current.clone() {
                        let chat = chat_entity.clone();
                        menu = menu.separator().item(PopupMenuItem::new(m.delete).disabled(running).on_click(move |_, window, cx| {
                            let (chat, id) = (chat.clone(), id.clone());
                            window.open_alert_dialog(cx, move |alert, _, _| {
                                let (chat, id) = (chat.clone(), id.clone());
                                alert
                                    .title(m.delete_confirm_title)
                                    .description(m.delete_confirm_message)
                                    .show_cancel(true)
                                    .cancel_text(es_i18n::msg().common.cancel)
                                    .ok_text(m.delete_confirm_label)
                                    .ok_variant(ButtonVariant::Danger)
                                    .on_ok(move |_, _, cx| {
                                        let _ = chat.update(cx, |c, cx| c.delete_session(id.clone(), cx));
                                        true
                                    })
                            });
                        }));
                    }
                }
            }
            let panel = panel.clone();
            menu.separator().item(PopupMenuItem::new(m.start).disabled(!can_start).on_click(move |_, _, cx| {
                let _ = panel.update(cx, |p, cx| p.new_session(cx));
            }))
        };
        Button::new("chat-history").xsmall().ghost().icon(IconName::MessageCircle).label(label).dropdown_caret(true).dropdown_menu(menu)
    }

    /// The markdown view of an answer, kept in step with its text.
    fn view(&mut self, id: &str, text: &str, cx: &mut Context<Self>) -> Entity<TextViewState> {
        if let Some((held, view)) = self.views.get_mut(id) {
            if held != text {
                *held = text.to_string();
                markdown::set_text(view, text, cx);
            }
            return view.clone();
        }
        let view = markdown::new_view(text, cx);
        self.views.insert(id.to_string(), (text.to_string(), view.clone()));
        view
    }

    fn message(&mut self, message: &ChatMessage, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let slide = message.slide;
        if message.role == MessageRole::User {
            return h_flex()
                .w_full()
                .justify_end()
                .child(
                    v_flex()
                        .max_w(relative(0.85))
                        .gap_1()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(theme.secondary)
                        .child(
                            div()
                                .id(SharedString::from(format!("q-slide-{}", message.id)))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .cursor(CursorStyle::PointingHand)
                                .child(format!("p.{slide}"))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(slide)))),
                        )
                        .child(div().text_sm().child(message.text.clone())),
                )
                .into_any_element();
        }
        let chat = self.chat.read(cx);
        let stopping = live && chat.live().is_some_and(|t| t.stopping);
        let status = if live { chat.live().and_then(|t| t.status.clone()) } else { None };
        let pending = message.id == PENDING_ASSISTANT_ID;
        let has_text = !message.text.trim().is_empty();
        let waiting = if stopping {
            Some(m.stopping.to_string())
        } else if live && !has_text {
            Some(status.clone().unwrap_or_else(|| if pending { m.requesting.to_string() } else { m.thinking.to_string() }))
        } else if live {
            status.clone()
        } else {
            None
        };
        let body = has_text.then(|| {
            let view = self.view(&message.id, &message.text, cx);
            div().text_sm().child(markdown::render(&view, &self.extensions))
        });
        let note = match message.status {
            MessageStatus::Error => Some((m.answer_failed)(message.error.as_deref().unwrap_or(""))),
            MessageStatus::Aborted => Some(m.answer_aborted.to_string()),
            MessageStatus::Streaming if !live => Some(m.unfinished_elsewhere.to_string()),
            _ => None,
        };
        let copy = (has_text && !live).then(|| {
            let text = message.text.clone();
            Button::new(SharedString::from(format!("copy-{}", message.id))).xsmall().ghost().icon(IconName::Copy).tooltip(m.copy_title).on_click(move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                window.push_notification(Notification::success(es_i18n::msg().chat.copied), cx);
            })
        });
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(m.tutor))
                    .children(copy),
            )
            .children(body)
            .when_some(waiting, |col, text| col.child(h_flex().gap_1p5().text_xs().text_color(theme.muted_foreground).child(Icon::new(IconName::LoaderCircle).xsmall()).child(text)))
            .when_some(note, |col, text| col.child(div().text_xs().text_color(theme.danger).child(text)))
            .into_any_element()
    }

    /// The card of a priming turn (its question is not shown).
    fn prime_card(&self, message: &ChatMessage, live: bool, cx: &App) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme();
        let n = self.chat.read(cx).page_count;
        let (text, tone) = match message.status {
            _ if live => (((m.prime_sending)(n)), theme.muted_foreground),
            MessageStatus::Complete => ((m.prime_sent)(n), theme.muted_foreground),
            MessageStatus::Aborted => ((m.prime_aborted)(n), theme.warning),
            MessageStatus::Error | MessageStatus::Streaming => ((m.prime_failed_card)(n), theme.danger),
        };
        h_flex()
            .gap_2()
            .px_3()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(tone)
            .child(Icon::new(if live { IconName::LoaderCircle } else { IconName::BookOpen }).xsmall())
            .child(text)
            .into_any_element()
    }

    fn switch_marker(&self, label: String, cx: &App) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().h(px(1.)).bg(theme.border))
            .child((es_i18n::msg().chat.switch_marker)(&label))
            .child(div().flex_1().h(px(1.)).bg(theme.border))
            .into_any_element()
    }

    fn rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let chat = self.chat.read(cx);
        let messages = chat.messages();
        let live_id = chat.live_answer_id();
        let switches = chat.session.as_ref().map(|s| s.summary.switches.clone()).unwrap_or_default();
        let mut rows = Vec::new();
        // A switch made before any message.
        for s in switches.iter().filter(|s| s.after_message_id.is_none()) {
            rows.push(self.switch_marker(llm_label(&self.providers, &s.to.provider, &s.to.model, s.to.effort.as_deref().unwrap_or("")), cx));
        }
        for message in &messages {
            let live = live_id.as_deref() == Some(message.id.as_str());
            match (message.kind, message.role) {
                (MessageKind::Prime, MessageRole::User) => {}
                (MessageKind::Prime, MessageRole::Assistant) => rows.push(self.prime_card(message, live, cx)),
                _ => rows.push(self.message(message, live, cx)),
            }
            for s in switches.iter().filter(|s| s.after_message_id.as_deref() == Some(message.id.as_str())) {
                rows.push(self.switch_marker(llm_label(&self.providers, &s.to.provider, &s.to.model, s.to.effort.as_deref().unwrap_or("")), cx));
            }
        }
        rows
    }

    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let chat = self.chat.read(cx);
        let center = |content: Vec<AnyElement>| v_flex().flex_1().items_center().justify_center().gap_3().px_6().text_center().children(content).into_any_element();
        let muted = |text: String| div().text_sm().text_color(theme.muted_foreground).child(text).into_any_element();
        if chat.creating() {
            return center(vec![muted(m.creating.into())]);
        }
        if chat.session_id.is_none() {
            let llm = match &self.choice {
                Some(c) => llm_label(&self.providers, &c.provider, &c.model, &c.effort),
                None => m.llm_fallback.into(),
            };
            let mut items = vec![
                Icon::new(IconName::GraduationCap).large().text_color(theme.muted_foreground).into_any_element(),
                div().text_lg().font_weight(FontWeight::SEMIBOLD).child(m.empty_title).into_any_element(),
                muted((m.empty_intro)(&llm, chat.page_count, self.digest_ready, self.neighbors)),
            ];
            items.push(match &self.choice {
                Some(_) => Button::new("chat-start").primary().small().label(m.start_session).on_click(cx.listener(|this, _, _, cx| this.new_session(cx))).into_any_element(),
                None => h_flex().gap_1p5().text_sm().text_color(theme.warning).child(Icon::new(IconName::TriangleAlert).small()).child(es_i18n::msg().llm.no_llm).into_any_element(),
            });
            items.push(
                v_flex()
                    .gap_1()
                    .pt_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .children([m.tip_keys, m.tip_pin, m.tip_notes, m.tip_digest].map(|t| div().child(format!("· {t}"))))
                    .into_any_element(),
            );
            return center(items);
        }
        match &chat.session {
            None => center(vec![muted(m.loading_session.into())]),
            Some(s) if !s.summary.primed && !chat.running() => center(vec![
                muted(m.not_primed.into()),
                Button::new("chat-prime")
                    .primary()
                    .small()
                    .icon(IconName::BookOpen)
                    .label(m.prime_all)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let (slide, n) = (this.target(), this.neighbors);
                        this.chat.update(cx, |c, cx| c.prime(slide, n, cx));
                    }))
                    .into_any_element(),
                muted(m.prime_later.into()),
            ]),
            Some(_) => center(vec![muted(m.type_question.into())]),
        }
    }

    fn composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let chat = self.chat.read(cx);
        let running = chat.running();
        let can_stop = chat.live().is_some_and(|t| !t.stopping);
        let target = self.target();
        let pinned = self.pinned.is_some();
        let page_count = chat.page_count;
        let span = (self.neighbors > 0).then(|| ((target.saturating_sub(self.neighbors)).max(1), (target + self.neighbors).min(page_count)));
        let target_title = format!("{}{}", if pinned { m.target_pinned } else { m.target_focused }, span.map(|(a, b)| (m.with_neighbors)(a, b)).unwrap_or_default());
        let empty = self.input.read(cx).value().trim().is_empty();
        let quick = (!running && empty).then(|| {
            h_flex().gap_1().flex_wrap().children(m.quick_prompts.iter().enumerate().map(|(i, q)| {
                Button::new(("chat-quick", i)).xsmall().outline().label(*q).on_click(cx.listener(move |this, _, window, cx| this.send(Some(q), window, cx)))
            }))
        });
        let action = if running {
            Button::new("chat-stop").small().danger().icon(IconName::Square).label(m.stop).tooltip(m.stop_title).disabled(!can_stop).on_click(cx.listener(|this, _, window, cx| {
                this.chat.update(cx, |c, cx| c.stop(cx));
                this.update_placeholder(window, cx);
            }))
        } else {
            Button::new("chat-send").small().primary().icon(IconName::Send).label(m.send).tooltip(m.send_title).disabled(empty).on_click(cx.listener(|this, _, window, cx| this.send(None, window, cx)))
        };
        v_flex()
            .flex_none()
            .gap_1p5()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .children(quick)
            .child(div().px_2().py_1p5().rounded_md().border_1().border_color(theme.input).bg(theme.background).child(Textarea::new(&self.input).appearance(false)))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("chat-target")
                            .text_xs()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme.secondary)
                            .when(pinned, |d| d.cursor(CursorStyle::PointingHand).on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(target)))))
                            .child(format!("p.{target}"))
                            .tooltip(move |window, cx| Tooltip::new(target_title.clone()).build(window, cx)),
                    )
                    .child(div().flex_1())
                    .child(action),
            )
    }
}

impl Render for ChatPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let has_messages = self.chat.read(cx).session.as_ref().is_some_and(|s| !s.messages.is_empty()) || self.chat.read(cx).live().is_some();
        let key = self.chat.read(cx).scroll_key();
        // Another chat, or a turn started: to the bottom. Streaming near the bottom: stay there.
        let near_bottom = {
            let (offset, max) = (self.scroll.offset(), self.scroll.max_offset());
            -f32::from(offset.y) >= f32::from(max.y) - STICK_PX
        };
        if key != self.scroll_key || (near_bottom && self.chat.read(cx).live().is_some()) {
            self.scroll_key = key;
            self.scroll.scroll_to_bottom();
        }
        let sid = self.chat.read(cx).session_id.clone();
        let notice = self.switched.clone().filter(|(s, _)| Some(s) == sid.as_ref()).map(|(_, label)| {
            h_flex()
                .flex_none()
                .mx_3()
                .mt_2()
                .px_3()
                .py_1p5()
                .gap_2()
                .rounded_md()
                .bg(theme.secondary)
                .text_xs()
                .child(div().flex_1().child((es_i18n::msg().chat.switch_notice)(&label)))
                .child(Button::new("chat-close-notice").xsmall().ghost().icon(IconName::Close).tooltip(es_i18n::msg().chat.close_notice).on_click(cx.listener(|this, _, _, cx| {
                    this.switched = None;
                    cx.notify();
                })))
        });
        let body = if has_messages {
            let rows = self.rows(cx);
            v_flex().id("chat-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).px_3().py_3().gap_3().children(rows).into_any_element()
        } else {
            self.empty(cx)
        };
        v_flex().size_full().child(self.header(cx)).children(notice).child(body).child(self.composer(cx))
    }
}

/// LLM 바꾸기: the picker for the shown chat.
struct SwitchDialog {
    providers: Vec<ProviderInfo>,
    current: ProviderChoice,
    choice: ProviderChoice,
}

impl Render for SwitchDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity().downgrade();
        let on_change: crate::llm::OnChoice = Rc::new(move |choice, _, cx| {
            let _ = me.update(cx, |d, cx| {
                d.choice = choice;
                cx.notify();
            });
        });
        let m = &es_i18n::msg().chat;
        let current = llm_label(&self.providers, &self.current.provider, &self.current.model, &self.current.effort);
        v_flex()
            .gap_3()
            .child(div().text_sm().child((m.switch_current)(&current)))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(m.switch_dialog_about))
            .child(crate::llm::provider_picker("chat-switch", Some(&self.providers), Some(&self.choice), on_change, cx))
    }
}
