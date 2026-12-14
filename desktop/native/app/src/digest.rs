//! The 정리본 panel beside the slides (DESIGN §11; web/src/components/DigestPanel.tsx): the LLM's transcription of
//! every slide with its explanations, and the lecture's summary, which new chats reuse instead of the images. The
//! panel starts, continues, redoes (after asking) and stops the digest, follows it every 2 s while it runs and says
//! once how it ended; 현재 슬라이드 shows the focused slide's entry, 전체 every slide's with the focused one scrolled
//! to. What it shows and offers comes from es_core::digest.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use es_api::{ApiError, Client, DigestInfo, DigestSlide, DocMeta, ProviderInfo, StartDigestRequest};
use es_core::digest::{ContinueLabel, DigestView, Finished, NoteHint, StatusLabel, continue_label, digest_note, digest_view, finished, status_label};
use es_core::providers::{ProviderChoice, effort_name, provider_label};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::{Icon, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::markdown;
use crate::notes::ui::{self, Tone};
use crate::palette::{Tokens, tokens};

/// How often a running digest is asked about (web: useDigest, 2 s).
const POLL: Duration = Duration::from_secs(2);
/// The key of the lecture summary's markdown view (slides are 1-based).
const SUMMARY: u32 = 0;

/// The LLMs the server has and the one a start runs on (None: none is available).
pub struct Llm {
    pub providers: Vec<ProviderInfo>,
    pub choice: Option<ProviderChoice>,
}

pub enum DigestEvent {
    /// A slide chip was clicked: the viewer goes there.
    GoTo(u32),
    /// 현재 슬라이드 / 전체 (true).
    ModeChanged(bool),
}

pub struct DigestPanel {
    pub doc: DocMeta,
    client: Arc<Client>,
    providers: Vec<ProviderInfo>,
    /// The LLM a start runs on (None: none is available).
    pub choice: Option<ProviderChoice>,
    pub info: Option<DigestInfo>,
    /// Why the last look at the digest failed.
    pub error: Option<String>,
    pub loading: bool,
    /// A start or a stop on its way.
    pub pending: bool,
    pub focused: u32,
    pub all: bool,
    summary_open: bool,
    /// Each entry's markdown view and the text it shows (SUMMARY: the lecture summary's).
    views: HashMap<u32, (String, Entity<TextViewState>)>,
    extensions: MarkdownExtensions,
    scroll: ScrollHandle,
    /// The slide 전체 still has to scroll to (once its entries are laid out).
    scroll_to: Option<u32>,
    poll: Option<Task<()>>,
}

impl EventEmitter<DigestEvent> for DigestPanel {}

impl DigestPanel {
    pub fn new(
        doc: DocMeta,
        client: Arc<Client>,
        Llm { providers, choice }: Llm,
        focused: u32,
        all: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = DigestPanel {
            doc,
            client,
            providers,
            choice,
            info: None,
            error: None,
            loading: false,
            pending: false,
            focused,
            all,
            summary_open: false,
            views: HashMap::new(),
            extensions: markdown::extensions(),
            scroll: ScrollHandle::new(),
            scroll_to: all.then_some(focused),
            poll: None,
        };
        this.refresh(window, cx);
        this
    }

    pub fn view(&self) -> Option<DigestView> {
        self.info.as_ref().map(|info| digest_view(info, self.doc.page_count))
    }

    /// Asks the server again.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        let (client, doc_id) = (self.client.clone(), self.doc.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.digest(&doc_id) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok(info) => this.take(info, window, cx),
                    Err(e) => {
                        this.error = Some(e.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The digest as the server has it: its views follow, a run that ended says so, a running one is followed.
    fn take(&mut self, info: DigestInfo, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().digest;
        match finished(self.info.as_ref().map(|i| i.status.as_str()), &info) {
            Some(Finished::Done) => window.push_notification(Notification::success(m.done), cx),
            Some(Finished::DoneWithFailures(n)) => window.push_notification(Notification::warning((m.done_with_failures)(n)), cx),
            Some(Finished::Failed) => {
                window.push_notification(Notification::error((m.failed)(info.error.as_deref().unwrap_or_default())), cx)
            }
            None => {}
        }
        self.error = None;
        let mut texts: HashMap<u32, &str> = info.slides.iter().map(|s| (s.slide, s.markdown.as_str())).collect();
        if let Some(summary) = &info.summary {
            texts.insert(SUMMARY, summary);
        }
        self.views.retain(|key, _| texts.contains_key(key));
        for (key, text) in texts {
            match self.views.get_mut(&key) {
                Some((shown, _)) if shown == text => {}
                Some((shown, view)) => {
                    *shown = text.to_string();
                    markdown::set_text(view, text, cx);
                }
                None => {
                    let view = markdown::new_view(text, cx);
                    self.views.insert(key, (text.to_string(), view));
                }
            }
        }
        let running = info.status == "running";
        self.info = Some(info);
        if running {
            self.follow(window, cx);
        }
        cx.notify();
    }

    /// Asks every POLL while the digest runs.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.poll.is_some() {
            return;
        }
        self.poll = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let Ok((client, doc_id)) = this.update(cx, |this, _| (this.client.clone(), this.doc.id.clone())) else { return };
                let result = cx.background_executor().spawn(async move { client.digest(&doc_id) }).await;
                let Ok(running) = this.update_in(cx, |this, window, cx| {
                    match result {
                        Ok(info) => this.take(info, window, cx),
                        Err(e) => {
                            this.error = Some(e.to_string());
                            cx.notify();
                        }
                    }
                    let running = this.info.as_ref().is_some_and(|i| i.status == "running");
                    if !running {
                        this.poll = None;
                    }
                    running
                }) else {
                    return;
                };
                if !running {
                    return;
                }
            }
        }));
    }

    /// 정리본 만들기 / 이어서 만들기 (`force`: 다시 만들기, after asking).
    pub fn start(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !force {
            self.send_start(false, window, cx);
            return;
        }
        let m = &es_i18n::msg().digest;
        let panel = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let panel = panel.clone();
            alert
                .title(m.redo_confirm_title)
                .description(m.redo_confirm_message)
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(m.redo)
                .ok_variant(ButtonVariant::Primary)
                .on_ok(move |_, window, cx| {
                    let _ = panel.update(cx, |this, cx| this.send_start(true, window, cx));
                    true
                })
        });
    }

    fn send_start(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.choice.clone() else { return };
        if self.pending {
            return;
        }
        self.pending = true;
        let request = StartDigestRequest {
            provider: choice.provider,
            model: Some(choice.model).filter(|m| !m.is_empty()),
            effort: Some(choice.effort).filter(|e| !e.is_empty()),
            force: force.then_some(true),
        };
        let (client, doc_id) = (self.client.clone(), self.doc.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.start_digest(&doc_id, &request) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = false;
                let m = &es_i18n::msg().digest;
                match result {
                    Ok(info) => this.take(info, window, cx),
                    Err(ApiError::Status { status: 409, .. }) => {
                        window.push_notification(Notification::info(m.already_running), cx);
                        this.refresh(window, cx);
                    }
                    Err(e) => window.push_notification(Notification::error((m.start_failed)(&e.to_string())), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// 중지: the slides done stay.
    pub fn abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        let (client, doc_id) = (self.client.clone(), self.doc.id.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.abort_digest(&doc_id) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.pending = false;
                if let Err(e) = result {
                    window.push_notification(Notification::error((es_i18n::msg().digest.abort_failed)(&e.to_string())), cx);
                }
                this.refresh(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// The viewer's focused slide (전체 scrolls to it).
    pub fn set_focused(&mut self, slide: u32, cx: &mut Context<Self>) {
        if slide != self.focused {
            self.focused = slide;
            if self.all {
                self.scroll_to = Some(slide);
            }
            cx.notify();
        }
    }

    pub fn set_all(&mut self, all: bool, cx: &mut Context<Self>) {
        if all != self.all {
            self.all = all;
            self.scroll_to = all.then_some(self.focused);
            self.scroll.set_offset(point(px(0.), px(0.)));
            cx.emit(DigestEvent::ModeChanged(all));
            cx.notify();
        }
    }

    /// The LLM a start runs on: "Claude Code · sonnet · 추론 높음".
    fn chosen(&self) -> Option<String> {
        let c = self.choice.as_ref()?;
        Some(llm_label(&self.providers, &c.provider, &c.model, &c.effort))
    }

    fn start_title(&self) -> String {
        let m = es_i18n::msg();
        self.chosen().map_or_else(|| m.llm.no_llm.to_string(), |llm| (m.digest.start_title)(&llm))
    }

    fn slide_chip(&self, slide: u32, size: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = tokens(cx);
        ui::slide_chip(SharedString::from(format!("digest-chip-{slide}")), format!("p.{slide}"), size, &t)
            .tooltip(ui::tip(es_i18n::msg().digest.go_to_slide))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DigestEvent::GoTo(slide))))
    }

    /// `.notes-toolbar`: 현재 슬라이드 | 전체, and 새로고침.
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        let enabled = !self.loading;
        ui::toolbar(&t)
            .child(
                ui::segmented(&t)
                    .child(ui::segment("digest-current", m.mode_current, !self.all, &t).on_click(cx.listener(|this, _, _, cx| this.set_all(false, cx))))
                    .child(ui::segment("digest-all", m.mode_all, self.all, &t).on_click(cx.listener(|this, _, _, cx| this.set_all(true, cx)))),
            )
            .child(div().flex_1())
            .child(
                ui::small_button("digest-refresh", Some(IconName::RefreshCw), None, Tone::Plain, enabled, &t)
                    .tooltip(ui::tip(m.refresh))
                    .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx)))),
            )
    }

    /// `.digest-status`: a grey strip under the toolbar — how the digest stands, who made it, its buttons, the
    /// progress, the server's note, DIGEST.md and its path, the hint.
    fn render_status(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> impl IntoElement {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        let enabled = self.choice.is_some() && !self.pending;
        let start_title = self.start_title();
        let made_with = info.provider.as_ref().map(|p| {
            let llm = llm_label(&self.providers, p, info.model.as_deref().unwrap_or_default(), info.effort.as_deref().unwrap_or_default());
            match info.updated_at.as_deref().map(es_i18n::format_time).filter(|t| !t.is_empty()) {
                Some(time) => format!("{llm} · {time}"),
                None => llm,
            }
        });
        let label = status_label(info, v);
        let label_color = match info.status.as_str() {
            "ready" => t.ok,
            "error" | "aborted" => t.warn,
            _ => t.text,
        };
        let buttons = if v.running {
            h_flex().child(
                ui::small_button("digest-stop", Some(IconName::Square), Some(m.stop.into()), Tone::Danger, !self.pending, &t)
                    .when(!self.pending, |b| b.on_click(cx.listener(|this, _, window, cx| this.abort(window, cx)))),
            )
        } else {
            h_flex()
                .gap(px(8.))
                .when_some(continue_label(info, v), |row, label| {
                    row.child(
                        ui::small_button("digest-continue", Some(continue_icon(label)), Some(continue_text(label).into()), Tone::Accent, enabled, &t)
                            .tooltip(ui::tip(start_title.clone()))
                            .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.start(false, window, cx)))),
                    )
                })
                .child(
                    ui::small_button("digest-redo", None, Some(m.redo.into()), Tone::Plain, enabled, &t)
                        .tooltip(ui::tip(start_title.clone()))
                        .when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.start(true, window, cx)))),
                )
        };
        let note = digest_note(info, v);
        let path = info.markdown_path.clone();
        v_flex()
            .flex_none()
            .gap(px(6.))
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(t.border)
            .bg(t.surface_2)
            .text_size(px(12.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .gap_y(px(4.))
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(label_color)
                            .when_some(status_icon(label), |l, icon| l.child(crate::assets::media_icon(icon).size(px(14.))))
                            .child(status_text(label)),
                    )
                    .when_some(made_with, |row, text| row.child(div().text_color(t.muted).child(text)))
                    .when_some(info.usage, |row, usage| {
                        let tokens = (es_i18n::msg().format.tokens)(usage.total());
                        row.child(div().text_color(t.muted).child((m.tokens)(&tokens)))
                    })
                    .child(div().flex_1())
                    .child(buttons),
            )
            .when(!v.complete, |block| {
                let fraction = if v.total > 0 { v.done as f32 / v.total as f32 } else { 0. };
                block.child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(6.))
                                .rounded_full()
                                .bg(t.surface_3)
                                .overflow_hidden()
                                .child(div().h_full().w(relative(fraction)).rounded_full().bg(t.accent)),
                        )
                        .child(div().text_color(t.muted).child(format!("{} / {}", v.done, v.total))),
                )
            })
            .when_some(note, |block, (message, hint)| {
                let hint = hint.map(|hint| match hint {
                    NoteHint::Outdated => m.hint_outdated,
                    NoteHint::Missing => m.hint_missing,
                });
                let note = if info.status == "error" { ui::msg_error(Some(IconName::TriangleAlert), message, &t) } else { ui::msg_note(Some(IconName::TriangleAlert), message, &t) };
                block.child(v_flex().child(note).when_some(hint, |n, hint| n.child(div().mt(px(4.)).text_color(t.muted).child(hint))))
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x(px(10.))
                    .gap_y(px(2.))
                    .child(match v.has_any {
                        // The web's link to digest.md, opened with the system's app.
                        true => {
                            let (client, id, name) = (self.client.clone(), self.doc.id.clone(), crate::workspace::markdown_name(&self.doc.title, "DIGEST.md"));
                            ui::file_link("digest-file", m.open_file, true, &t).on_click(move |_, window, cx| {
                                let id = id.clone();
                                crate::workspace::open_markdown(client.clone(), move |c| c.digest_markdown(&id), name.clone(), window, cx)
                            })
                        }
                        false => ui::file_link("digest-file", "DIGEST.md", false, &t),
                    })
                    .when(!path.is_empty(), |row| {
                        row.child(
                            ui::path("digest-path", path.clone(), cx, &t)
                                .tooltip(ui::tip(m.copy_path))
                                .on_click(move |_, window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                    window.push_notification(Notification::success(es_i18n::msg().digest.path_copied), cx);
                                }),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap(px(4.))
                    .text_size(px(11.5))
                    .text_color(t.muted)
                    .child(Icon::new(IconName::Zap).size(px(13.)).flex_none().mt(px(1.)))
                    .child(div().flex_1().min_w_0().child(m.hint)),
            )
    }

    /// `.digest-intro`: no digest yet — what it is, the tips, 정리본 만들기 and the LLM it is made with.
    fn render_intro(&self, v: &DigestView, cx: &mut Context<Self>) -> AnyElement {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        let count = (m.slides)(v.total);
        let intro = format!("{}{count}{}", m.intro.0, m.intro.1);
        let bold = m.intro.0.len()..m.intro.0.len() + count.len();
        let enabled = self.choice.is_some() && !self.pending;
        let (accent, accent_strong) = (t.accent, t.accent_strong);
        v_flex()
            .w_full()
            .max_w(px(440.))
            .mx_auto()
            .my(px(24.))
            .gap(px(10.))
            .items_center()
            .text_center()
            .text_color(t.text_2)
            .child(Icon::new(IconName::NotebookPen).size(px(39.)).text_color(t.text_2))
            .child(div().text_size(px(17.)).font_weight(FontWeight::BOLD).text_color(t.text).child(m.intro_title))
            .child(
                StyledText::new(intro)
                    .with_highlights([(bold, HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() })]),
            )
            .child(ui::tips(
                [
                    (IconName::Zap, m.tip_faster.into()),
                    (IconName::Search, m.tip_formulas.into()),
                    (IconName::Folder, m.tip_course.into()),
                    (IconName::MessageCircle, m.tip_auto.into()),
                ],
                &t,
            ))
            .child(
                h_flex()
                    .id("digest-make")
                    .gap(px(4.))
                    .px(px(16.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(t.accent)
                    .text_color(t.accent_contrast)
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Icon::new(IconName::NotebookPen).size(px(15.)))
                    .child(m.make)
                    .tooltip(ui::tip(self.start_title()))
                    .map(|b| {
                        if enabled {
                            b.cursor_pointer()
                                .hover(move |s| s.bg(accent_strong))
                                .on_click(cx.listener(|this, _, window, cx| this.start(false, window, cx)))
                        } else {
                            b.opacity(0.5).hover(move |s| s.bg(accent))
                        }
                    }),
            )
            .child(div().text_size(px(12.)).text_color(t.muted).child(self.chosen().map_or_else(|| self.start_title(), |llm| (m.made_with)(&llm))))
            .into_any_element()
    }

    /// `.digest-entry`: a slide's card — its chip and title, the failure, its markdown.
    fn render_entry(&self, entry: &DigestSlide, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        let title = if entry.title.trim().is_empty() {
            div().text_color(t.muted).child(m.untitled)
        } else {
            div().text_color(t.text).child(entry.title.clone())
        };
        v_flex()
            .id(SharedString::from(format!("digest-entry-{}", entry.slide)))
            .flex_none()
            .pt(px(10.))
            .px(px(14.))
            .pb(px(12.))
            .rounded(px(10.))
            .border_1()
            .when(entry.failed, |e| e.border_dashed())
            .border_color(if focused { t.accent } else { t.border })
            .when(focused, |e| e.shadow(ring(&t)))
            .bg(t.surface)
            .child(
                h_flex()
                    .gap(px(8.))
                    .mb(px(6.))
                    .child(self.slide_chip(entry.slide, 12., cx))
                    .child(title.min_w_0().flex_1().text_size(px(14.)).font_weight(FontWeight::BOLD).line_height(px(19.6))),
            )
            .when(entry.failed, |e| e.child(ui::msg_error(Some(IconName::TriangleAlert), m.slide_failed, &t).mb(px(8.))))
            .when_some(self.views.get(&entry.slide).filter(|(text, _)| !text.is_empty()), |e, (_, view)| {
                e.child(div().text_size(px(14.)).child(markdown::render(view, &self.extensions)))
            })
            .into_any_element()
    }

    /// `.digest-missing`: a slide with no entry, dashed.
    fn render_missing(&self, slide: u32, text: String, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        h_flex()
            .id(SharedString::from(format!("digest-missing-{slide}")))
            .flex_none()
            .gap(px(8.))
            .px(px(12.))
            .py(px(7.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(if focused { t.accent } else { t.border })
            .text_size(px(12.))
            .text_color(t.muted)
            .child(self.slide_chip(slide, 11., cx))
            .child(text)
            .into_any_element()
    }

    /// The lecture summary: the note that it is older than the slides, its text.
    fn render_summary(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> Div {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        v_flex()
            .gap(px(6.))
            .when(v.summary_outdated, |s| s.child(ui::msg_note(Some(IconName::TriangleAlert), m.outdated, &t)))
            .map(|s| match (&info.summary, self.views.get(&SUMMARY)) {
                (Some(_), Some((_, view))) => s.child(div().text_size(px(14.)).child(markdown::render(view, &self.extensions))),
                _ => s.child(div().text_size(px(13.)).text_color(t.muted).child(m.no_summary)),
            })
    }

    /// 현재 슬라이드: the focused slide's entry, ‹ p.N-1 · p.N / total · p.N+1 ›, and the summary folded under them.
    fn render_current(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> AnyElement {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        let focused = self.focused;
        let entry = info.slides.iter().find(|s| s.slide == focused);
        let body = match entry {
            Some(entry) => self.render_entry(entry, false, cx),
            None => {
                let text = if v.running { (m.still_running)(v.done, v.total) } else { m.not_yet.to_string() };
                self.render_missing(focused, text, false, cx)
            }
        };
        let prev = focused.saturating_sub(1).max(1);
        let next = (focused + 1).min(v.total.max(1));
        let (has_prev, has_next) = (focused > 1, focused < v.total);
        let nav = h_flex()
            .flex_none()
            .gap(px(8.))
            .justify_between()
            .child(
                ui::small_button("digest-prev", Some(IconName::ChevronLeft), Some(format!("p.{prev}").into()), Tone::Plain, has_prev, &t)
                    .when(has_prev, |b| b.on_click(cx.listener(move |_, _, _, cx| cx.emit(DigestEvent::GoTo(prev))))),
            )
            .child(div().text_size(px(12.)).text_color(t.muted).child(format!("p.{focused} / {}", v.total)))
            .child(
                ui::small_button("digest-next", None, Some(format!("p.{next}").into()), Tone::Plain, has_next, &t)
                    .child(Icon::new(IconName::ChevronRight).size(px(14.)))
                    .when(has_next, |b| b.on_click(cx.listener(move |_, _, _, cx| cx.emit(DigestEvent::GoTo(next))))),
            );
        v_flex()
            .gap(px(10.))
            .child(body)
            .child(nav)
            .when(info.summary.is_some(), |col| {
                let open = self.summary_open;
                let hover = t.text;
                col.child(
                    v_flex()
                        .flex_none()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_2)
                        .child(
                            h_flex()
                                .id("digest-summary-toggle")
                                .gap(px(5.))
                                .px(px(12.))
                                .py(px(8.))
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .cursor_pointer()
                                .when(open, |h| h.border_b_1().border_color(t.border))
                                .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).text_color(t.text_2))
                                .child(Icon::new(IconName::BookOpen).size(px(15.)))
                                .child((m.whole_summary)(v.summary_outdated))
                                .hover(move |s| s.text_color(hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.summary_open = !this.summary_open;
                                    cx.notify();
                                })),
                        )
                        .when(open, |s| s.child(div().pt(px(8.)).px(px(14.)).pb(px(12.)).child(self.render_summary(info, v, cx)))),
                )
            })
            .into_any_element()
    }

    /// 전체: the summary, then every slide (row n of the list is slide n, for scrolling to it).
    fn render_all(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = &es_i18n::msg().digest;
        let t = tokens(cx);
        let user_border = ui::extra(cx).user_border;
        let summary = if info.summary.is_some() {
            v_flex()
                .flex_none()
                .pt(px(10.))
                .px(px(14.))
                .pb(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(user_border)
                .bg(t.accent_soft)
                .child(
                    h_flex()
                        .gap(px(5.))
                        .mb(px(6.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.text)
                        .child(Icon::new(IconName::BookOpen).size(px(16.)))
                        .child(m.summary),
                )
                .child(self.render_summary(info, v, cx))
                .into_any_element()
        } else if v.complete {
            div()
                .flex_none()
                .px(px(12.))
                .py(px(7.))
                .rounded(px(10.))
                .border_1()
                .border_dashed()
                .border_color(t.border)
                .text_size(px(12.))
                .text_color(t.muted)
                .child(m.no_summary)
                .into_any_element()
        } else {
            // Row 0 stays (row n is slide n), taking back the gap after it.
            div().mb(px(-10.)).into_any_element()
        };
        let mut rows = vec![summary];
        let by_slide: HashMap<u32, &DigestSlide> = info.slides.iter().map(|s| (s.slide, s)).collect();
        for n in 1..=v.total {
            let focused = n == self.focused;
            rows.push(match by_slide.get(&n) {
                Some(entry) => self.render_entry(entry, focused, cx),
                None => {
                    let text = if v.running { m.waiting } else { m.not_digested };
                    self.render_missing(n, text.to_string(), focused, cx)
                }
            });
        }
        rows
    }
}

/// var(--ring): the glow around the focused entry.
fn ring(t: &Tokens) -> Vec<BoxShadow> {
    vec![BoxShadow { color: t.accent.opacity(0.3), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(3.), inset: false }]
}

/// "Claude Code · sonnet · 추론 높음" (the model and the effort left out when they are the defaults '').
pub fn llm_label(providers: &[ProviderInfo], provider: &str, model: &str, effort: &str) -> String {
    let m = &es_i18n::msg().llm;
    let mut parts = vec![provider_label(providers, provider)];
    if !model.is_empty() {
        parts.push(model.to_string());
    }
    if !effort.is_empty() {
        parts.push((m.reasoning)(&effort_name(providers, provider, effort, m.effort_name)));
    }
    parts.join(" · ")
}

fn continue_text(label: ContinueLabel) -> &'static str {
    let m = &es_i18n::msg().digest;
    match label {
        ContinueLabel::Continue => m.continue_,
        ContinueLabel::RetryFailed => m.retry_failed,
        ContinueLabel::RedoSummary => m.redo_summary,
        ContinueLabel::MakeSummary => m.make_summary,
    }
}

/// The web's DigestLabelIcon for the continue button.
fn continue_icon(label: ContinueLabel) -> IconName {
    match label {
        ContinueLabel::Continue => IconName::Play,
        ContinueLabel::RetryFailed => IconName::RefreshCw,
        ContinueLabel::RedoSummary | ContinueLabel::MakeSummary => IconName::BookOpen,
    }
}

/// The web's DigestLabelIcon for the status line (none before a digest).
fn status_icon(label: StatusLabel) -> Option<IconName> {
    match label {
        StatusLabel::Running => Some(IconName::Hourglass),
        StatusLabel::Aborted => Some(IconName::Pause),
        StatusLabel::Error => Some(IconName::TriangleAlert),
        StatusLabel::None => None,
        _ => Some(IconName::Check),
    }
}

fn status_text(label: StatusLabel) -> String {
    let m = &es_i18n::msg().digest;
    match label {
        StatusLabel::Running => m.status_running.into(),
        StatusLabel::Failed(n) => (m.status_failed)(n),
        StatusLabel::Partial => m.status_partial.into(),
        StatusLabel::SummaryOutdated(n) => (m.status_summary_outdated)(n),
        StatusLabel::NoSummary(n) => (m.status_no_summary)(n),
        StatusLabel::Complete(n) => (m.status_complete)(n),
        StatusLabel::Aborted => m.status_aborted.into(),
        StatusLabel::Error => m.status_error.into(),
        StatusLabel::None => m.status_none.into(),
    }
}

impl Render for DigestPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (m, t) = (&es_i18n::msg().digest, tokens(cx));
        let info = self.info.clone();
        let view = self.view();
        let mut panel = v_flex().size_full().bg(t.surface).child(self.render_toolbar(cx));
        if let (Some(info), Some(v)) = (&info, &view)
            && (v.has_any || v.running)
        {
            panel = panel.child(self.render_status(info, v, cx));
        }
        let mut rows: Vec<AnyElement> = match (&info, &view) {
            (None, _) | (_, None) => vec![match &self.error {
                Some(error) => ui::inline_error((m.load_failed)(error), &t).into_any_element(),
                None => ui::quiet(es_i18n::msg().main.loading, &t).into_any_element(),
            }],
            (Some(_), Some(v)) if !v.has_any && !v.running => vec![self.render_intro(v, cx)],
            (Some(info), Some(v)) if !self.all => vec![self.render_current(info, v, cx)],
            (Some(info), Some(v)) => self.render_all(info, v, cx),
        };
        if let (Some(_), Some(error)) = (&info, &self.error) {
            // Above the content, in the scroll (the web's .digest-scroll > .inline-error); row n stays slide n.
            let first = std::mem::replace(&mut rows[0], div().into_any_element());
            rows[0] = v_flex().gap(px(10.)).child(ui::inline_error((m.refresh_failed)(error), &t)).child(first).into_any_element();
        }
        if let Some(slide) = self.scroll_to.take() {
            if self.all && rows.len() > slide as usize {
                self.scroll.scroll_to_item(slide as usize);
            } else if self.all {
                self.scroll_to = Some(slide);
            }
        }
        panel.child(
            v_flex()
                .id("digest-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .p(px(12.))
                .gap(px(10.))
                .children(rows),
        )
    }
}
