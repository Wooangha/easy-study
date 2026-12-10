//! The 노트 tab (web NotesPanel.tsx): every Q&A of the lecture by slide (the server's STUDY_NOTES.md), all of them or
//! the focused slide's, each a card that opens on its own (closed cards render no Markdown). The file can be opened
//! (on this computer's server) and its path copied.

use std::collections::HashMap;

use es_api::{Client, NoteEntry, NotesResponse, ProviderInfo, slide_path};
use es_core::notes::{Expand, NoteAnswer, NotesBody, NotesFilter, PartialNote, QUESTION_LINE_MAX, card_open_by_default, first_line, multi_line, note_answer, note_count, notes_body};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::markdown;

pub enum NotesEvent {
    GoTo(u32),
}

impl EventEmitter<NotesEvent> for NotesPanel {}

pub struct NotesPanel {
    client: std::sync::Arc<Client>,
    pub doc_id: String,
    deck_rev: u32,
    /// The server is on another computer (its path is there; the file cannot be opened here).
    remote: bool,
    pub providers: Vec<ProviderInfo>,
    pub notes: Option<NotesResponse>,
    pub error: Option<String>,
    loading: bool,
    pub filter: NotesFilter,
    pub focused: u32,
    expand: Expand,
    /// Cards opened or closed by hand (by question id) since the last 모두 펼치기 / 모두 접기.
    opened: HashMap<String, bool>,
    views: HashMap<String, Entity<TextViewState>>,
    extensions: MarkdownExtensions,
}

impl NotesPanel {
    pub fn new(client: std::sync::Arc<Client>, doc_id: String, deck_rev: u32, remote: bool, providers: Vec<ProviderInfo>, focused: u32, cx: &mut Context<Self>) -> Self {
        let mut panel = NotesPanel {
            client,
            doc_id,
            deck_rev,
            remote,
            providers,
            notes: None,
            error: None,
            loading: false,
            filter: NotesFilter::All,
            focused,
            expand: Expand::default(),
            opened: HashMap::new(),
            views: HashMap::new(),
            extensions: markdown::extensions(),
        };
        panel.refresh(cx);
        panel
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let (client, doc) = (self.client.clone(), self.doc_id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.notes(&doc) }).await;
            let _ = this.update(cx, |p, cx| {
                p.loading = false;
                match result {
                    Ok(notes) => {
                        p.notes = Some(notes);
                        p.error = None;
                    }
                    Err(e) => p.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn set_focused(&mut self, slide: u32, cx: &mut Context<Self>) {
        self.focused = slide;
        if self.filter == NotesFilter::Current {
            cx.notify();
        }
    }

    /// Only slide `slide` (a slide's 노트 badge).
    pub fn show_slide(&mut self, slide: u32, cx: &mut Context<Self>) {
        self.filter = NotesFilter::Slide(slide);
        self.opened.clear();
        cx.notify();
    }

    fn set_filter(&mut self, filter: NotesFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.opened.clear();
        cx.notify();
    }

    fn open_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.notes.as_ref().map(|n| n.markdown_path.clone()) else { return };
        if !self.remote {
            cx.open_with_system(std::path::Path::new(&path));
        }
    }

    fn copy_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.notes.as_ref().map(|n| n.markdown_path.clone()) else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(path));
        let m = &es_i18n::msg().chat;
        window.push_notification(Notification::success(if self.remote { m.path_copied_remote } else { m.path_copied }), cx);
    }

    fn view(&mut self, id: &str, text: &str, cx: &mut Context<Self>) -> Entity<TextViewState> {
        if let Some(view) = self.views.get(id) {
            return view.clone();
        }
        let view = markdown::new_view(text, cx);
        self.views.insert(id.to_string(), view.clone());
        view
    }

    fn card(&mut self, entry: &NoteEntry, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let q = &entry.question;
        let id = q.id.clone();
        let attachments = q.attachments.len();
        let provider = es_core::providers::provider_label(&self.providers, &entry.provider);
        let meta = format!("{} · {} · {}", entry.session_title, provider, es_i18n::format_time(&q.created_at));
        let body = open.then(|| {
            let answer = entry.answer.as_ref();
            let markdown = |this: &mut Self, cx: &mut Context<Self>| {
                answer.map(|a| {
                    let view = this.view(&a.id, &a.text, cx);
                    div().text_sm().child(markdown::render(&view, &this.extensions)).into_any_element()
                })
            };
            let mut col = v_flex().gap_1p5().pl_5().pt_1().when(multi_line(&q.text), |c| c.child(div().text_sm().text_color(theme.muted_foreground).child(q.text.clone())));
            if !q.attachments.is_empty() {
                let notes = cx.entity().downgrade();
                let go = std::rc::Rc::new(move |slide: u32, cx: &mut App| {
                    let _ = notes.update(cx, |_, cx| cx.emit(NotesEvent::GoTo(slide)));
                });
                col = col.child(crate::chat_panel::attachment_thumbs(&self.client, &self.doc_id, &q.attachments, false, go, cx));
            }
            match note_answer(answer) {
                NoteAnswer::Missing => col = col.child(div().text_xs().text_color(theme.muted_foreground).child(m.notes_no_answer)),
                NoteAnswer::Complete => col = col.children(markdown(self, cx)),
                NoteAnswer::Partial { has_text, note } => {
                    if has_text {
                        col = col.children(markdown(self, cx));
                    }
                    let (icon, text, color) = match note {
                        PartialNote::Failed => (IconName::TriangleAlert, (m.answer_failed)(answer.and_then(|a| a.error.as_deref()).unwrap_or("")), theme.danger),
                        PartialNote::Aborted => (IconName::Square, m.answer_aborted.to_string(), theme.muted_foreground),
                        PartialNote::Unfinished => (IconName::Hourglass, m.unfinished_elsewhere.to_string(), theme.muted_foreground),
                    };
                    col = col.child(h_flex().gap_1p5().text_xs().text_color(color).child(Icon::new(icon).xsmall()).child(text));
                }
            }
            col
        });
        v_flex()
            .gap_0p5()
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .id(SharedString::from(format!("note-{id}")))
                    .cursor(CursorStyle::PointingHand)
                    .child(
                        h_flex()
                            .gap_1()
                            .text_sm()
                            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall().text_color(theme.muted_foreground))
                            .child(div().flex_1().min_w_0().child(format!("Q. {}", first_line(&q.text, QUESTION_LINE_MAX))))
                            .when(attachments > 0, |row| {
                                row.child(h_flex().gap_0p5().text_xs().text_color(theme.muted_foreground).child(Icon::new(IconName::Paperclip).xsmall()).child(attachments.to_string()))
                            }),
                    )
                    .child(div().pl_5().text_xs().text_color(theme.muted_foreground).child(meta))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.opened.insert(id.clone(), !open);
                        cx.notify();
                    })),
            )
            .children(body)
            .into_any_element()
    }
}

impl Render for NotesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().chat;
        let theme = cx.theme().clone();
        let slide = self.filter.slide(self.focused);
        let has_notes = self.notes.as_ref().is_some_and(|n| note_count(n) > 0);
        let path = self.notes.as_ref().map(|n| n.markdown_path.clone()).filter(|p| !p.is_empty());
        let toolbar = h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Checkbox::new("notes-current")
                    .small()
                    .label(m.current_slide_only)
                    .checked(self.filter == NotesFilter::Current)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| this.set_filter(if *checked { NotesFilter::Current } else { NotesFilter::All }, cx))),
            )
            .when_some(match self.filter {
                NotesFilter::Slide(n) => Some(n),
                _ => None,
            }, |row, n| {
                row.child(
                    Button::new("notes-clear-filter")
                        .xsmall()
                        .outline()
                        .label((m.notes_only_slide)(n))
                        .icon(IconName::Close)
                        .tooltip(m.notes_clear_filter)
                        .on_click(cx.listener(|this, _, _, cx| this.set_filter(NotesFilter::All, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("notes-expand")
                    .xsmall()
                    .ghost()
                    .label(if self.expand.open { m.notes_collapse_all } else { m.notes_expand_all })
                    .disabled(!has_notes)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.expand = this.expand.toggled();
                        this.opened.clear();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("notes-refresh")
                    .xsmall()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip(m.refresh)
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        let file = h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .child(
                Button::new("notes-open-file")
                    .xsmall()
                    .ghost()
                    .icon(IconName::FileText)
                    .label(if has_notes && !self.remote { m.notes_open_file } else { "STUDY_NOTES.md" })
                    .disabled(!has_notes || self.remote)
                    .on_click(cx.listener(|this, _, _, cx| this.open_file(cx))),
            )
            .when_some(path, |row, path| {
                row.child(
                    div()
                        .id("notes-path")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .cursor(CursorStyle::PointingHand)
                        .child(path)
                        .tooltip({
                            let title = if self.remote { m.path_title_remote } else { m.path_title };
                            move |window, cx| gpui_kit::component::tooltip::Tooltip::new(title).build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.copy_path(window, cx))),
                )
            });
        let error = self.error.clone().map(|e| {
            h_flex().gap_1p5().px_3().text_sm().text_color(theme.danger).child(Icon::new(IconName::TriangleAlert).small()).child((m.notes_load_failed)(&e))
        });
        let body: Vec<AnyElement> = match notes_body(self.notes.as_ref(), self.error.is_some(), slide) {
            None => Vec::new(),
            Some(NotesBody::Loading) => vec![div().text_sm().text_color(theme.muted_foreground).child(es_i18n::msg().main.loading).into_any_element()],
            Some(NotesBody::Empty) => vec![
                v_flex()
                    .items_center()
                    .gap_2()
                    .pt_8()
                    .text_center()
                    .child(Icon::new(IconName::NotebookPen).large().text_color(theme.muted_foreground))
                    .child(div().text_sm().child(m.notes_empty))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(m.notes_empty_hint))
                    .into_any_element(),
            ],
            Some(NotesBody::NoneForSlide(n)) => vec![div().text_sm().text_color(theme.muted_foreground).child((m.notes_none_for_slide)(n)).into_any_element()],
            Some(NotesBody::Groups(groups)) => {
                let groups: Vec<_> = groups.into_iter().cloned().collect();
                let (doc, rev) = (self.doc_id.clone(), self.deck_rev);
                groups
                    .iter()
                    .map(|group| {
                        let n = group.slide;
                        let thumb = self.client.url(&slide_path::thumb(&doc, rev, n));
                        let cards: Vec<AnyElement> = group
                            .entries
                            .iter()
                            .map(|entry| {
                                let open = self.opened.get(&entry.question.id).copied().unwrap_or_else(|| card_open_by_default(self.expand, slide, group.entries.len()));
                                self.card(entry, open, cx)
                            })
                            .collect();
                        v_flex()
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .id(("note-group", n as usize))
                                    .gap_2()
                                    .cursor(CursorStyle::PointingHand)
                                    .child(div().w(px(64.)).h(px(40.)).rounded_sm().overflow_hidden().bg(theme.muted).child(img(thumb).size_full().object_fit(ObjectFit::Contain)))
                                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(format!("p.{n}")))
                                    .child(div().text_xs().text_color(theme.muted_foreground).child((m.notes_count)(group.entries.len())))
                                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new((es_i18n::msg().chat.notes_go_to_slide)(n)).build(window, cx))
                                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(NotesEvent::GoTo(n)))),
                            )
                            .children(cards)
                            .into_any_element()
                    })
                    .collect()
            }
        };
        v_flex()
            .size_full()
            .child(toolbar)
            .child(file)
            .child(v_flex().id("notes-scroll").flex_1().min_h_0().overflow_y_scroll().px_3().pb_4().gap_3().children(error).children(body))
    }
}
