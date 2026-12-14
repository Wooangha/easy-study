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
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Paste, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::chat::{Ask, Chat, ChatEvent, NEIGHBOR_OPTIONS, PENDING_USER_ID};
use crate::digest::llm_label;
use crate::markdown;
use crate::palette::{Tokens, tokens};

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
    /// The LLM of new chats was picked (새 대화, or the chip under 새 대화 시작).
    ChoiceChanged(ProviderChoice),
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
            cx.subscribe_in(&chat, window, |this, _, event: &ChatEvent, _, cx| match event {
                ChatEvent::Notice { text, ok } => {
                    let kind = if *ok { crate::toast::Kind::Success } else { crate::toast::Kind::Error };
                    crate::toast::push(kind, text.clone(), cx);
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
            crate::toast::push_for(crate::toast::Kind::Info, es_i18n::msg().attach.still_uploading, 3000, cx);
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
            crate::toast::error(es_i18n::msg().llm.no_llm, cx);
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

    fn add_chip(&mut self, chip: Chip, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if free_slots(&self.chips.items) == 0 {
            crate::toast::error((es_i18n::msg().attach.limit)(MAX_ATTACHMENTS, 1), cx);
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
                crate::toast::error((a.too_large_file)(MAX_ATTACHMENT_MB, &name, &size), cx);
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
                let _ = this.update_in(cx, |p, _, cx| {
                    match result {
                        Ok(attachment) => {
                            p.chips.apply(ChipAction::Ready { key, attachment });
                        }
                        Err(e) => {
                            p.chips.apply(ChipAction::Remove { keys: vec![key] });
                            let shown = if label.is_empty() { es_i18n::msg().attach.image.to_string() } else { label };
                            crate::toast::error((es_i18n::msg().attach.attach_failed)(&shown, &e.to_string()), cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        if !refused.is_empty() {
            crate::toast::error((a.only_images)(SUPPORTED_IMAGE_FORMATS, &refused.join(", ")), cx);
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
                            crate::toast::info(es_i18n::msg().attach.region_attached_busy, cx);
                        } else if ask {
                            p.send(Some(es_i18n::msg().attach.explain_region), window, cx);
                        }
                    }
                    Err(e) => {
                        p.chips.apply(ChipAction::Remove { keys: vec![key] });
                        let a = &es_i18n::msg().attach;
                        let failed = if from_item { a.annotation_failed } else { a.region_failed };
                        crate::toast::error(failed(&e.to_string()), cx);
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
            crate::toast::error((a.limit)(MAX_ATTACHMENTS, plan.refused), cx);
        } else if plan.attached > 0 {
            let text = if plan.attached == items.len() { a.already_attached.to_string() } else { (a.some_already_attached)(plan.attached) };
            crate::toast::push_for(crate::toast::Kind::Info, text, 2500, cx);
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
    /// The keys go to the input ("/" on the slides).
    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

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

    /// The chips above the composer (web .att-chips): a thumbnail (or what it waits for), the label and ×.
    fn chips_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.chips.items.is_empty() {
            return None;
        }
        let t = tokens(cx);
        let a = &es_i18n::msg().attach;
        let client = self.chat.read(cx).client().clone();
        let doc = self.chat.read(cx).doc_id.clone();
        let (danger, danger_soft) = (t.danger, t.danger_soft);
        Some(
            h_flex()
                .flex_wrap()
                .gap(px(6.))
                .mb(px(8.))
                .children(self.chips.items.iter().map(|chip| {
                    let label = label_text(chip_label(chip));
                    let hint = match chip_hint(chip) {
                        ChipHint::OpenRegion(t) => (a.open_region_title)(&title_text(t)),
                        ChipHint::OpenImage(t) => (a.open_image_title)(&title_text(t)),
                        ChipHint::Cropping => a.cropping.to_string(),
                        ChipHint::Uploading { percent } => (a.uploading)(percent),
                    };
                    let key = chip.key.clone();
                    let region = chip.kind == AttachmentKind::Region;
                    let slide = chip.slide.filter(|_| region);
                    let thumb = chip.attachment.as_ref().map(|x| client.url(&Client::attachment_path(&doc, &x.id)));
                    let region_border = t.border.blend(t.accent.opacity(0.45));
                    h_flex()
                        .id(SharedString::from(format!("chip-{key}")))
                        .flex_none()
                        .max_w(px(240.))
                        .rounded(px(9.))
                        .border_1()
                        .border_color(if region { region_border } else { t.border })
                        .bg(t.surface_2)
                        .overflow_hidden()
                        .child(
                            h_flex()
                                .id(SharedString::from(format!("chip-main-{key}")))
                                .min_w_0()
                                .gap(px(7.))
                                .pl(px(3.))
                                .pr(px(4.))
                                .py(px(3.))
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(36.))
                                        .rounded(px(6.))
                                        .overflow_hidden()
                                        .bg(t.viewer_bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(t.muted)
                                        .child(match (chip.ready(), thumb) {
                                            (false, _) => Icon::new(IconName::LoaderCircle).size(px(16.)).into_any_element(),
                                            (true, Some(url)) => img(url).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                                            (true, None) => Icon::new(if region { IconName::SquareDashed } else { IconName::Image }).size(px(16.)).into_any_element(),
                                        }),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .max_w(px(150.))
                                        .truncate()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if region { t.accent } else { t.text })
                                        .child(label),
                                )
                                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                                .when_some(slide, |c, slide| c.cursor_pointer().on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(slide))))),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("chip-remove-{key}")))
                                .flex_none()
                                .self_stretch()
                                .w(px(26.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_l_1()
                                .border_color(t.border)
                                .text_color(t.muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(danger_soft).text_color(danger))
                                .child(Icon::new(IconName::Close).size(px(13.)))
                                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().attach.remove_title).build(window, cx))
                                .on_click(cx.listener({
                                    let key = key.clone();
                                    move |this, _, _, cx| this.remove_chip(key.clone(), cx)
                                })),
                        )
                }))
                .into_any_element(),
        )
    }

    fn new_session(&mut self, cx: &mut Context<Self>) {
        let (choice, slide, neighbors) = (self.choice.clone(), self.target(), self.neighbors);
        self.chat.update(cx, |c, cx| c.new_session(choice, slide, neighbors, cx));
    }

    pub fn open_switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.chat.read(cx).session.as_ref().map(|s| s.summary.clone()) else { return };
        let current = ProviderChoice { provider: session.provider.clone(), model: session.model.clone(), effort: session.effort.clone().unwrap_or_default() };
        let dialog = cx.new(|_| SwitchDialog { providers: self.providers.clone(), current: current.clone(), choice: current });
        let (panel, chat, sid) = (cx.entity().downgrade(), self.chat.downgrade(), session.id.clone());
        let providers = self.providers.clone();
        let m = es_i18n::msg();
        // The web's .llm-switch-dialog: no ×, 20 px around (16 under the buttons), its .confirm-actions.
        window.open_dialog(cx, move |d, _, cx| {
            let t = tokens(cx);
            let (dialog, panel, chat, sid, providers) = (dialog.clone(), panel.clone(), chat.clone(), sid.clone(), providers.clone());
            d.title(m.chat.switch_dialog_title).close_button(false).w(px(460.)).px(px(20.)).pt(px(20.)).pb(px(16.)).child(dialog.clone()).footer({
                h_flex().w_full().justify_end().gap(px(8.)).children([
                    crate::palette::dialog_cancel("switch-cancel", m.common.cancel, &t).on_click(|_, window, cx| window.close_dialog(cx)).into_any_element(),
                    crate::palette::dialog_ok("switch-apply", m.chat.switch_apply, false, &t)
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

    /// The web's .chat-header: "p.3 / 9" (the viewed slide), 고정, 앞뒤 ±N, then the course badge and the chat's LLM.
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let (_, user_border) = user_colors(cx);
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
        let (pin_bg, pin_border, pin_fg) = if pinned.is_some() { (t.warn_soft, t.warn, t.warn) } else { (t.surface, t.border, t.text_2) };
        let hover_border = t.border_strong;
        let hover_bg = t.surface_2;
        let course = self.course.as_ref().map(|c| {
            let opens_files = self.choice.as_ref().is_some_and(|ch| can_open_files(&self.providers, &ch.provider));
            let title = c.sentence(opens_files);
            h_flex()
                .id("chat-course")
                .flex_none()
                .max_w(relative(0.45))
                .gap(px(4.))
                .px(px(9.))
                .py(px(2.))
                .rounded_full()
                .border_1()
                .border_color(user_border)
                .bg(t.accent_soft)
                .text_color(t.accent)
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new(IconName::Folder).size(px(12.)).flex_none())
                .child(div().min_w_0().truncate().child(format!("{} · {}", c.title, (m.course_badge)(c.index, c.total))))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        });
        h_flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(px(8.))
            .gap_y(px(6.))
            .px(px(12.))
            .py(px(7.))
            .border_b_1()
            .border_color(t.border)
            .child(
                h_flex()
                    .id("chat-viewed")
                    .flex_none()
                    .gap(px(4.))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(6.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .child(format!("p.{focused}"))
                    .child(div().text_color(t.muted).child(format!("/ {page_count}")))
                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.viewed_slide).build(window, cx))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(focused)))),
            )
            .child(
                h_flex()
                    .id("chat-pin")
                    .flex_none()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(pin_border)
                    .bg(pin_bg)
                    .text_color(pin_fg)
                    .text_size(px(12.))
                    .when(pinned.is_some(), |b| b.font_weight(FontWeight::SEMIBOLD))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(if pinned.is_some() { pin_border } else { hover_border }))
                    .child(Icon::new(IconName::Pin).size(px(12.)))
                    .child(match pinned {
                        Some(s) => (m.pinned)(s),
                        None => m.pin.to_string(),
                    })
                    .tooltip(move |window, cx| {
                        let m = &es_i18n::msg().chat;
                        Tooltip::new(if pinned.is_some() { m.unpin_title } else { m.pin_title }).build(window, cx)
                    })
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
                h_flex()
                    .id("chat-neighbors-label")
                    .flex_none()
                    .gap(px(4.))
                    .text_size(px(12.))
                    .text_color(t.text_2)
                    .child(m.neighbors)
                    .child(
                        Trigger::new(
                            h_flex()
                                .id("chat-neighbors")
                                .h(px(26.))
                                .gap(px(6.))
                                .pl(px(7.))
                                .pr(px(5.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(t.border)
                                .bg(t.surface)
                                .cursor_pointer()
                                .hover(move |s| s.border_color(hover_border))
                                .child(format!("±{neighbors}"))
                                .child(Icon::new(IconName::ChevronDown).size(px(12.))),
                            t.surface_2,
                            t.border_strong,
                        )
                        .dropdown_menu(neighbor_menu),
                    )
                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.neighbors_title).build(window, cx)),
            )
            .child(div().flex_1())
            .children(course)
            .when_some(session, |row, s| {
                let label = llm_label(&self.providers, &s.provider, &s.model, s.effort.as_deref().unwrap_or(""));
                let title = if running { (m.switch_title_running)(&label) } else { (m.switch_title)(&label) };
                row.child(
                    h_flex()
                        .id("chat-llm")
                        .flex_none()
                        .max_w(relative(0.5))
                        .gap(px(4.))
                        .px(px(9.))
                        .py(px(2.))
                        .rounded_full()
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_2)
                        .text_color(t.text_2)
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(div().min_w_0().truncate().child(label))
                        .child(Icon::new(IconName::ChevronDown).size(px(11.)).flex_none())
                        .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                        .when(running, |b| b.opacity(0.6))
                        .when(!running, |b| {
                            b.cursor_pointer().hover(move |s| s.border_color(hover_border)).on_click(cx.listener(|this, _, window, cx| this.open_switch(window, cx)))
                        }),
                )
            })
    }

    /// 대화 기록 and 새 대화, right of the side panel's tabs while 채팅 shows (web ChatHistory): the chats (newest
    /// first, the shown one checked, it deletable), and the LLM of a new chat with its start.
    pub fn head_tools(panel: &Entity<ChatPanel>, cx: &App) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let p = panel.read(cx);
        let chat = p.chat.read(cx);
        let count = chat.sessions.as_ref().map_or(0, Vec::len);
        let title: SharedString = match &chat.sessions {
            None => m.loading.into(),
            Some(_) if count == 0 => m.no_history.into(),
            Some(_) => (m.history_title)(count).into(),
        };
        let (hover_bg, hover_fg) = (t.surface_2, t.text);
        let tool = move |id: &'static str| {
            h_flex()
                .id(id)
                .flex_none()
                .h(px(28.))
                .gap(px(5.))
                .px(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(transparent_black())
                .text_size(px(12.5))
                .text_color(t.text_2)
                .whitespace_nowrap()
        };
        let history = tool("chat-history")
            .child(Icon::new(IconName::RotateCcwClock).size(px(15.)))
            .when(count > 1, |d| d.child(div().text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(t.accent).child(count.to_string())))
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx));
        let history = if count == 0 {
            history.opacity(0.45).into_any_element()
        } else {
            // Below the clock from its left, kept in the window (the web's Floating): it ends at the window's margin.
            Popover::new("chat-history-pop")
                .anchor(Anchor::TopLeft)
                .p(px(6.))
                .rounded(px(12.))
                .border_color(t.border_strong)
                .trigger(Trigger::new(history.cursor_pointer().hover(move |s| s.bg(hover_bg).text_color(hover_fg)), t.surface_2, t.border))
                .content({
                    let panel = panel.downgrade();
                    move |_, _, cx| match panel.upgrade() {
                        Some(panel) => history_pop(&panel, cx),
                        None => div().into_any_element(),
                    }
                })
                .into_any_element()
        };
        let new_chat = Popover::new("chat-new")
            .anchor(Anchor::TopRight)
            .trigger(Trigger::new(
                tool("chat-new-btn")
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                    .child(Icon::new(IconName::SquarePen).size(px(15.)))
                    .child(m.new_chat)
                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.start).build(window, cx)),
                t.surface_2,
                t.border,
            ))
            .content({
                let panel = panel.downgrade();
                move |_, _, cx| match panel.upgrade() {
                    Some(panel) => llm_pop(&panel, true, cx),
                    None => div().into_any_element(),
                }
            });
        h_flex().flex_none().gap(px(2.)).pl(px(4.)).pr(px(8.)).child(history).child(new_chat).into_any_element()
    }

    /// The web's .llm-chip under 새 대화 시작: the LLM of new chats; it opens the picker.
    fn llm_chip(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let current = self.choice.as_ref().and_then(|c| self.providers.iter().find(|p| p.id == c.provider));
        let model = self.choice.as_ref().and_then(|c| {
            let label = current.and_then(|p| p.models.iter().find(|x| x.id == c.model)).map(|x| x.label.clone());
            label.or_else(|| (!c.model.is_empty()).then(|| c.model.clone()))
        });
        let name = current.map(|p| es_core::llm_choice::short_provider_label(&p.label).to_string()).unwrap_or_else(|| es_i18n::msg().llm.none_available.to_string());
        let full = match &self.choice {
            Some(c) => llm_label(&self.providers, &c.provider, &c.model, &c.effort),
            None => es_i18n::msg().llm.none_available.to_string(),
        };
        let title = (m.new_chat_llm)(&full);
        let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
        let panel = cx.entity().downgrade();
        Popover::new("chat-llm-pop")
            .anchor(Anchor::TopCenter)
            .trigger(Trigger::new(
                h_flex()
                    .id("chat-llm-chip")
                    .flex_none()
                    .max_w(px(280.))
                    .h(px(30.))
                    .gap(px(6.))
                    .pl(px(9.))
                    .pr(px(7.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface)
                    .text_size(px(13.))
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .child(Icon::new(IconName::Bot).size(px(15.)).text_color(t.muted))
                    .child(
                        h_flex()
                            .min_w_0()
                            .child(div().flex_none().child(name))
                            .when_some(model, |row, model| row.child(div().min_w_0().truncate().text_color(t.muted).child(format!(" · {model}")))),
                    )
                    .child(Icon::new(IconName::ChevronDown).size(px(14.)).text_color(t.muted))
                    .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx)),
                hover_bg,
                hover_border,
            ))
            .content(move |_, _, cx| match panel.upgrade() {
                Some(panel) => llm_pop(&panel, false, cx),
                None => div().into_any_element(),
            })
            .into_any_element()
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

    /// A question (web .msg-user): its slide chip and time, its attachments, the bubble, what went with it.
    fn user_bubble(&self, message: &ChatMessage, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let (user_bg, user_border) = user_colors(cx);
        let slide = message.slide;
        let pending = message.id == PENDING_USER_ID;
        let when = if pending { m.sending.to_string() } else { es_i18n::format_time(&message.created_at) };
        let lit = self.lit.as_ref().is_some_and(|(id, _)| *id == message.id);
        let accent = t.accent;
        v_flex()
            .w_full()
            .items_end()
            .gap(px(4.))
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("q-slide-{}", message.id)))
                            .px(px(7.))
                            .rounded_full()
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface_2)
                            .text_color(t.accent)
                            .text_size(px(11.))
                            .line_height(px(17.6))
                            .font_weight(FontWeight::BOLD)
                            .cursor_pointer()
                            .hover(move |s| s.border_color(accent))
                            .child(format!("p.{slide}"))
                            .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.go_to_slide).build(window, cx))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(slide)))),
                    )
                    .child(div().text_size(px(11.)).text_color(t.muted).child(when)),
            )
            .when(!message.attachments.is_empty(), |col| col.child(self.thumbs(&message.attachments, cx)))
            .child(
                div()
                    .max_w(relative(0.88))
                    .px(px(13.))
                    .py(px(8.))
                    .rounded_tl(px(14.))
                    .rounded_tr(px(14.))
                    .rounded_br(px(4.))
                    .rounded_bl(px(14.))
                    .bg(user_bg)
                    .border_1()
                    .border_color(user_border)
                    .text_size(px(14.))
                    .line_height(relative(1.6))
                    .text_color(t.text)
                    .when(lit, |d| d.border_2().border_color(t.accent))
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

    /// What the LLM was given with a question, one chip each (web .context-line).
    fn context_line(&self, id: &str, chips: Vec<ContextChip>, cx: &App) -> Option<AnyElement> {
        if chips.is_empty() {
            return None;
        }
        let t = tokens(cx);
        let m = &es_i18n::msg().chat;
        let id = SharedString::from(format!("ctx-{id}"));
        Some(
            h_flex()
                .id(id)
                .flex_wrap()
                .justify_end()
                .gap(px(4.))
                .children(chips.iter().map(|c| {
                    let (icon, text) = context_chip(c);
                    let (bg, fg) = match c {
                        ContextChip::Attached(_) | ContextChip::Attachments(_) => (t.accent_soft, t.accent),
                        ContextChip::Recovered(_) => (t.warn_soft, t.warn),
                        _ => (t.surface_2, t.muted),
                    };
                    h_flex()
                        .gap(px(3.))
                        .px(px(8.))
                        .rounded_full()
                        .bg(bg)
                        .text_color(fg)
                        .text_size(px(11.))
                        .line_height(px(18.7))
                        .children(icon.map(|i| Icon::new(i).size(px(11.))))
                        .child(text)
                }))
                .tooltip({
                    let title = std::iter::once(m.context_title.to_string()).chain(chips.iter().filter_map(context_chip_title).map(str::to_string)).collect::<Vec<_>>().join("\n");
                    move |window, cx| Tooltip::new(title.clone()).build(window, cx)
                })
                .into_any_element(),
        )
    }

    /// An answer (the tutor's, or the deck's overview after priming), as the web's .msg-assistant.
    fn answer(&mut self, message: &ChatMessage, live: bool, retry: Option<&ChatMessage>, retry_prime: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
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
        let group = SharedString::from(format!("answer-{}", message.id));
        let copy = view.copy.then(|| {
            let text = message.text.clone();
            let hover_fg = t.text;
            h_flex()
                .id(SharedString::from(format!("copy-{}", message.id)))
                .flex_none()
                .ml_auto()
                .gap(px(4.))
                .px(px(6.))
                .py(px(1.))
                .rounded(px(8.))
                .text_size(px(11.))
                .text_color(t.muted)
                .opacity(0.)
                .group_hover(group.clone(), |s| s.opacity(1.))
                .cursor_pointer()
                .hover(move |s| s.text_color(hover_fg))
                .child(es_i18n::msg().common.copy)
                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.copy_title).build(window, cx))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    crate::toast::success(es_i18n::msg().chat.copied, cx);
                })
        });
        let body = match view.body {
            AnswerBody::Text { .. } => {
                let md = self.view(&message.id, &message.text, cx);
                Some(div().text_size(px(14.5)).text_color(t.text).child(markdown::render(&md, &self.extensions)).into_any_element())
            }
            AnswerBody::Waiting(w) => Some(
                h_flex()
                    .gap(px(8.))
                    .py(px(4.))
                    .text_size(px(13.))
                    .text_color(t.muted)
                    .child(Icon::new(IconName::LoaderCircle).size(px(14.)).text_color(t.accent))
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
            AnswerNote::UnfinishedElsewhere => (IconName::Hourglass, m.unfinished_elsewhere.to_string(), false),
            AnswerNote::Failed => (IconName::TriangleAlert, (m.answer_failed)(message.error.as_deref().unwrap_or("")), true),
            AnswerNote::Aborted => (IconName::Square, m.answer_aborted.to_string(), false),
        });
        let usage = message.usage.as_ref().map(|u| {
            let line = usage_line(u);
            let tokens = es_i18n::msg().format.tokens;
            let text = (m.usage_line)(&tokens(line.input), line.cached.map(tokens).as_deref(), &tokens(line.output));
            let title = usage_tooltip(&usage_title(u, UsageHeading::Answer));
            div()
                .id(SharedString::from(format!("usage-{}", message.id)))
                .mt(px(6.))
                .text_size(px(11.))
                .text_color(t.muted)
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
                .icon(IconName::Library)
                .label(m.retry_prime)
                .tooltip(m.retry_prime_title)
                .on_click(cx.listener(|this, _, _, cx| {
                    let (slide, n) = (this.target(), this.neighbors);
                    this.chat.update(cx, |c, cx| c.prime(slide, n, cx));
                }))
        });
        let buttons = (retry.is_some() || retry_prime.is_some()).then(|| h_flex().mt(px(6.)).gap(px(6.)).children(retry).children(retry_prime));
        v_flex()
            .w_full()
            .group(group)
            .child(
                h_flex()
                    .gap(px(6.))
                    .mb(px(4.))
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(Icon::new(if prime { IconName::ClipboardList } else { IconName::GraduationCap }).size(px(14.)).flex_none())
                    .child(div().flex_none().font_weight(FontWeight::BOLD).text_color(t.text_2).child(if prime { m.overview } else { m.tutor }))
                    .when(!meta.is_empty(), |row| row.child(div().min_w_0().truncate().text_size(px(11.)).child(meta.join(" · "))))
                    .children(copy),
            )
            .children(body)
            .when_some(live_line, |col, text| {
                col.child(h_flex().mt(px(6.)).gap(px(6.)).text_size(px(12.)).text_color(t.muted).child(Icon::new(IconName::Hourglass).size(px(12.)).flex_none()).child(div().min_w_0().truncate().child(text)))
            })
            .when_some(note, |col, (icon, text, error)| {
                col.child(match error {
                    true => h_flex()
                        .mt(px(6.))
                        .gap(px(6.))
                        .items_start()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .bg(t.danger_soft)
                        .text_color(t.danger)
                        .text_size(px(12.5))
                        .child(crate::assets::media_icon(icon).size(px(13.)).flex_none().mt(px(2.)))
                        .child(div().flex_1().min_w_0().child(text)),
                    false => h_flex().mt(px(6.)).gap(px(6.)).text_size(px(12.)).text_color(t.muted).child(crate::assets::media_icon(icon).size(px(12.))).child(text),
                })
            })
            .children(usage)
            .children(buttons)
            .into_any_element()
    }

    /// The card of a priming question (the deck sent to the LLM), by its answer's status (web .system-card).
    fn prime_card(&self, message: &ChatMessage, answer: Option<MessageStatus>, cx: &App) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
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
            (PrimeIcon::Deck, _) => IconName::Library,
            (PrimeIcon::Failed, _) => IconName::TriangleAlert,
            (PrimeIcon::Stopped, _) => IconName::Square,
        };
        let (border, bg, fg, detail) = match card.tone {
            PrimeTone::Normal => (t.border_strong, t.surface_2, t.text_2, t.muted),
            PrimeTone::Failed => (t.danger, t.danger_soft, t.danger, t.danger),
            PrimeTone::Aborted => (t.warn, t.warn_soft, t.warn, t.warn),
        };
        // What was attached, each with its icon as the web's ContextChipText (개요 이미지 3장 · 🖼 p.2·3·4 첨부).
        let details = prime_card_details(message.context.as_ref(), &card);
        let detail_line = (!details.is_empty()).then(|| {
            let mut line = h_flex().flex_wrap().justify_center().gap(px(4.)).text_size(px(11.5)).text_color(detail);
            for (i, chip) in details.iter().enumerate() {
                let (icon, text) = context_chip(chip);
                if i > 0 {
                    line = line.child("·");
                }
                line = line.child(h_flex().gap(px(3.)).children(icon.map(|i| Icon::new(i).size(px(11.)))).child(text));
            }
            line
        });
        h_flex()
            .w_full()
            .justify_center()
            .child(system_card(
                h_flex().gap(px(5.)).font_weight(FontWeight::SEMIBOLD).child(crate::assets::media_icon(icon).size(px(13.)).flex_none()).child(title),
                detail_line,
                (border, bg, fg),
                false,
            ))
            .into_any_element()
    }

    /// "여기부터 Codex · gpt-5.5": where the chat's LLM changed (web .system-card.is-switch).
    fn switch_marker(&self, change: &LlmSwitch, index: usize, cx: &App) -> AnyElement {
        let t = tokens(cx);
        let (_, user_border) = user_colors(cx);
        let m = &es_i18n::msg().chat;
        let side = |c: &es_core::types::LlmChoice| llm_label(&self.providers, &c.provider, &c.model, c.effort.as_deref().unwrap_or(""));
        let title = (m.switch_marker_title)(&es_i18n::format_time(&change.at), &side(&change.from), &side(&change.to));
        let card = system_card(
            h_flex().gap(px(5.)).font_weight(FontWeight::SEMIBOLD).child(Icon::new(IconName::Shuffle).size(px(13.)).flex_none()).child((m.switch_marker)(&side(&change.to))),
            None,
            (user_border, t.accent_soft, t.accent),
            true,
        );
        h_flex().w_full().justify_center().child(card.id(("switch", index)).tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))).into_any_element()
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

    /// The web's .chat-empty: before the first question the intro (what the LLM gets, the course, 새 대화 시작 with
    /// the LLM of new chats, tips); else what the shown chat waits for.
    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let chat = self.chat.read(cx);
        let center = |content: Vec<AnyElement>| {
            v_flex()
                .id("chat-empty")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(16.))
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(420.))
                        .mx_auto()
                        .my_auto()
                        .items_center()
                        .gap(px(10.))
                        .px(px(8.))
                        .py(px(24.))
                        .text_center()
                        .text_size(px(14.))
                        .text_color(t.text_2)
                        .children(content),
                )
                .into_any_element()
        };
        let text = |text: String| div().w_full().child(text).into_any_element();
        if chat.creating() {
            return center(vec![text(m.creating.into())]);
        }
        if chat.session_id.is_none() {
            let llm = match &self.choice {
                Some(c) => llm_label(&self.providers, &c.provider, &c.model, &c.effort),
                None => m.llm_fallback.into(),
            };
            let intro = (m.empty_intro)(&llm, chat.page_count, self.digest_ready, self.neighbors);
            let bold = HighlightStyle { font_weight: Some(FontWeight::BOLD), color: Some(t.text), ..Default::default() };
            let mut marks: Vec<(std::ops::Range<usize>, HighlightStyle)> =
                [llm.clone(), (m.deck)(chat.page_count)].iter().filter_map(|part| intro.find(part.as_str()).map(|at| (at..at + part.len(), bold))).collect();
            marks.sort_by_key(|(r, _)| r.start);
            marks.dedup_by(|b, a| b.0.start < a.0.end);
            let mut items = vec![
                Icon::new(IconName::GraduationCap).size(px(34.)).text_color(t.text_2).into_any_element(),
                div().text_size(px(17.)).font_weight(FontWeight::BOLD).text_color(t.text).child(m.empty_title).into_any_element(),
                div().w_full().child(StyledText::new(intro).with_highlights(marks)).into_any_element(),
            ];
            if let Some(course) = self.course.as_ref().filter(|c| c.earlier_total > 0) {
                let opens_files = self.choice.as_ref().is_some_and(|c| can_open_files(&self.providers, &c.provider));
                let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
                let digest_earlier = (!course.missing.is_empty() && self.choice.is_some()).then(|| {
                    let missing = course.missing.clone();
                    h_flex()
                        .id("chat-digest-earlier")
                        .gap(px(4.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface)
                        .text_size(px(12.))
                        .text_color(t.text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .child(Icon::new(IconName::NotebookPen).size(px(13.)))
                        .child((m.digest_earlier)(missing.len()))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::DigestLectures(missing.clone()))))
                });
                items.push(
                    v_flex()
                        .w_full()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            h_flex()
                                .w_full()
                                .justify_center()
                                .items_start()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .text_color(t.muted)
                                .child(Icon::new(IconName::Folder).size(px(13.)).flex_none().mt(px(2.)))
                                .child(div().min_w_0().child(course.sentence(opens_files))),
                        )
                        .children(digest_earlier)
                        .into_any_element(),
                );
            }
            let (strong, contrast) = (t.accent_strong, t.accent_contrast);
            items.push(
                v_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(match &self.choice {
                        Some(_) => h_flex()
                            .id("chat-start")
                            .h(px(35.))
                            .px(px(16.))
                            .rounded(px(8.))
                            .bg(t.accent)
                            .text_color(contrast)
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(move |s| s.bg(strong))
                            .child(m.start_session)
                            .on_click(cx.listener(|this, _, _, cx| this.new_session(cx)))
                            .into_any_element(),
                        None => h_flex()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .text_color(t.warn)
                            .child(Icon::new(IconName::TriangleAlert).size(px(14.)))
                            .child(es_i18n::msg().llm.no_llm)
                            .into_any_element(),
                    })
                    .child(self.llm_chip(cx))
                    .into_any_element(),
            );
            items.push(
                v_flex()
                    .w_full()
                    .mt(px(10.))
                    .px(px(14.))
                    .py(px(10.))
                    .gap(px(4.))
                    .rounded(px(10.))
                    .bg(t.surface_2)
                    .text_left()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(with_keys(m.tip_keys, &t, cx.theme().mono_font_family.clone()))
                    .child(h_flex().items_start().gap(px(4.)).child(Icon::new(IconName::Pin).size(px(12.)).flex_none().mt(px(3.))).child(div().min_w_0().child(m.tip_pin)))
                    .child(div().child(m.tip_notes))
                    .child(div().child(m.tip_digest))
                    .into_any_element(),
            );
            return center(items);
        }
        match &chat.session {
            None => center(vec![text(m.loading_session.into())]),
            Some(s) if !s.summary.primed && !chat.running() => {
                let strong = t.accent_strong;
                center(vec![
                    text(m.not_primed.into()),
                    h_flex()
                        .id("chat-prime")
                        .h(px(35.))
                        .gap(px(6.))
                        .px(px(16.))
                        .rounded(px(8.))
                        .bg(t.accent)
                        .text_color(t.accent_contrast)
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(move |s| s.bg(strong))
                        .child(Icon::new(IconName::Library).size(px(14.)))
                        .child(m.prime_all)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let (slide, n) = (this.target(), this.neighbors);
                            this.chat.update(cx, |c, cx| c.prime(slide, n, cx));
                        }))
                        .into_any_element(),
                    div().w_full().text_size(px(12.)).text_color(t.muted).child(m.prime_later).into_any_element(),
                ])
            }
            Some(_) => center(vec![text(m.type_question.into())]),
        }
    }

    /// "이 대화 12.3만 토큰 · 5시간 한도 12% · 주간 9%" under the composer (exact numbers in the tooltips); None when
    /// neither is known.
    fn usage_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let m = &es_i18n::msg().chat;
        let tk = tokens(cx);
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
                .gap(px(6.))
                .flex_wrap()
                .children(bar.items.iter().enumerate().flat_map(|(i, item)| {
                    let text = match item.kind {
                        LimitItemKind::Window { name, first, percent, resets_at, .. } => {
                            (m.usage_limit)(&window_text(&name), first, percent, resets_at.map(es_i18n::format_time).as_deref())
                        }
                        LimitItemKind::Reached => m.usage_reached.to_string(),
                        LimitItemKind::Near => m.usage_near.to_string(),
                    };
                    let color = match item.level {
                        LimitLevel::Ok => tk.muted,
                        LimitLevel::Warn => tk.warn,
                        LimitLevel::Danger => tk.danger,
                    };
                    [(i > 0).then(|| div().child("·")), Some(div().text_color(color).child(text))].into_iter().flatten()
                }))
                .children(bar.age.map(|at| div().child((m.usage_as_of)(&es_i18n::format_time(at)))))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        });
        let both = total.is_some() && items.is_some();
        Some(
            h_flex()
                .mt(px(6.))
                .px(px(2.))
                .gap(px(6.))
                .flex_wrap()
                .text_size(px(11.))
                .text_color(tk.muted)
                .children(total)
                .when(both, |row| row.child(div().child("·")))
                .children(items)
                .into_any_element(),
        )
    }

    /// The web's .composer: the quick questions, the attachments and the recent speech, then one box holding 📎, the
    /// slide asked about, the text and 전송 (중지 while an answer is written); the usage under it.
    fn composer(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let chat = self.chat.read(cx);
        let running = chat.running();
        let can_stop = chat.live().is_some_and(|t| !t.stopping);
        let target = self.target();
        let pinned = self.pinned.is_some();
        let page_count = chat.page_count;
        let span = (self.neighbors > 0).then(|| ((target.saturating_sub(self.neighbors)).max(1), (target + self.neighbors).min(page_count)));
        let target_title = format!("{}{}", if pinned { m.target_pinned } else { m.target_focused }, span.map(|(a, b)| (m.with_neighbors)(a, b)).unwrap_or_default());
        let empty = self.input.read(cx).value().trim().is_empty();
        let focused = self.input.read(cx).focus_handle(cx).contains_focused(window, cx);
        let ready_chips = ready_attachments(&self.chips.items).len();
        let usage = self.usage_bar(cx);
        let chips = self.chips_row(cx);
        let (accent, hover_bg, border) = (t.accent, t.surface_2, t.border);
        let quick = h_flex().flex_wrap().gap(px(6.)).mb(px(8.)).children(m.quick_prompts.iter().enumerate().map(|(i, q)| {
            div()
                .id(("chat-quick", i))
                .px(px(11.))
                .py(px(3.))
                .rounded_full()
                .border_1()
                .border_color(t.border)
                .bg(t.surface_2)
                .text_size(px(12.))
                .text_color(t.text_2)
                .child(*q)
                .when(running, |b| b.opacity(0.45))
                .when(!running, |b| {
                    b.cursor_pointer().hover(move |s| s.border_color(accent).text_color(accent)).on_click(cx.listener(move |this, _, window, cx| this.send(Some(q), window, cx)))
                })
        }));
        let action = if running {
            let danger = t.danger;
            h_flex()
                .id("chat-stop")
                .flex_none()
                .h(px(32.))
                .gap(px(6.))
                .px(px(14.))
                .rounded(px(8.))
                .bg(danger)
                .text_color(t.accent_contrast)
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .child(crate::assets::media_icon(IconName::Square).size(px(12.)))
                .child(m.stop)
                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.stop_title).build(window, cx))
                .when(!can_stop, |b| b.opacity(0.45))
                .when(can_stop, |b| {
                    b.cursor_pointer().on_click(cx.listener(|this, _, window, cx| {
                        this.chat.update(cx, |c, cx| c.stop(cx));
                        this.update_placeholder(window, cx);
                    }))
                })
        } else {
            let disabled = empty && ready_chips == 0;
            let title: SharedString = if ready_chips > 0 { (es_i18n::msg().attach.send_with_attachments)(ready_chips).into() } else { m.send_title.into() };
            let strong = t.accent_strong;
            h_flex()
                .id("chat-send")
                .flex_none()
                .h(px(32.))
                .px(px(14.))
                .rounded(px(8.))
                .bg(t.accent)
                .text_color(t.accent_contrast)
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .child(m.send)
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                .when(disabled, |b| b.opacity(0.45))
                .when(!disabled, |b| b.cursor_pointer().hover(move |s| s.bg(strong)).on_click(cx.listener(|this, _, window, cx| this.send(None, window, cx))))
        };
        let (rec, rec_soft) = rec_colors(cx);
        let full = free_slots(&self.chips.items) == 0;
        let (target_bg, target_border, target_fg) = if pinned { (t.warn_soft, t.warn, t.warn) } else { (t.surface_2, t.border, t.accent) };
        v_flex()
            .flex_none()
            .px(px(12.))
            .pt(px(8.))
            .pb(px(12.))
            .border_t_1()
            .border_color(t.border)
            .bg(t.surface)
            .child(quick)
            .children(chips)
            .children(self.speech.map(|chip| {
                let s = &es_i18n::msg().recording.speech;
                let text = format!("{}{}", (s.recent_minutes)(chip.minutes.max(1)), if chip.paused { format!(" · {}", s.recording_paused) } else { String::new() });
                h_flex().mb(px(6.)).child(
                    h_flex()
                        .id("chat-speech")
                        .gap(px(4.))
                        .px(px(10.))
                        .py(px(2.))
                        .rounded_full()
                        .bg(rec_soft)
                        .text_color(rec)
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Icon::new(IconName::Mic).size(px(12.)))
                        .child(text)
                        .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.speech.chip_title).build(window, cx)),
                )
            }))
            .child(
                h_flex()
                    .items_end()
                    .gap(px(8.))
                    .p(px(6.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if focused { t.accent } else { t.border_strong })
                    .bg(t.surface)
                    // ⌘V of an image attaches it (before the text box pastes text).
                    .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                        if this.paste(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        div()
                            .id("chat-attach")
                            .flex_none()
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(transparent_black())
                            .text_color(t.text)
                            .child(Icon::new(IconName::Paperclip).size(px(16.)))
                            .tooltip(|window, cx| Tooltip::new(es_i18n::msg().attach.attach_title).build(window, cx))
                            .when(full, |b| b.opacity(0.45))
                            .when(!full, |b| {
                                b.cursor_pointer().hover(move |s| s.bg(hover_bg).border_color(border)).on_click(cx.listener(|this, _, window, cx| this.pick_images(window, cx)))
                            }),
                    )
                    .child(
                        h_flex()
                            .id("chat-target")
                            .flex_none()
                            .h(px(32.))
                            .gap(px(4.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(target_border)
                            .bg(target_bg)
                            .text_color(target_fg)
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .cursor_pointer()
                            .child(Icon::new(if pinned { IconName::Pin } else { IconName::FileText }).size(px(13.)))
                            .child(format!("p.{target}"))
                            .when(span.is_some_and(|(a, b)| b > a), |c| c.child(div().text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).opacity(0.75).child(format!("±{}", self.neighbors))))
                            .tooltip(move |window, cx| Tooltip::new(target_title.clone()).build(window, cx))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPanelEvent::GoTo(target)))),
                    )
                    .child(div().flex_1().min_w_0().py(px(2.)).child(Textarea::new(&self.input).appearance(false)))
                    .child(action),
            )
            .children(usage)
    }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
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
                .px(px(12.))
                .py(px(6.))
                .gap(px(8.))
                .bg(t.accent_soft)
                .border_b_1()
                .border_color(t.border)
                .text_size(px(12.5))
                .text_color(t.text_2)
                .child(div().flex_1().min_w_0().child((es_i18n::msg().chat.switch_notice)(&label)))
                .child(Button::new("chat-close-notice").xsmall().ghost().icon(IconName::Close).tooltip(es_i18n::msg().chat.close_notice).on_click(cx.listener(|this, _, _, cx| {
                    this.switched = None;
                    cx.notify();
                })))
        });
        let body = if has_messages {
            let rows = self.rows(cx);
            v_flex()
                .id("chat-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .px(px(16.))
                .pt(px(16.))
                .pb(px(12.))
                .gap(px(16.))
                .children(rows)
                .into_any_element()
        } else {
            self.empty(cx)
        };
        let composer = self.composer(window, cx).into_any_element();
        let header = self.header(cx).into_any_element();
        v_flex()
            .id("chat-panel")
            .size_full()
            .bg(t.surface)
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(tokens(cx).accent_soft))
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
        // The web's .llm-switch-card: the chat's LLM now (12.5 px), the picker, the note under it.
        let t = tokens(cx);
        v_flex()
            .gap(px(12.))
            .child(div().text_size(px(12.5)).text_color(t.text_2).child((m.switch_current)(&current)))
            .child(crate::llm::provider_picker("chat-switch", Some(&self.providers), Some(&self.choice), on_change, cx))
            .child(div().text_size(px(12.)).text_color(t.muted).child(m.switch_dialog_about))
    }
}

/// A context chip's icon and text.
fn context_chip(chip: &ContextChip) -> (Option<IconName>, String) {
    let m = &es_i18n::msg().chat;
    let pages = |slides: &[u32]| format!("p.{}", slides.iter().map(u32::to_string).collect::<Vec<_>>().join("·"));
    match chip {
        ContextChip::Recovered(Recovery::ResumeInvalid) => (Some(IconName::RefreshCw), m.ctx_resume_invalid.into()),
        ContextChip::Recovered(Recovery::ContextOverflow) => (Some(IconName::RefreshCw), m.ctx_context_overflow.into()),
        ContextChip::DeckUpdated => (Some(IconName::FileUp), m.ctx_deck_updated.into()),
        ContextChip::Switched => (Some(IconName::Shuffle), m.ctx_switched.into()),
        ContextChip::Rollover => (Some(IconName::RefreshCw), m.ctx_rollover.into()),
        ContextChip::Primed => (Some(IconName::Library), m.ctx_primed.into()),
        ContextChip::Overview(n) => (None, (m.ctx_overview)(*n)),
        ContextChip::Attached(s) => (Some(IconName::Image), (m.ctx_attached)(&pages(s))),
        ContextChip::Reused(s) => (Some(IconName::RotateCcw), (m.ctx_reused)(&pages(s))),
        ContextChip::Attachments(n) => (Some(IconName::Paperclip), (m.ctx_attachments)(*n)),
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
    /// The lecture's place in the course (1-based), and how many lectures it has.
    pub index: usize,
    pub total: usize,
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
            total: course.doc_ids.len(),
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

/// The web's --user-bg and --user-border (a question's bubble, the course badge).
fn user_colors(cx: &App) -> (Hsla, Hsla) {
    if cx.theme().mode.is_dark() { (rgb(0x1f2744).into(), rgb(0x2c3760).into()) } else { (rgb(0xeef1ff).into(), rgb(0xdce3ff).into()) }
}

/// The web's --rec and --rec-soft (the recent speech that goes with a question).
fn rec_colors(cx: &App) -> (Hsla, Hsla) {
    if cx.theme().mode.is_dark() { (rgb(0xff5c68).into(), rgb(0x3a1a1f).into()) } else { (rgb(0xd92d3a).into(), rgb(0xfdecee).into()) }
}

/// A popover's or a menu's trigger drawn as the web draws it (not as the kit's button): these colors while it is
/// open.
#[derive(IntoElement)]
pub struct Trigger {
    base: Stateful<Div>,
    open: bool,
    open_bg: Hsla,
    open_border: Hsla,
}

impl Trigger {
    pub fn new(base: Stateful<Div>, open_bg: Hsla, open_border: Hsla) -> Self {
        Trigger { base, open: false, open_bg, open_border }
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl Styled for Trigger {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Trigger {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl DropdownMenu for Trigger {}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (bg, border) = (self.open_bg, self.open_border);
        self.base.when(self.open, |d| d.bg(bg).border_color(border))
    }
}

/// The web's .system-card: a centered note in the messages (the deck sent to the LLM, where the LLM changed).
fn system_card(title: impl IntoElement, detail: Option<Div>, (border, bg, fg): (Hsla, Hsla, Hsla), solid: bool) -> Div {
    v_flex()
        .max_w(relative(0.92))
        .items_center()
        .gap(px(2.))
        .px(px(14.))
        .py(px(8.))
        .rounded(px(10.))
        .border_1()
        .when(!solid, |d| d.border_dashed())
        .border_color(border)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.5))
        .text_center()
        .child(title)
        .children(detail)
}

/// A tip with its keys drawn as keys (web <kbd>, in the monospace font): j, k, ↑ and ↓ where they stand alone.
fn with_keys(text: &str, t: &Tokens, mono: SharedString) -> Div {
    const KEYS: [char; 6] = ['J', 'K', 'j', 'k', '↑', '↓'];
    let chars: Vec<char> = text.chars().collect();
    let mut parts: Vec<(bool, String)> = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        let alone = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_none_or(|n| !n.is_alphanumeric());
        // "/" between two spaces is the key; in j/k and ↑/↓ it is a separator.
        let spaced = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_none_or(|n| n.is_whitespace());
        let key = (KEYS.contains(c) && alone(i.checked_sub(1)) && alone(Some(i + 1)))
            || (*c == '/' && spaced(i.checked_sub(1)) && spaced(Some(i + 1)));
        match parts.last_mut() {
            Some((false, s)) if !key => s.push(*c),
            _ => parts.push((key, c.to_string())),
        }
    }
    h_flex().flex_wrap().items_center().gap_y(px(2.)).children(parts.into_iter().map(|(key, s)| match key {
        true => div()
            .mx(px(1.))
            .px(px(3.5))
            .rounded(px(4.))
            .border_1()
            .border_b_2()
            .border_color(t.border_strong)
            .bg(t.surface)
            .font_family(mono.clone())
            .text_size(px(10.2))
            .line_height(px(15.))
            .child(s)
            .into_any_element(),
        false => div().whitespace_nowrap().child(s).into_any_element(),
    }))
}

/// 대화 기록 (web .chat-history-pop): the lecture's chats, newest first, 340 px wide and at most 360 high; a row
/// (the shown one's dot and time in the accent) opens its chat, its trash asks before deleting it (not while it
/// answers).
fn history_pop(panel: &Entity<ChatPanel>, cx: &mut Context<PopoverState>) -> AnyElement {
    let m = &es_i18n::msg().chat;
    let t = tokens(cx);
    let p = panel.read(cx);
    let chat = p.chat.read(cx);
    let current = chat.session_id.clone();
    let running = chat.running();
    let (chat_entity, popover) = (p.chat.downgrade(), cx.entity().downgrade());
    let rows = chat.sessions.iter().flatten().map(|s| {
        let is_current = current.as_deref() == Some(s.id.as_str());
        let busy = is_current && running;
        let when = es_i18n::format_time(&s.created_at);
        let llm = crate::digest::llm_label(&p.providers, &s.provider, &s.model, s.effort.as_deref().unwrap_or_default());
        let meta = format!("{} · {llm}", (m.message_count)(s.message_count));
        let title: SharedString = if is_current { format!("{} · {}", m.current, s.title).into() } else { s.title.clone().into() };
        let open = {
            let (chat, popover, id) = (chat_entity.clone(), popover.clone(), s.id.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                if !is_current {
                    let _ = chat.update(cx, |c, cx| c.select(Some(id.clone()), cx));
                }
                let _ = popover.update(cx, |s, cx| s.dismiss(window, cx));
            }
        };
        let delete = {
            let (chat, id) = (chat_entity.clone(), s.id.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let (chat, id) = (chat.clone(), id.clone());
                crate::palette::confirm_deletion(window, cx, m.delete_confirm_title, m.delete_confirm_message, m.delete_confirm_label, move |_, cx| {
                    let _ = chat.update(cx, |c, cx| c.delete_session(id.clone(), cx));
                });
            }
        };
        let (muted, danger) = (t.muted, t.danger);
        h_flex()
            .rounded(px(7.))
            .hover(|d| d.bg(t.surface_2))
            .child(
                h_flex()
                    .id(SharedString::from(format!("chat-history-{}", s.id)))
                    .flex_1()
                    .min_w_0()
                    .h(px(38.))
                    .px(px(8.))
                    .gap(px(10.))
                    .cursor_pointer()
                    .child(div().flex_none().size(px(6.)).rounded_full().when(is_current, |d| d.bg(t.accent)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_current { t.accent } else { t.text })
                            .child(when),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).text_color(t.muted).child(meta))
                    .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                    .on_click(open),
            )
            .child(
                div()
                    .id(SharedString::from(format!("chat-history-delete-{}", s.id)))
                    .flex_none()
                    .mr(px(4.))
                    .size(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .text_color(muted)
                    .child(Icon::new(IconName::Trash).size(px(14.)))
                    .tooltip(move |window, cx| Tooltip::new(if busy { m.delete_running } else { m.delete }).build(window, cx))
                    .when(busy, |d| d.opacity(0.45))
                    .when(!busy, |d| d.cursor_pointer().hover(move |s| s.text_color(danger)).on_click(delete)),
            )
    });
    v_flex()
        .id("chat-history-list")
        .w(px(328.))
        .max_h(px(348.))
        .overflow_y_scroll()
        .child(div().px(px(8.)).pt(px(6.)).pb(px(4.)).text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.muted).child(m.history))
        .children(rows)
        .into_any_element()
}

/// The LLM of new chats in a popover (web .llm-pop): its picker, then (`start`, from 새 대화) the start of one; the
/// note on how the open chat's LLM is changed.
fn llm_pop(panel: &Entity<ChatPanel>, start: bool, cx: &mut Context<PopoverState>) -> AnyElement {
    let m = &es_i18n::msg().chat;
    let t = tokens(cx);
    let p = panel.read(cx);
    let chat = p.chat.read(cx);
    let blocked = if chat.running() || chat.creating() {
        Some(m.start_running)
    } else if p.choice.is_none() {
        Some(es_i18n::msg().llm.no_llm)
    } else {
        None
    };
    let on_change: crate::llm::OnChoice = {
        let panel = panel.downgrade();
        Rc::new(move |choice, _, cx| {
            let _ = panel.update(cx, |_, cx| cx.emit(ChatPanelEvent::ChoiceChanged(choice)));
        })
    };
    let picker = crate::llm::provider_picker("chat-new-llm", Some(&p.providers), p.choice.as_ref(), on_change, cx);
    let start_button = start.then(|| {
        let strong = t.accent_strong;
        let (panel, popover) = (panel.downgrade(), cx.entity().downgrade());
        h_flex()
            .id("chat-new-start")
            .h(px(35.))
            .justify_center()
            .px(px(16.))
            .rounded(px(8.))
            .bg(t.accent)
            .text_color(t.accent_contrast)
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(m.start)
            .when_some(blocked, |b, why| b.opacity(0.45).tooltip(move |window, cx| Tooltip::new(why).build(window, cx)))
            .when(blocked.is_none(), |b| {
                b.cursor_pointer().hover(move |s| s.bg(strong)).on_click(move |_, window, cx| {
                    let _ = panel.update(cx, |p, cx| p.new_session(cx));
                    let _ = popover.update(cx, |s, cx| s.dismiss(window, cx));
                })
            })
    });
    v_flex()
        .w(px(276.))
        .gap(px(10.))
        .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(t.muted).child(m.new_chat_head))
        .child(picker)
        .children(start_button)
        .child(div().text_size(px(12.)).text_color(t.muted).child(m.new_chat_hint))
        .into_any_element()
}
