//! The 채팅 tab (web ChatPanel.tsx, MessageList.tsx, Composer.tsx, ChatHistory.tsx, LlmSwitchDialog.tsx): the header
//! (the slide a question is about — the viewed one or the pinned one —, ±N neighbors, 대화 기록 and 새 대화, the chat's
//! LLM, which opens the switch dialog), the messages (questions; answers in Markdown while they stream; the card of
//! the deck sent to the LLM; where the LLM changed), the empty states and the composer (Enter sends, Shift+Enter is a
//! new line; 중지 while an answer is written).

use std::collections::HashMap;
use std::rc::Rc;

use es_api::{ChatMessage, MessageKind, MessageRole, MessageStatus, ProviderInfo};
use es_core::chat::{
    AnswerBody, AnswerNote, CHAT_WINDOW, ChatRow, ChatWindow, ContextChip, LiveLine, PrimeIcon, PrimeTitle, PrimeTone, Waiting, answer_view, chat_rows,
    describe_context, offers_prime_retry, prime_card, prime_card_details,
};
use es_api::Client;
use es_core::attachments::{
    AttachmentLabel, AttachmentTitle, Chip, ChipAction, ChipHint, ChipState, DefaultQuestion, MAX_ATTACHMENT_MB, RegionWhat, SUPPORTED_IMAGE_FORMATS,
    annotation_attach_plan, chip_hint, chip_label, default_question, free_slots, is_uploading, ready_attachments, region_request,
};
use es_core::annotations::{item_bounds, union_rects};
use es_core::course_context::{CourseSentence, can_open_files};
use es_core::types::{AnnotationItem, Attachment, AttachmentKind, LlmSwitch, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS, Recovery, RegionRect};
use es_core::usage::{
    LimitItemKind, LimitLevel, LimitsNote, UsageHeading, UsageTitleLine, WindowLength, WindowName, limits_title, session_usage_summary, unrecorded_answers,
    usage_bar, usage_bar_redraw_at, usage_line, usage_title,
};
use es_core::providers::ProviderChoice;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Paste, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::chat::{Ask, Chat, ChatEvent, NEIGHBOR_OPTIONS, PENDING_USER_ID};
use crate::digest::llm_label;
use crate::markdown;

/// Near the bottom by this much: a streaming answer keeps the list at the bottom.
const STICK_PX: f32 = 80.;

pub enum ChatPanelEvent {
    /// 이전 강의 정리본 만들기: these lectures (id, title).
    DigestLectures(Vec<(String, String)>),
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
    /// A message to scroll to once its chat shows (a 질문 표시 was clicked), and the one lit for a moment.
    reveal: Option<String>,
    lit: Option<(String, Task<()>)>,
    /// The lecture's course: what the LLM gets about the earlier lectures (None: in no course).
    pub course: Option<CourseInfo>,
    /// The attachments waiting for the next question.
    pub chips: ChipState,
    /// "최근 N분 포함": the lecture is being recorded and its questions carry the recent speech (set by the workspace).
    pub speech: Option<es_core::recording::recorder::SpeechChip>,
    chip_seq: u64,
    /// The usage bar draws itself again then (a limit window resets, …).
    redraw: Option<(u64, Task<()>)>,
    /// The rendered window of the shown chat: its id and how many of the last messages (ChatWindow).
    window: (Option<String>, usize),
    /// The composer's placeholder (as set).
    pub placeholder: String,
    _subs: Vec<Subscription>,
}

impl ChatPanel {
    pub fn new(chat: Entity<Chat>, focused: u32, neighbors: u32, providers: Vec<ProviderInfo>, choice: Option<ProviderChoice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let m = &es_i18n::msg().chat;
        let chat_doc = chat.read(cx).doc_id.clone();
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
            window: (None, CHAT_WINDOW),
            redraw: None,
            chips: ChipState { doc_id: Some(chat_doc), items: Vec::new() },
            speech: None,
            course: None,
            reveal: None,
            lit: None,
            chip_seq: 0,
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
        let mut text = quick.map(str::to_string).unwrap_or_else(|| typed.trim().to_string());
        if self.chat.read(cx).running() {
            return;
        }
        if is_uploading(&self.chips.items) {
            window.push_notification(Notification::warning(es_i18n::msg().attach.still_uploading), cx);
            return;
        }
        let attachments: Vec<Attachment> = ready_attachments(&self.chips.items).into_iter().cloned().collect();
        if text.is_empty() && !attachments.is_empty() {
            // Only attachments: the default question about them.
            let kinds: Vec<AttachmentKind> = attachments.iter().map(|a| a.kind).collect();
            let a = &es_i18n::msg().attach;
            text = match default_question(&kinds) {
                DefaultQuestion::ExplainRegion => a.explain_region.into(),
                DefaultQuestion::ExplainImage => a.explain_image.into(),
            };
        }
        if text.is_empty() {
            return;
        }
        if self.chat.read(cx).session_id.is_none() && self.choice.is_none() {
            window.push_notification(Notification::error(es_i18n::msg().llm.no_llm), cx);
            return;
        }
        if quick.is_none() {
            self.input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        // The chips go with the question (back in front of new ones if it is not taken).
        let chips = std::mem::take(&mut self.chips.items);
        let doc = self.chips.doc_id.clone();
        let ask = Ask { text, slide: self.target(), attachments, neighbors: self.neighbors, memos: self.memos_to_tutor };
        let (choice, input, restore) = (self.choice.clone(), self.input.downgrade(), quick.is_none().then_some(typed));
        let panel = cx.entity().downgrade();
        let window_handle = window.window_handle();
        self.chat.update(cx, |c, cx| {
            c.ask(
                ask,
                choice,
                move |accepted, cx| {
                    if accepted {
                        return;
                    }
                    // Not taken: the question comes back (unless something else was typed meanwhile), and its chips.
                    let _ = window_handle.update(cx, |_, window, cx| {
                        if let Some(typed) = restore {
                            let _ = input.update(cx, |s, cx| {
                                if s.value().is_empty() {
                                    s.set_value(typed, window, cx);
                                }
                            });
                        }
                        let _ = panel.update(cx, |p, cx| {
                            p.chips.apply(ChipAction::Restore { doc_id: doc, items: chips });
                            cx.notify();
                        });
                    });
                },
                cx,
            )
        });
        self.update_placeholder(window, cx);
        cx.notify();
    }

    fn add_chip(&mut self, chip: Chip, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if free_slots(&self.chips.items) == 0 {
            window.push_notification(Notification::warning((es_i18n::msg().attach.limit)(MAX_ATTACHMENTS, 1)), cx);
            return false;
        }
        let added = self.chips.apply(ChipAction::Add(chip));
        cx.notify();
        added
    }

    /// Images (name, bytes) for the next question: each checked, then uploaded (its chip shows meanwhile).
    pub fn attach_images(&mut self, files: Vec<(String, Vec<u8>)>, pasted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let a = &es_i18n::msg().attach;
        let mut refused = Vec::new();
        for (name, bytes) in files {
            if bytes.len() > MAX_ATTACHMENT_BYTES {
                let size = format!("{:.1} MB", bytes.len() as f64 / 1024. / 1024.);
                window.push_notification(Notification::error((a.too_large_file)(MAX_ATTACHMENT_MB, &name, &size)), cx);
                continue;
            }
            if es_api::image_content_type(&bytes).is_none() {
                refused.push(name);
                continue;
            }
            self.chip_seq += 1;
            let chip = Chip::image(self.chip_seq, &name, pasted);
            let key = chip.key.clone();
            if !self.add_chip(chip, window, cx) {
                break;
            }
            let (client, doc) = (self.chat.read(cx).client().clone(), self.chat.read(cx).doc_id.clone());
            let label = name.clone();
            cx.spawn_in(window, async move |this, cx| {
                let file_name = (!label.is_empty()).then_some(label.clone());
                let result = cx.background_executor().spawn(async move { client.upload_attachment(&doc, bytes, file_name.as_deref()) }).await;
                let _ = this.update_in(cx, |p, window, cx| {
                    match result {
                        Ok(attachment) => {
                            p.chips.apply(ChipAction::Ready { key, attachment });
                        }
                        Err(e) => {
                            p.chips.apply(ChipAction::Remove { keys: vec![key] });
                            let shown = if label.is_empty() { es_i18n::msg().attach.image.to_string() } else { label };
                            window.push_notification(Notification::error((es_i18n::msg().attach.attach_failed)(&shown, &e.to_string())), cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if !refused.is_empty() {
            window.push_notification(Notification::error((a.only_images)(SUPPORTED_IMAGE_FORMATS, &refused.join(", "))), cx);
        }
    }

    /// 이미지 첨부: the file picker.
    fn pick_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let files = cx.background_executor().spawn(async move { read_files(&paths) }).await;
            let _ = this.update_in(cx, |p, window, cx| p.attach_images(files, false, window, cx));
        })
        .detach();
    }

    /// ⌘V with an image on the clipboard: it is attached (text is pasted as text).
    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else { return false };
        let mut files = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => files.push((String::new(), image.bytes().to_vec())),
                ClipboardEntry::ExternalPaths(paths) => files.extend(read_files(paths.paths()).into_iter().filter(|(_, b)| es_api::image_content_type(b).is_some())),
                ClipboardEntry::String(_) => {}
            }
        }
        if files.is_empty() {
            return false;
        }
        self.attach_images(files, true, window, cx);
        true
    }

    /// A region of slide `slide` for the next question (its chip shows while the server crops it); `ask`: then asked
    /// about at once (the region menu's 이 부분 설명해줘).
    #[allow(clippy::too_many_arguments)]
    pub fn attach_region(
        &mut self,
        slide: u32,
        rect: RegionRect,
        item: Option<&AnnotationItem>,
        members: Vec<String>,
        ask: bool,
        ink: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chip_seq += 1;
        let chip = Chip::region(self.chip_seq, slide, rect, item, members);
        let key = chip.key.clone();
        if !self.add_chip(chip, window, cx) {
            return;
        }
        let chat = self.chat.read(cx);
        let (client, doc, rev) = (chat.client().clone(), chat.doc_id.clone(), chat.deck_rev);
        let request = region_request(slide, rect, item, ink);
        let from_item = item.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.create_region(&doc, rev, &request) }).await;
            let _ = this.update_in(cx, |p, window, cx| {
                match result {
                    Ok(attachment) => {
                        p.chips.apply(ChipAction::Ready { key, attachment });
                        if ask && p.chat.read(cx).running() {
                            window.push_notification(Notification::info(es_i18n::msg().attach.region_attached_busy), cx);
                        } else if ask {
                            p.send(Some(es_i18n::msg().attach.explain_region), window, cx);
                        }
                    }
                    Err(e) => {
                        p.chips.apply(ChipAction::Remove { keys: vec![key] });
                        let a = &es_i18n::msg().attach;
                        let failed = if from_item { a.annotation_failed } else { a.region_failed };
                        window.push_notification(Notification::error(failed(&e.to_string())), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 📎 첨부 of 필기: a region of each item not in the composer yet (every 펜 stroke together as one), as many as fit.
    pub fn attach_items(&mut self, slide: u32, items: &[AnnotationItem], ink: bool, window: &mut Window, cx: &mut Context<Self>) {
        let refs: Vec<&AnnotationItem> = items.iter().collect();
        let plan = annotation_attach_plan(&self.chips.items, &refs);
        let a = &es_i18n::msg().attach;
        if plan.refused > 0 {
            window.push_notification(Notification::warning((a.limit)(MAX_ATTACHMENTS, plan.refused)), cx);
        } else if plan.attached > 0 {
            let text = if plan.attached == items.len() { a.already_attached.to_string() } else { (a.some_already_attached)(plan.attached) };
            window.push_notification(Notification::info(text), cx);
        }
        let units: Vec<(AnnotationItem, RegionRect, Vec<String>)> = plan
            .take
            .iter()
            .map(|u| {
                let rect = if u.members.len() == 1 { item_bounds(u.item) } else { union_rects(&u.members.iter().map(|m| item_bounds(m)).collect::<Vec<_>>()) };
                let members = if u.members.len() == 1 { Vec::new() } else { u.members.iter().map(|m| m.id.clone()).collect() };
                (u.item.clone(), rect, members)
            })
            .collect();
        for (item, rect, members) in units {
            self.attach_region(slide, rect, Some(&item), members, false, ink, window, cx);
        }
    }

    /// A Q&A of the notes or a 질문 표시: its chat, scrolled to the question, lit for a moment.
    pub fn reveal(&mut self, session_id: String, message_id: String, cx: &mut Context<Self>) {
        self.chat.update(cx, |c, cx| c.select(Some(session_id), cx));
        self.reveal = Some(message_id);
        cx.notify();
    }

    fn remove_chip(&mut self, key: String, cx: &mut Context<Self>) {
        // Best effort: the server keeps an unused attachment for 24 h anyway.
        if let Some(a) = self.chips.items.iter().find(|c| c.key == key).and_then(|c| c.attachment.clone()) {
            let chat = self.chat.read(cx);
            let (client, doc) = (chat.client().clone(), chat.doc_id.clone());
            cx.background_executor().spawn(async move { client.delete_attachment(&doc, &a.id) }).detach();
        }
        self.chips.apply(ChipAction::Remove { keys: vec![key] });
        cx.notify();
    }

    /// The chips above the composer.
    fn chips_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.chips.items.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let a = &es_i18n::msg().attach;
        let client = self.chat.read(cx).client().clone();
        let doc = self.chat.read(cx).doc_id.clone();
        Some(
            h_flex()
                .flex_wrap()
                .gap_1p5()
                .children(self.chips.items.iter().map(|chip| {
                    let label = label_text(chip_label(chip));
                    let hint = match chip_hint(chip) {
                        ChipHint::OpenRegion(t) => (a.open_region_title)(&title_text(t)),
                        ChipHint::OpenImage(t) => (a.open_image_title)(&title_text(t)),
                        ChipHint::Cropping => a.cropping.to_string(),
                        ChipHint::Uploading { percent } => (a.uploading)(percent),
                    };
                    let key = chip.key.clone();
                    let slide = chip.slide.filter(|_| chip.kind == AttachmentKind::Region);
                    let thumb = chip.attachment.as_ref().map(|x| client.url(&Client::attachment_path(&doc, &x.id)));
                    h_flex()
                        .id(SharedString::from(format!("chip-{key}")))
                        .gap_1()
                        .pl_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary)
                        .text_xs()
                        .max_w(px(220.))
                        .child(match (chip.ready(), thumb) {
                            (false, _) => Icon::new(IconName::LoaderCircle).xsmall().into_any_element(),
                            (true, Some(url)) => div().size(px(18.)).rounded_sm().overflow_hidden().child(img(url).size_full().object_fit(ObjectFit::Cover)).into_any_element(),
                            (true, None) => Icon::new(if chip.kind == AttachmentKind::Region { IconName::SquareDashed } else { IconName::Image }).xsmall().into_any_element(),
                        })
                        .child(div().truncate().child(label))
                        .child(Button::new(SharedString::from(format!("chip-remove-{key}"))).xsmall().ghost().icon(IconName::Close).tooltip(a.remove_title).on_click(cx.listener({
                            let key = key.clone();
                            move |this, _, _, cx| this.remove_chip(key.clone(), cx)
                        })))
                        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                        .when_some(slide, |c, slide| c.cursor(CursorStyle::PointingHand).on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(slide)))))
                }))
                .into_any_element(),
        )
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

    fn user_bubble(&self, message: &ChatMessage, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let slide = message.slide;
        let pending = message.id == PENDING_USER_ID;
        let when = if pending { m.sending.to_string() } else { es_i18n::format_time(&message.created_at) };
        v_flex()
            .w_full()
            .items_end()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        Button::new(SharedString::from(format!("q-slide-{}", message.id)))
                            .xsmall()
                            .ghost()
                            .label(format!("p.{slide}"))
                            .tooltip(m.go_to_slide)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(slide)))),
                    )
                    .child(when),
            )
            .when(!message.attachments.is_empty(), |col| col.child(self.thumbs(&message.attachments, cx)))
            .child(
                div()
                    .max_w(relative(0.85))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(theme.secondary)
                    .text_sm()
                    .when(self.lit.as_ref().is_some_and(|(id, _)| *id == message.id), |d| d.border_2().border_color(theme.ring))
                    .child(message.text.clone()),
            )
            .children(self.context_line(&message.id, describe_context(message.context.as_ref()), cx))
            .into_any_element()
    }

    /// A question's attachments: the images and regions, each with its label (a region goes to its slide).
    fn thumbs(&self, attachments: &[Attachment], cx: &mut Context<Self>) -> AnyElement {
        let chat = self.chat.read(cx);
        let (client, doc) = (chat.client().clone(), chat.doc_id.clone());
        let panel = cx.entity().downgrade();
        let go = Rc::new(move |slide: u32, cx: &mut App| {
            let _ = panel.update(cx, |_, cx| cx.emit(ChatPanelEvent::GoTo(slide)));
        });
        attachment_thumbs(&client, &doc, attachments, true, go, cx)
    }

    /// What the LLM was given with a question, one chip each.
    fn context_line(&self, id: &str, chips: Vec<ContextChip>, cx: &App) -> Option<AnyElement> {
        if chips.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let m = &es_i18n::msg().chat;
        let id = SharedString::from(format!("ctx-{id}"));
        Some(
            h_flex()
                .id(id)
                .flex_wrap()
                .justify_end()
                .gap_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .children(chips.iter().map(|c| {
                    let (icon, text) = context_chip(c);
                    h_flex().gap_1().px_1p5().rounded_sm().bg(theme.muted).children(icon.map(|i| Icon::new(i).xsmall())).child(text)
                }))
                .tooltip({
                    let title = std::iter::once(m.context_title.to_string()).chain(chips.iter().filter_map(context_chip_title).map(str::to_string)).collect::<Vec<_>>().join("\n");
                    move |window, cx| Tooltip::new(title.clone()).build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// An answer (the tutor's, or the deck's overview after priming).
    fn answer(&mut self, message: &ChatMessage, live: bool, retry: Option<&ChatMessage>, retry_prime: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let chat = self.chat.read(cx);
        let (status, stopping) = match chat.live().filter(|_| live) {
            Some(t) => (t.status.clone(), t.stopping),
            None => (None, false),
        };
        let view = answer_view(message, live, status.is_some(), stopping);
        let mut meta = Vec::new();
        if let Some(p) = &message.provider {
            meta.push(llm_label(&self.providers, p, message.model.as_deref().unwrap_or(""), message.effort.as_deref().unwrap_or("")));
        }
        if let (true, Some(ms)) = (view.duration, message.duration_ms) {
            meta.push(es_i18n::format_duration(ms as f64));
        }
        let prime = message.kind == MessageKind::Prime;
        let copy = view.copy.then(|| {
            let text = message.text.clone();
            Button::new(SharedString::from(format!("copy-{}", message.id))).xsmall().ghost().icon(IconName::Copy).tooltip(m.copy_title).on_click(move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                window.push_notification(Notification::success(es_i18n::msg().chat.copied), cx);
            })
        });
        let body = match view.body {
            AnswerBody::Text { .. } => {
                let md = self.view(&message.id, &message.text, cx);
                Some(div().text_sm().child(markdown::render(&md, &self.extensions)).into_any_element())
            }
            AnswerBody::Waiting(w) => Some(
                h_flex()
                    .gap_1p5()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::LoaderCircle).xsmall())
                    .child(match w {
                        Waiting::Requesting => m.requesting,
                        Waiting::ReadingSlides => m.reading_slides,
                        Waiting::Thinking => m.thinking,
                    })
                    .into_any_element(),
            ),
            AnswerBody::Empty => None,
        };
        let live_line = view.live.map(|l| match l {
            LiveLine::Stopping => m.stopping.to_string(),
            LiveLine::Status => status.clone().unwrap_or_default(),
        });
        let note = view.note.map(|n| match n {
            AnswerNote::UnfinishedElsewhere => (IconName::Hourglass, m.unfinished_elsewhere.to_string(), theme.muted_foreground),
            AnswerNote::Failed => (IconName::TriangleAlert, (m.answer_failed)(message.error.as_deref().unwrap_or("")), theme.danger),
            AnswerNote::Aborted => (IconName::Square, m.answer_aborted.to_string(), theme.muted_foreground),
        });
        let usage = message.usage.as_ref().map(|u| {
            let line = usage_line(u);
            let tokens = es_i18n::msg().format.tokens;
            let text = (m.usage_line)(&tokens(line.input), line.cached.map(tokens).as_deref(), &tokens(line.output));
            let title = usage_tooltip(&usage_title(u, UsageHeading::Answer));
            div()
                .id(SharedString::from(format!("usage-{}", message.id)))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        });
        let retry = retry.map(|q| {
            let (text, slide, attachments) = (q.text.clone(), q.slide, q.attachments.clone());
            let n = attachments.len();
            Button::new(SharedString::from(format!("retry-{}", message.id)))
                .xsmall()
                .outline()
                .icon(IconName::RefreshCw)
                .label(m.retry)
                .when(n > 0, |b| b.tooltip((m.retry_with_attachments)(n)))
                .on_click(cx.listener(move |this, _, window, cx| this.retry(text.clone(), slide, attachments.clone(), window, cx)))
        });
        let retry_prime = retry_prime.then(|| {
            Button::new(SharedString::from(format!("retry-prime-{}", message.id)))
                .xsmall()
                .outline()
                .icon(IconName::BookOpen)
                .label(m.retry_prime)
                .tooltip(m.retry_prime_title)
                .on_click(cx.listener(|this, _, _, cx| {
                    let (slide, n) = (this.target(), this.neighbors);
                    this.chat.update(cx, |c, cx| c.prime(slide, n, cx));
                }))
        });
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .gap_1p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(if prime { IconName::BookOpen } else { IconName::GraduationCap }).xsmall())
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(if prime { m.overview } else { m.tutor }))
                    .when(!meta.is_empty(), |row| row.child(div().truncate().child(meta.join(" · "))))
                    .children(copy),
            )
            .children(body)
            .when_some(live_line, |col, text| {
                col.child(h_flex().gap_1p5().text_xs().text_color(theme.muted_foreground).child(Icon::new(IconName::Hourglass).xsmall()).child(text))
            })
            .when_some(note, |col, (icon, text, color)| col.child(h_flex().gap_1p5().text_xs().text_color(color).child(Icon::new(icon).xsmall()).child(text)))
            .children(usage)
            .children(retry)
            .children(retry_prime)
            .into_any_element()
    }

    /// The card of a priming question (the deck sent to the LLM), by its answer's status.
    fn prime_card(&self, message: &ChatMessage, answer: Option<MessageStatus>, cx: &App) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme();
        let n = self.chat.read(cx).page_count;
        let card = prime_card(message, answer);
        let title = match card.title {
            PrimeTitle::Sending => (m.prime_sending)(n),
            PrimeTitle::Sent => (m.prime_sent)(n),
            PrimeTitle::Failed => (m.prime_failed_card)(n),
            PrimeTitle::Aborted => (m.prime_aborted)(n),
            PrimeTitle::Unknown => (m.prime_unknown)(n),
        };
        let icon = match (card.icon, card.title) {
            (_, PrimeTitle::Sending) => IconName::LoaderCircle,
            (PrimeIcon::Deck, _) => IconName::BookOpen,
            (PrimeIcon::Failed, _) => IconName::TriangleAlert,
            (PrimeIcon::Stopped, _) => IconName::Square,
        };
        let tone = match card.tone {
            PrimeTone::Normal => theme.muted_foreground,
            PrimeTone::Failed => theme.danger,
            PrimeTone::Aborted => theme.warning,
        };
        let details = prime_card_details(message.context.as_ref(), &card).iter().map(|c| context_chip(c).1).collect::<Vec<_>>();
        v_flex()
            .gap_1()
            .px_3()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .child(h_flex().gap_2().text_color(tone).child(Icon::new(icon).xsmall()).child(title))
            .when(!details.is_empty(), |c| c.child(div().text_color(theme.muted_foreground).child(details.join(" · "))))
            .into_any_element()
    }

    /// "여기부터 Codex · gpt-5.5": where the chat's LLM changed.
    fn switch_marker(&self, change: &LlmSwitch, index: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let m = &es_i18n::msg().chat;
        let side = |c: &es_core::types::LlmChoice| llm_label(&self.providers, &c.provider, &c.model, c.effort.as_deref().unwrap_or(""));
        let title = (m.switch_marker_title)(&es_i18n::format_time(&change.at), &side(&change.from), &side(&change.to));
        h_flex()
            .id(("switch", index))
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().h(px(1.)).bg(theme.border))
            .child(Icon::new(IconName::Replace).xsmall())
            .child((m.switch_marker)(&side(&change.to)))
            .child(div().flex_1().h(px(1.)).bg(theme.border))
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
            .into_any_element()
    }

    /// 다시 질문하기: the failed or stopped question again (its slide and attachments).
    fn retry(&mut self, text: String, slide: u32, attachments: Vec<es_api::Attachment>, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.read(cx).running() {
            return;
        }
        let ask = Ask { text, slide, attachments, neighbors: self.neighbors, memos: self.memos_to_tutor };
        let choice = self.choice.clone();
        self.chat.update(cx, |c, cx| c.ask(ask, choice, |_, _| {}, cx));
        self.update_placeholder(window, cx);
    }

    fn rows(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = &es_i18n::msg().chat;
        let chat = self.chat.read(cx);
        let messages = chat.messages();
        let live_id = chat.live_answer_id();
        let running = chat.running();
        let session = chat.session.as_ref();
        let switches = session.map(|s| s.summary.switches.clone()).unwrap_or_default();
        let prime_retry = offers_prime_retry(session.map(|s| s.summary.primed), running);
        let sid = chat.session_id.clone();
        if self.window.0 != sid {
            self.window = (sid, CHAT_WINDOW);
        }
        // The message to reveal must be inside the window.
        if let Some(at) = self.reveal.as_ref().and_then(|id| messages.iter().position(|m| &m.id == id)) {
            self.window.1 = self.window.1.max(messages.len() - at);
        }
        let window = ChatWindow::new(&messages, self.window.1);
        let mut out = Vec::new();
        let mut revealed = None;
        if let Some(older) = window.older() {
            let len = messages.len();
            out.push(
                h_flex()
                    .w_full()
                    .justify_center()
                    .gap_2()
                    .child(Button::new("chat-older").xsmall().ghost().icon(IconName::ArrowUp).label((m.show_older)(older)).on_click(cx.listener(move |this, _, _, cx| {
                        this.window.1 = window.limit_after(len, false);
                        cx.notify();
                    })))
                    .when_some(window.all(), |row, all| {
                        row.child(Button::new("chat-all").xsmall().ghost().label((m.show_all)(all)).on_click(cx.listener(move |this, _, _, cx| {
                            this.window.1 = window.limit_after(len, true);
                            cx.notify();
                        })))
                    })
                    .into_any_element(),
            );
        }
        for row in chat_rows(&messages, &switches, window.start, running, prime_retry) {
            match row {
                ChatRow::Switch(i) => out.push(self.switch_marker(&switches[i], i, cx)),
                ChatRow::Message(r) => {
                    let message = &messages[r.index];
                    match (message.role, message.kind) {
                        (MessageRole::User, MessageKind::Prime) => out.push(self.prime_card(message, r.pair_status, cx)),
                        (MessageRole::User, MessageKind::Question) => {
                            if self.reveal.as_deref() == Some(message.id.as_str()) {
                                revealed = Some(out.len());
                            }
                            out.push(self.user_bubble(message, cx))
                        }
                        (MessageRole::Assistant, _) => {
                            let live = live_id.as_deref() == Some(message.id.as_str());
                            out.push(self.answer(message, live, r.retry.map(|u| &messages[u]), r.retry_prime, cx));
                        }
                    }
                }
            }
        }
        match revealed {
            Some(ix) => {
                self.scroll.scroll_to_top_of_item(ix);
                let id = self.reveal.take().unwrap_or_default();
                let clear = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(1600)).await;
                    let _ = this.update(cx, |p, cx| {
                        p.lit = None;
                        cx.notify();
                    });
                });
                self.lit = Some((id, clear));
            }
            // Its chat is there without it (deleted since): nothing to scroll to.
            None if self.chat.read(cx).session.is_some() => self.reveal = None,
            None => {}
        }
        out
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
            if let Some(course) = self.course.as_ref().filter(|c| c.earlier_total > 0) {
                let opens_files = self.choice.as_ref().is_some_and(|c| can_open_files(&self.providers, &c.provider));
                items.push(
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .items_start()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(IconName::Folder).small().flex_none().mt_0p5())
                        .child(div().flex_1().min_w_0().text_left().child(course.sentence(opens_files)))
                        .into_any_element(),
                );
                if !course.missing.is_empty() && self.choice.is_some() {
                    let missing = course.missing.clone();
                    items.push(
                        Button::new("chat-digest-earlier")
                            .small()
                            .ghost()
                            .icon(IconName::NotebookPen)
                            .label((m.digest_earlier)(missing.len()))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::DigestLectures(missing.clone()))))
                            .into_any_element(),
                    );
                }
            }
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

    /// "이 대화 12.3만 토큰 · 5시간 한도 12% · 주간 9%" under the composer (exact numbers in the tooltips); None when
    /// neither is known.
    fn usage_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let chat = self.chat.read(cx);
        chat.session.as_ref()?;
        let live_usage = chat.live().and_then(|t| t.usage);
        let live_priming = chat.live().is_some_and(|t| t.kind == MessageKind::Prime);
        let limits = chat.usage_limits();
        let now = crate::annotations::now_ms() as f64;
        let at = usage_bar_redraw_at(limits.as_ref(), now).map(|t| t as u64);
        if at != self.redraw.as_ref().map(|(t, _)| *t) {
            self.redraw = at.map(|t| {
                let wait = std::time::Duration::from_millis(t.saturating_sub(now as u64).min(24 * 3_600_000));
                let task = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |p, cx| {
                        p.redraw = None;
                        cx.notify();
                    });
                });
                (t, task)
            });
        }
        let chat = self.chat.read(cx);
        let session = chat.session.as_ref()?;
        let bar = usage_bar(session.summary.usage.as_ref(), live_usage.as_ref(), live_priming, limits.as_ref(), now)?;
        let tokens = es_i18n::msg().format.tokens;
        let total = bar.total.as_ref().map(|usage| {
            let summary = session_usage_summary(usage, unrecorded_answers(&session.messages));
            let title = usage_tooltip(&summary.title);
            div().id("usage-total").child((m.usage_session)(&tokens(summary.total))).tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        });
        let items = (!bar.items.is_empty()).then(|| {
            let limits = limits.as_ref().expect("items come from limits");
            let provider = es_core::providers::provider_label(&self.providers, &session.summary.provider);
            let t = limits_title(limits, now);
            let mut lines = vec![(m.usage_limits_heading)(&provider, &es_i18n::format_time(t.at))];
            lines.extend(t.windows.iter().map(|w| (m.usage_window_line)(&window_text(&w.name), w.percent, w.resets_at.map(es_i18n::format_time).as_deref())));
            lines.extend(t.note.map(|n| match n {
                LimitsNote::Reached => m.usage_reached_note.to_string(),
                LimitsNote::Near => m.usage_near_note.to_string(),
            }));
            let title = lines.join("\n");
            h_flex()
                .id("usage-limits")
                .gap_1p5()
                .flex_wrap()
                .children(bar.items.iter().map(|item| {
                    let text = match item.kind {
                        LimitItemKind::Window { name, first, percent, resets_at, .. } => {
                            (m.usage_limit)(&window_text(&name), first, percent, resets_at.map(es_i18n::format_time).as_deref())
                        }
                        LimitItemKind::Reached => m.usage_reached.to_string(),
                        LimitItemKind::Near => m.usage_near.to_string(),
                    };
                    let color = match item.level {
                        LimitLevel::Ok => theme.muted_foreground,
                        LimitLevel::Warn => theme.warning,
                        LimitLevel::Danger => theme.danger,
                    };
                    div().text_color(color).child(text)
                }))
                .children(bar.age.map(|at| div().child((m.usage_as_of)(&es_i18n::format_time(at)))))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        });
        Some(h_flex().gap_2().flex_wrap().text_xs().text_color(theme.muted_foreground).children(total).children(items).into_any_element())
    }

    fn composer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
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
        let ready_chips = ready_attachments(&self.chips.items).len();
        let usage = self.usage_bar(cx);
        let chips = self.chips_row(cx);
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
            Button::new("chat-send")
                .small()
                .primary()
                .icon(IconName::Send)
                .label(m.send)
                .tooltip(if ready_chips > 0 { SharedString::from((es_i18n::msg().attach.send_with_attachments)(ready_chips)) } else { m.send_title.into() })
                .disabled(empty && ready_chips == 0)
                .on_click(cx.listener(|this, _, window, cx| this.send(None, window, cx)))
        };
        v_flex()
            .flex_none()
            .gap_1p5()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(theme.border)
            .children(quick)
            .children(chips)
            .children(self.speech.map(|chip| {
                let s = &es_i18n::msg().recording.speech;
                let text = format!("{}{}", (s.recent_minutes)(chip.minutes.max(1)), if chip.paused { format!(" · {}", s.recording_paused) } else { String::new() });
                h_flex().child(
                    h_flex()
                        .id("chat-speech")
                        .gap_1()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .text_xs()
                        .bg(theme.secondary)
                        .child(Icon::new(IconName::Mic).xsmall())
                        .child(text)
                        .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.speech.chip_title).build(window, cx)),
                )
            }))
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.input)
                    .bg(theme.background)
                    // ⌘V of an image attaches it (before the text box pastes text).
                    .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                        if this.paste(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(Textarea::new(&self.input).appearance(false)),
            )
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
                    .child(
                        Button::new("chat-attach")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Image)
                            .tooltip(es_i18n::msg().attach.attach_title)
                            .disabled(free_slots(&self.chips.items) == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.pick_images(window, cx))),
                    )
                    .child(div().flex_1())
                    .child(action),
            )
            .children(usage)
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
            // Not when a question is to be revealed (its row scrolls into view instead).
            if self.reveal.is_none() {
                self.scroll.scroll_to_bottom();
            }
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
        let composer = self.composer(cx).into_any_element();
        let header = self.header(cx).into_any_element();
        v_flex()
            .id("chat-panel")
            .size_full()
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let files = read_files(paths.paths());
                this.attach_images(files, false, window, cx);
            }))
            .child(header)
            .children(notice)
            .child(body)
            .child(composer)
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

/// A context chip's icon and text.
fn context_chip(chip: &ContextChip) -> (Option<IconName>, String) {
    let m = &es_i18n::msg().chat;
    let pages = |slides: &[u32]| format!("p.{}", slides.iter().map(u32::to_string).collect::<Vec<_>>().join("·"));
    match chip {
        ContextChip::Recovered(Recovery::ResumeInvalid) => (Some(IconName::RefreshCw), m.ctx_resume_invalid.into()),
        ContextChip::Recovered(Recovery::ContextOverflow) => (Some(IconName::RefreshCw), m.ctx_context_overflow.into()),
        ContextChip::DeckUpdated => (Some(IconName::FileText), m.ctx_deck_updated.into()),
        ContextChip::Switched => (Some(IconName::Replace), m.ctx_switched.into()),
        ContextChip::Rollover => (Some(IconName::RefreshCw), m.ctx_rollover.into()),
        ContextChip::Primed => (Some(IconName::BookOpen), m.ctx_primed.into()),
        ContextChip::Overview(n) => (None, (m.ctx_overview)(*n)),
        ContextChip::Attached(s) => (Some(IconName::Image), (m.ctx_attached)(&pages(s))),
        ContextChip::Reused(s) => (Some(IconName::RotateCw), (m.ctx_reused)(&pages(s))),
        ContextChip::Attachments(n) => (Some(IconName::Link), (m.ctx_attachments)(*n)),
        ContextChip::Memos(n) => (Some(IconName::NotebookPen), (m.ctx_memos)(*n)),
    }
}

/// The tooltip line of a chip that has one.
fn context_chip_title(chip: &ContextChip) -> Option<&'static str> {
    let m = &es_i18n::msg().chat;
    match chip {
        ContextChip::Recovered(Recovery::ResumeInvalid) => Some(m.ctx_resume_invalid_title),
        ContextChip::Recovered(Recovery::ContextOverflow) => Some(m.ctx_context_overflow_title),
        ContextChip::DeckUpdated => Some(m.ctx_deck_updated_title),
        ContextChip::Switched => Some(m.ctx_switched_title),
        ContextChip::Attachments(_) => Some(m.ctx_attachments_title),
        ContextChip::Memos(_) => Some(m.ctx_memos_title),
        _ => None,
    }
}

/// A usage tooltip, one line each (exact counts).
pub fn usage_tooltip(lines: &[UsageTitleLine]) -> String {
    let m = &es_i18n::msg().chat;
    let n = |v: u64| es_i18n::group_digits(v);
    lines
        .iter()
        .map(|line| match *line {
            UsageTitleLine::Heading(UsageHeading::Answer) => m.usage_answer_heading.to_string(),
            UsageTitleLine::Heading(UsageHeading::Session) => m.usage_session_heading.to_string(),
            UsageTitleLine::Input(v) => (m.usage_input)(&n(v)),
            UsageTitleLine::CacheRead(v) => (m.usage_cache_read)(&n(v)),
            UsageTitleLine::CacheWrite(v) => (m.usage_cache_write)(&n(v)),
            UsageTitleLine::Output(v) => (m.usage_output)(&n(v)),
            UsageTitleLine::Reasoning(v) => (m.usage_reasoning)(&n(v)),
            UsageTitleLine::Total(v) => (m.usage_total)(&n(v)),
            UsageTitleLine::SessionPriming(v) => (m.usage_session_priming)(&n(v)),
            UsageTitleLine::Unrecorded(c) => (m.usage_unrecorded)(c),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A limit window's name: "5시간", "주간", "주간(Opus)".
fn window_text(name: &WindowName) -> String {
    let m = &es_i18n::msg().chat;
    let length = match name.length {
        WindowLength::Weekly => m.usage_weekly.to_string(),
        WindowLength::Days(n) => (m.usage_days)(n),
        WindowLength::Hours(n) => (m.usage_hours)(n),
        WindowLength::Minutes(n) => (m.usage_minutes)(n),
    };
    match name.label {
        Some(label) => (m.usage_window_of)(&length, label),
        None => length,
    }
}

/// Files read for attaching (name, bytes); unreadable ones are left out.
fn read_files(paths: &[std::path::PathBuf]) -> Vec<(String, Vec<u8>)> {
    paths
        .iter()
        .filter_map(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            std::fs::read(p).ok().map(|bytes| (name, bytes))
        })
        .collect()
}

fn what_text(what: RegionWhat) -> String {
    let a = &es_i18n::msg().attach;
    match what {
        RegionWhat::Region => a.region.to_string(),
        RegionWhat::Annotation(kind) => (a.kind)(kind).unwrap_or(a.region).to_string(),
    }
}

/// What an attachment is called on its chip and thumbnail.
pub fn label_text(label: AttachmentLabel) -> String {
    let a = &es_i18n::msg().attach;
    match label {
        AttachmentLabel::OnRemovedPage { slide, what, removed } => (a.on_removed_page)(slide, &what_text(what), removed),
        AttachmentLabel::OnPage { slide, what } => (a.on_page)(slide, &what_text(what)),
        AttachmentLabel::Annotation(kind) => (a.kind)(kind).unwrap_or(a.region).to_string(),
        AttachmentLabel::SelectedRegion => a.selected_region.to_string(),
        AttachmentLabel::Name(name) => name.to_string(),
        AttachmentLabel::PastedImage => a.pasted_image.to_string(),
        AttachmentLabel::Image => a.image.to_string(),
    }
}

/// The longer description of an attachment.
pub fn title_text(title: AttachmentTitle) -> String {
    let a = &es_i18n::msg().attach;
    match title {
        AttachmentTitle::Region { slide, annotation } => {
            let place = slide.map_or_else(|| a.some_slide.to_string(), a.on_slide);
            annotation.and_then(|k| (a.kind_title)(k, &place)).unwrap_or_else(|| (a.region_title)(&place))
        }
        AttachmentTitle::ImageNamed(name) => (a.image_title_named)(name),
        AttachmentTitle::Image => a.image_title.to_string(),
    }
}

/// What a click on a region's thumbnail does with its slide.
pub type GoToSlide = Rc<dyn Fn(u32, &mut App)>;

/// A question's attachments as thumbnails with their labels; a click on a region goes to its slide.
pub fn attachment_thumbs(client: &Client, doc: &str, attachments: &[Attachment], end: bool, go: GoToSlide, cx: &App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .flex_wrap()
        .when(end, |r| r.justify_end())
        .gap_1p5()
        .children(attachments.iter().map(|x| {
            let url = client.url(&Client::attachment_path(doc, &x.id));
            let title = title_text(es_core::attachments::attachment_title(x));
            let slide = es_core::attachments::region_on_slide(x).map(|(s, _)| s);
            let go = go.clone();
            v_flex()
                .id(SharedString::from(format!("att-{}", x.id)))
                .w(px(96.))
                .gap_0p5()
                .child(div().w_full().h(px(64.)).rounded_md().overflow_hidden().border_1().border_color(theme.border).bg(theme.muted).child(img(url).size_full().object_fit(ObjectFit::Contain)))
                .child(div().text_xs().text_color(theme.muted_foreground).truncate().child(label_text(es_core::attachments::attachment_label(x))))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                .when_some(slide, move |c, slide| c.cursor(CursorStyle::PointingHand).on_click(move |_, _, cx| go(slide, cx)))
        }))
        .into_any_element()
}

/// The lecture's course and what the LLM gets about the earlier lectures (es_core::course_context, owned).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CourseInfo {
    pub title: String,
    /// The lecture's place in the course (1-based).
    pub index: usize,
    pub earlier_total: usize,
    pub with_summary: usize,
    pub running: usize,
    /// Earlier ready lectures without a finished digest (id, title).
    pub missing: Vec<(String, String)>,
}

impl CourseInfo {
    /// The course of `doc_id` (the first one made that lists it), if any.
    pub fn of(doc_id: &str, courses: &[es_core::types::Course], docs: &[es_core::types::DocMeta]) -> Option<CourseInfo> {
        let course = courses.iter().find(|c| c.doc_ids.iter().any(|d| d == doc_id))?;
        let index = course.doc_ids.iter().position(|d| d == doc_id)? + 1;
        let earlier = es_core::course_context::earlier_lectures(course, index, docs);
        Some(CourseInfo {
            title: course.title.clone(),
            index,
            earlier_total: earlier.total,
            with_summary: earlier.with_summary,
            running: earlier.running,
            missing: earlier.missing.iter().map(|d| (d.id.clone(), d.title.clone())).collect(),
        })
    }

    /// The sentence of the chat's empty state.
    pub fn sentence(&self, opens_files: bool) -> String {
        let m = &es_i18n::msg().chat;
        let earlier = es_core::course_context::EarlierLectures { total: self.earlier_total, with_summary: self.with_summary, running: self.running, missing: Vec::new() };
        let (title, index) = (self.title.as_str(), self.index);
        let files = if opens_files { m.course_opens_files } else { "" };
        match es_core::course_context::course_sentence(&earlier, opens_files) {
            CourseSentence::First => (m.course_first)(title, index),
            CourseSentence::AllSummaries { total, .. } => format!("{}{files}", (m.course_all_summaries)(title, index, total)),
            CourseSentence::NoSummaries { total, running, .. } => format!("{}{}{files}", (m.course_no_summaries)(title, index, total, running), m.course_summaries_later),
            CourseSentence::SomeSummaries { total, with_summary, running, .. } => {
                format!("{}{}{files}", (m.course_some_summaries)(title, index, total, with_summary, running), m.course_summaries_later)
            }
        }
    }
}
