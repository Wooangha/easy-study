//! The 노트 tab (web NotesPanel.tsx): every Q&A of the lecture by slide (the server's STUDY_NOTES.md), all of them or
//! the focused slide's, each a card that opens on its own (closed cards render no Markdown). The file can be opened
//! (on this computer's server) and its path copied.

use std::collections::HashMap;

use es_api::{Client, NoteEntry, NotesResponse, ProviderInfo, slide_path};
use es_core::notes::{Expand, NoteAnswer, NotesBody, NotesFilter, PartialNote, QUESTION_LINE_MAX, card_open_by_default, first_line, multi_line, note_answer, note_count, notes_body};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::markdown;
use crate::palette::tokens;
use ui::Tone;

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

    /// `.note-card`: Q. and its meta line, opened by a click; open, the question (when it has more lines), its
    /// attachments and the answer.
    fn card(&mut self, entry: &NoteEntry, open: bool, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().chat;
        let t = tokens(cx);
        let extra = ui::extra(cx);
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
                    div().text_size(px(14.5)).child(markdown::render(&view, &this.extensions)).into_any_element()
                })
            };
            let mut col = v_flex().gap(px(6.)).pt(px(4.)).pr(px(14.)).pb(px(14.)).pl(px(28.)).when(multi_line(&q.text), |c| {
                c.child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .mb(px(2.))
                        .rounded(px(8.))
                        .bg(t.accent_soft)
                        .border_1()
                        .border_color(extra.user_border)
                        .text_size(px(13.))
                        .child(q.text.clone()),
                )
            });
            if !q.attachments.is_empty() {
                let notes = cx.entity().downgrade();
                let go = std::rc::Rc::new(move |slide: u32, cx: &mut App| {
                    let _ = notes.update(cx, |_, cx| cx.emit(NotesEvent::GoTo(slide)));
                });
                col = col.child(crate::chat_panel::attachment_thumbs(&self.client, &self.doc_id, &q.attachments, false, go, cx));
            }
            match note_answer(answer) {
                NoteAnswer::Missing => col = col.child(ui::msg_note(None, m.notes_no_answer, &t)),
                NoteAnswer::Complete => col = col.children(markdown(self, cx)),
                NoteAnswer::Partial { has_text, note } => {
                    if has_text {
                        col = col.children(markdown(self, cx));
                    }
                    col = col.child(match note {
                        PartialNote::Failed => ui::msg_error(Some(IconName::TriangleAlert), (m.answer_failed)(answer.and_then(|a| a.error.as_deref()).unwrap_or("")), &t),
                        PartialNote::Aborted => ui::msg_note(Some(IconName::Square), m.answer_aborted, &t),
                        PartialNote::Unfinished => ui::msg_note(Some(IconName::Hourglass), m.unfinished_elsewhere, &t),
                    });
                }
            }
            col
        });
        let hover = t.surface_2;
        v_flex()
            .when(!first, |c| c.border_t_1().border_color(t.border))
            .child(
                v_flex()
                    .id(SharedString::from(format!("note-{id}")))
                    .gap(px(2.))
                    .px(px(12.))
                    .py(px(9.))
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |s| s.bg(hover))
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(4.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.)).text_color(t.muted).mt(px(4.)))
                            .child(div().flex_1().min_w_0().child(format!("Q. {}", first_line(&q.text, QUESTION_LINE_MAX))))
                            .when(attachments > 0, |row| {
                                row.child(
                                    h_flex()
                                        .flex_none()
                                        .gap(px(2.))
                                        .mt(px(2.))
                                        .text_size(px(11.))
                                        .text_color(t.accent)
                                        .child(Icon::new(IconName::Paperclip).size(px(12.)))
                                        .child(attachments.to_string()),
                                )
                            }),
                    )
                    .child(div().pl(px(18.)).text_size(px(11.)).text_color(t.muted).child(meta))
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
        let t = tokens(cx);
        let slide = self.filter.slide(self.focused);
        let has_notes = self.notes.as_ref().is_some_and(|n| note_count(n) > 0);
        let path = self.notes.as_ref().map(|n| n.markdown_path.clone()).filter(|p| !p.is_empty());
        let (accent, accent_soft) = (t.accent, t.accent_soft);
        let toolbar = ui::toolbar(&t)
            .child(
                div().text_size(px(13.)).child(
                    Checkbox::new("notes-current")
                        .small()
                        .label(m.current_slide_only)
                        .checked(self.filter == NotesFilter::Current)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| this.set_filter(if *checked { NotesFilter::Current } else { NotesFilter::All }, cx))),
                ),
            )
            .when_some(
                match self.filter {
                    NotesFilter::Slide(n) => Some(n),
                    _ => None,
                },
                |row, n| {
                    row.child(
                        h_flex()
                            .id("notes-clear-filter")
                            .gap(px(4.))
                            .px(px(10.))
                            .py(px(1.))
                            .rounded_full()
                            .border_1()
                            .border_color(accent)
                            .bg(accent_soft)
                            .text_color(accent)
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .child((m.notes_only_slide)(n))
                            .child(Icon::new(IconName::Close).size(px(12.)))
                            .tooltip(ui::tip(m.notes_clear_filter))
                            .on_click(cx.listener(|this, _, _, cx| this.set_filter(NotesFilter::All, cx))),
                    )
                },
            )
            .child(div().flex_1())
            .child(
                ui::small_button("notes-expand", None, Some(if self.expand.open { m.notes_collapse_all } else { m.notes_expand_all }.into()), Tone::Plain, has_notes, &t).when(
                    has_notes,
                    |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.expand = this.expand.toggled();
                            this.opened.clear();
                            cx.notify();
                        }))
                    },
                ),
            )
            .child(
                ui::small_button("notes-refresh", Some(IconName::RefreshCw), None, Tone::Plain, !self.loading, &t)
                    .tooltip(ui::tip(m.refresh))
                    .when(!self.loading, |b| b.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
            );
        let can_open = has_notes && !self.remote;
        let file = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x(px(10.))
            .gap_y(px(4.))
            .px(px(12.))
            .py(px(6.))
            .border_b_1()
            .border_color(t.border)
            .bg(t.surface_2)
            .child(
                ui::file_link("notes-open-file", if has_notes && !self.remote { m.notes_open_file } else { "STUDY_NOTES.md" }, can_open, &t)
                    .when(can_open, |l| l.on_click(cx.listener(|this, _, _, cx| this.open_file(cx)))),
            )
            .when_some(path, |row, path| {
                row.child(
                    ui::path("notes-path", path, cx, &t)
                        .tooltip(ui::tip(if self.remote { m.path_title_remote } else { m.path_title }))
                        .on_click(cx.listener(|this, _, window, cx| this.copy_path(window, cx))),
                )
            });
        let error = self.error.clone().map(|e| ui::inline_error((m.notes_load_failed)(&e), &t));
        let body: Vec<AnyElement> = match notes_body(self.notes.as_ref(), self.error.is_some(), slide) {
            None => Vec::new(),
            Some(NotesBody::Loading) => vec![ui::quiet(es_i18n::msg().main.loading, &t).into_any_element()],
            Some(NotesBody::Empty) => vec![ui::empty(IconName::NotebookPen, m.notes_empty, Some(m.notes_empty_hint.into()), &t).into_any_element()],
            Some(NotesBody::NoneForSlide(n)) => vec![ui::quiet((m.notes_none_for_slide)(n), &t).into_any_element()],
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
                            .enumerate()
                            .map(|(i, entry)| {
                                let open = self.opened.get(&entry.question.id).copied().unwrap_or_else(|| card_open_by_default(self.expand, slide, group.entries.len()));
                                self.card(entry, open, i == 0, cx)
                            })
                            .collect();
                        let go = (es_i18n::msg().chat.notes_go_to_slide)(n);
                        v_flex()
                            .flex_none()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface)
                            .overflow_hidden()
                            .child(
                                h_flex()
                                    .gap(px(12.))
                                    .p(px(10.))
                                    .bg(t.surface_2)
                                    .border_b_1()
                                    .border_color(t.border)
                                    .child(
                                        div()
                                            .id(("note-group", n as usize))
                                            .flex_none()
                                            .w(px(116.))
                                            .h(px(65.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(t.border)
                                            .overflow_hidden()
                                            .bg(t.surface)
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(move |s| s.border_color(accent))
                                            .child(img(thumb).size_full().object_fit(ObjectFit::Contain))
                                            .tooltip(ui::tip(go.clone()))
                                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(NotesEvent::GoTo(n)))),
                                    )
                                    .child(
                                        v_flex()
                                            .items_start()
                                            .gap(px(4.))
                                            .text_size(px(12.))
                                            .child(
                                                ui::slide_chip(("note-chip", n as usize), format!("p.{n}"), 13., &t)
                                                    .tooltip(ui::tip(go))
                                                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(NotesEvent::GoTo(n)))),
                                            )
                                            .child(div().text_color(t.muted).child((m.notes_count)(group.entries.len()))),
                                    ),
                            )
                            .children(cards)
                            .into_any_element()
                    })
                    .collect()
            }
        };
        v_flex()
            .size_full()
            .bg(t.surface)
            .child(toolbar)
            .child(file)
            .child(v_flex().id("notes-scroll").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).gap(px(14.)).children(error).children(body))
    }
}

/// The web's side-panel pieces (web/src/styles.css), drawn alike by the 정리본, 노트, 메모 and 녹음 tabs: the toolbar
/// row, the small bordered buttons, the segmented switch, the slide chip, the empty state and the inline notes.
pub mod ui {
    use gpui_kit::assets::IconName;
    use gpui_kit::component::tooltip::Tooltip;
    use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
    use gpui_kit::prelude::FluentBuilder;
    use gpui_kit::*;

    use crate::palette::Tokens;

    /// The web colors palette::Tokens leaves out: var(--user-border) (the border of accent-soft boxes), var(--code-bg),
    /// var(--rec) and var(--rec-soft) (recording red).
    pub struct Extra {
        pub user_border: Hsla,
        pub code_bg: Hsla,
        pub rec: Hsla,
        pub rec_soft: Hsla,
    }

    pub fn extra(cx: &App) -> Extra {
        let c = |light: u32, dark: u32| -> Hsla { rgb(if cx.theme().mode.is_dark() { dark } else { light }).into() };
        Extra { user_border: c(0xdce3ff, 0x2c3760), code_bg: c(0xf4f5f8, 0x10131a), rec: c(0xd92d3a, 0xff5c68), rec_soft: c(0xfdecee, 0x3a1a1f) }
    }

    /// var(--shadow-sm).
    pub fn shadow_sm() -> Vec<BoxShadow> {
        vec![BoxShadow { color: hsla(0.61, 0.43, 0.11, 0.07), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false }]
    }

    /// `.notes-toolbar`: the row of controls at the top of a tab, a line under it.
    pub fn toolbar(t: &Tokens) -> Div {
        h_flex().flex_none().flex_wrap().gap(px(8.)).px(px(12.)).py(px(8.)).border_b_1().border_color(t.border)
    }

    #[derive(Clone, Copy, PartialEq)]
    pub enum Tone {
        Plain,
        /// `.accent`: the action the panel suggests.
        Accent,
        Danger,
        /// `.is-active`: a toggle that is on.
        Active,
    }

    /// `.ghost-btn.small`: an icon and/or a label in a bordered 12px button. A disabled one is dimmed; the caller
    /// adds its on_click only when `enabled`.
    pub fn small_button(id: impl Into<ElementId>, icon: Option<IconName>, label: Option<SharedString>, tone: Tone, enabled: bool, t: &Tokens) -> Stateful<Div> {
        let (fg, border, bg, hover_bg, hover_border) = match tone {
            Tone::Plain => (t.text, t.border, t.surface, t.surface_2, t.border_strong),
            Tone::Accent => (t.accent, t.accent, t.surface, t.accent_soft, t.accent),
            Tone::Danger => (t.danger, t.danger, t.surface, t.danger_soft, t.danger),
            Tone::Active => (t.accent, t.accent, t.accent_soft, t.accent_soft, t.accent),
        };
        h_flex()
            .id(id)
            .flex_none()
            .justify_center()
            .h(px(24.))
            .gap(px(4.))
            .px(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_size(px(12.))
            .line_height(px(15.6))
            .text_color(fg)
            .when(tone != Tone::Plain, |b| b.font_weight(FontWeight::SEMIBOLD))
            .whitespace_nowrap()
            .map(|b| if enabled { b.cursor_pointer().hover(move |s| s.bg(hover_bg).border_color(hover_border)) } else { b.opacity(0.5) })
            .when_some(icon, |b, icon| b.child(crate::assets::media_icon(icon).size(px(14.))))
            .when_some(label, |b, label| b.child(label))
    }

    /// `.ghost-btn.tiny`: borderless, muted, 11px.
    pub fn tiny_button(id: impl Into<ElementId>, icon: Option<IconName>, label: impl Into<SharedString>, t: &Tokens) -> Stateful<Div> {
        let (hover_bg, hover_border) = (t.surface_2, t.border_strong);
        h_flex()
            .id(id)
            .flex_none()
            .gap(px(4.))
            .px(px(6.))
            .py(px(1.))
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .text_size(px(11.))
            .text_color(t.muted)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
            .when_some(icon, |b, icon| b.child(Icon::new(icon).size(px(12.5))))
            .child(label.into())
    }

    /// `.segmented`: the frame of a two- or three-way switch; its buttons are `segment`s.
    pub fn segmented(t: &Tokens) -> Div {
        h_flex().flex_none().p(px(2.)).rounded(px(8.)).bg(t.surface_2).border_1().border_color(t.border)
    }

    /// A button of a `segmented` switch: the pressed one is raised in the surface color.
    pub fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, pressed: bool, t: &Tokens) -> Stateful<Div> {
        let text = t.text;
        div()
            .id(id)
            .px(px(10.))
            .py(px(3.))
            .rounded(px(6.))
            .text_size(px(12.))
            .line_height(px(18.))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .cursor_pointer()
            .map(|s| if pressed { s.bg(t.surface).text_color(t.text).shadow(shadow_sm()) } else { s.text_color(t.muted).hover(move |s| s.text_color(text)) })
            .child(label.into())
    }

    /// `.slide-chip`: "p.N" in a rounded accent label; `size` is its text size (11px; 12 and 13 in some places).
    pub fn slide_chip(id: impl Into<ElementId>, label: impl Into<SharedString>, size: f32, t: &Tokens) -> Stateful<Div> {
        let accent = t.accent;
        h_flex()
            .id(id)
            .flex_none()
            .px(px(if size > 11. { 9. } else { 7. }))
            .rounded_full()
            .border_1()
            .border_color(t.border)
            .bg(t.surface_2)
            .text_color(t.accent)
            .text_size(px(size))
            .line_height(px(size * 1.6))
            .font_weight(FontWeight::BOLD)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |s| s.border_color(accent))
            .child(label.into())
    }

    /// A tooltip of `text` (for `.tooltip(…)`).
    pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text: SharedString = text.into();
        move |window, cx| Tooltip::new(text.clone()).build(window, cx)
    }

    /// `.notes-empty` with `.chat-empty-icon`: a large thin icon, a line and a muted hint, centred.
    pub fn empty(icon: IconName, title: impl Into<SharedString>, hint: Option<SharedString>, t: &Tokens) -> Div {
        v_flex()
            .items_center()
            .gap(px(6.))
            .my(px(40.))
            .mx_auto()
            .text_center()
            .text_color(t.text)
            .child(Icon::new(icon).size(px(36.)).text_color(t.text_2))
            .child(div().pt(px(4.)).child(title.into()))
            .when_some(hint, |e, hint| e.child(div().text_size(px(12.)).text_color(t.muted).child(hint)))
    }

    /// `.notes-empty.muted`: one quiet centred line (loading, nothing for this filter).
    pub fn quiet(text: impl Into<SharedString>, t: &Tokens) -> Div {
        div().my(px(40.)).w_full().text_center().text_color(t.muted).child(text.into())
    }

    /// `.msg-error`: a red note on a soft red background.
    pub fn msg_error(icon: Option<IconName>, text: impl Into<SharedString>, t: &Tokens) -> Div {
        h_flex()
            .items_start()
            .gap(px(4.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(t.danger_soft)
            .text_color(t.danger)
            .text_size(px(12.5))
            .when_some(icon, |e, icon| e.child(Icon::new(icon).size(px(14.)).flex_none().mt(px(2.))))
            .child(div().flex_1().min_w_0().child(text.into()))
    }

    /// `.msg-note`: a muted 12px line with its icon.
    pub fn msg_note(icon: Option<IconName>, text: impl Into<SharedString>, t: &Tokens) -> Div {
        h_flex()
            .items_start()
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(t.muted)
            .when_some(icon, |e, icon| e.child(crate::assets::media_icon(icon).size(px(13.)).flex_none().mt(px(2.))))
            .child(div().flex_1().min_w_0().child(text.into()))
    }

    /// `.inline-error`: a failure at the top of a list.
    pub fn inline_error(text: impl Into<SharedString>, t: &Tokens) -> Div {
        h_flex()
            .flex_none()
            .items_start()
            .gap(px(6.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .bg(t.danger_soft)
            .text_color(t.danger)
            .text_size(px(13.))
            .child(Icon::new(IconName::TriangleAlert).size(px(15.)).flex_none().mt(px(2.)))
            .child(div().flex_1().min_w_0().child(text.into()))
    }

    /// `.path`: a file's path in small mono type, copied by a click (the caller's on_click).
    pub fn path(id: impl Into<ElementId>, text: impl Into<SharedString>, cx: &App, t: &Tokens) -> Stateful<Div> {
        let hover = t.text_2;
        div()
            .id(id)
            .min_w_0()
            .font_family(cx.theme().mono_font_family.clone())
            .text_size(px(11.))
            .text_color(t.muted)
            .cursor_pointer()
            .hover(move |s| s.text_color(hover))
            .child(text.into())
    }

    /// `.notes-file-link`: an accent link with its icon (a muted label when there is nothing to open).
    pub fn file_link(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, t: &Tokens) -> Stateful<Div> {
        h_flex()
            .id(id)
            .flex_none()
            .gap(px(4.))
            .text_size(px(12.))
            .map(|l| if enabled { l.text_color(t.accent).font_weight(FontWeight::SEMIBOLD).cursor_pointer() } else { l.text_color(t.muted) })
            .child(Icon::new(IconName::FileText).size(px(14.)))
            .child(label.into())
    }

    /// `.tips`: the grey box of hints under an empty state.
    pub fn tips(rows: impl IntoIterator<Item = (IconName, SharedString)>, t: &Tokens) -> Div {
        v_flex()
            .self_stretch()
            .gap(px(4.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .bg(t.surface_2)
            .text_left()
            .text_size(px(12.))
            .text_color(t.muted)
            .children(rows.into_iter().map(|(icon, text)| {
                h_flex().items_start().gap(px(6.)).child(Icon::new(icon).size(px(14.)).flex_none().mt(px(1.))).child(div().flex_1().min_w_0().child(text))
            }))
    }
}
