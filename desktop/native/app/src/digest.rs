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
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariant, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::text::{MarkdownExtensions, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::markdown;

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

    fn slide_chip(&self, slide: u32, cx: &mut Context<Self>) -> Button {
        Button::new(SharedString::from(format!("digest-chip-{slide}")))
            .outline()
            .xsmall()
            .label(format!("p.{slide}"))
            .tooltip(es_i18n::msg().digest.go_to_slide)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DigestEvent::GoTo(slide))))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().digest;
        h_flex()
            .flex_none()
            .gap_2()
            .px_3()
            .py_2()
            .child(
                ButtonGroup::new("digest-mode")
                    .outline()
                    .xsmall()
                    .child(Button::new("digest-current").label(m.mode_current).selected(!self.all))
                    .child(Button::new("digest-all").label(m.mode_all).selected(self.all))
                    .on_click(cx.listener(|this, picked: &Vec<usize>, _, cx| {
                        if let Some(&ix) = picked.first() {
                            this.set_all(ix == 1, cx);
                        }
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("digest-refresh")
                    .ghost()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .tooltip(m.refresh)
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
    }

    fn render_status(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> impl IntoElement {
        let (m, theme) = (&es_i18n::msg().digest, cx.theme().clone());
        let start_disabled = self.choice.is_none() || self.pending;
        let start_title = self.start_title();
        let made_with = info.provider.as_ref().map(|p| {
            let llm = llm_label(&self.providers, p, info.model.as_deref().unwrap_or_default(), info.effort.as_deref().unwrap_or_default());
            match info.updated_at.as_deref().map(es_i18n::format_time).filter(|t| !t.is_empty()) {
                Some(time) => format!("{llm} · {time}"),
                None => llm,
            }
        });
        let buttons = if v.running {
            h_flex().child(
                Button::new("digest-stop")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Square)
                    .label(m.stop)
                    .text_color(theme.danger)
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, window, cx| this.abort(window, cx))),
            )
        } else {
            h_flex()
                .gap_1()
                .when_some(continue_label(info, v), |row, label| {
                    row.child(
                        Button::new("digest-continue")
                            .ghost()
                            .xsmall()
                            .label(continue_text(label))
                            .text_color(theme.primary)
                            .tooltip(start_title.clone())
                            .disabled(start_disabled)
                            .on_click(cx.listener(|this, _, window, cx| this.start(false, window, cx))),
                    )
                })
                .child(
                    Button::new("digest-redo")
                        .ghost()
                        .xsmall()
                        .label(m.redo)
                        .tooltip(start_title.clone())
                        .disabled(start_disabled)
                        .on_click(cx.listener(|this, _, window, cx| this.start(true, window, cx))),
                )
        };
        let note = digest_note(info, v);
        let path = info.markdown_path.clone();
        v_flex()
            .flex_none()
            .mx_3()
            .mb_2()
            .p_2()
            .gap_1p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .text_sm()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(status_text(status_label(info, v))))
                    .when_some(made_with, |row, text| row.child(div().text_xs().text_color(theme.muted_foreground).child(text)))
                    .when_some(info.usage, |row, usage| {
                        let tokens = (es_i18n::msg().format.tokens)(usage.total());
                        row.child(div().text_xs().text_color(theme.muted_foreground).child((m.tokens)(&tokens)))
                    })
                    .child(div().flex_1())
                    .child(buttons),
            )
            .when(!v.complete, |block| {
                let percent = if v.total > 0 { v.done as f32 * 100. / v.total as f32 } else { 0. };
                block.child(
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Progress::new("digest-progress").value(percent)))
                        .child(div().text_xs().text_color(theme.muted_foreground).child(format!("{} / {}", v.done, v.total))),
                )
            })
            .when_some(note, |block, (message, hint)| {
                let color = if info.status == "error" { theme.danger } else { theme.warning };
                block.child(
                    v_flex()
                        .gap_0p5()
                        .text_xs()
                        .child(
                            h_flex()
                                .gap_1()
                                .items_start()
                                .text_color(color)
                                .child(Icon::new(IconName::TriangleAlert).xsmall().flex_none().mt_0p5())
                                .child(div().flex_1().min_w_0().child(message)),
                        )
                        .when_some(hint, |note, hint| {
                            note.child(div().pl_4().text_color(theme.muted_foreground).child(match hint {
                                NoteHint::Outdated => m.hint_outdated,
                                NoteHint::Missing => m.hint_missing,
                            }))
                        }),
                )
            })
            .child(
                h_flex()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::FileText).xsmall())
                    .child("DIGEST.md")
                    .when(!path.is_empty(), |row| {
                        row.child(
                            div()
                                .id("digest-path")
                                .min_w_0()
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme.foreground))
                                .tooltip(|window, cx| Tooltip::new(es_i18n::msg().digest.copy_path).build(window, cx))
                                .child(path.clone())
                                .on_click(move |_, window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                    window.push_notification(Notification::success(es_i18n::msg().digest.path_copied), cx);
                                }),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_start()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::Zap).xsmall().flex_none().mt_0p5())
                    .child(div().flex_1().min_w_0().child(m.hint)),
            )
    }

    fn render_intro(&self, v: &DigestView, cx: &mut Context<Self>) -> AnyElement {
        let (m, theme) = (&es_i18n::msg().digest, cx.theme().clone());
        let count = (m.slides)(v.total);
        let intro = format!("{}{count}{}", m.intro.0, m.intro.1);
        let bold = m.intro.0.len()..m.intro.0.len() + count.len();
        let tip = |icon: IconName, text: &'static str| {
            h_flex()
                .gap_2()
                .items_start()
                .child(Icon::new(icon).small().flex_none().text_color(theme.muted_foreground).mt_0p5())
                .child(div().flex_1().min_w_0().child(text))
        };
        v_flex()
            .p_6()
            .gap_3()
            .items_center()
            .text_sm()
            .child(Icon::new(IconName::NotebookPen).size(px(36.)).text_color(theme.muted_foreground))
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(m.intro_title))
            .child(
                StyledText::new(intro)
                    .with_highlights([(bold, HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() })]),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(tip(IconName::Zap, m.tip_faster))
                    .child(tip(IconName::Search, m.tip_formulas))
                    .child(tip(IconName::Folder, m.tip_course))
                    .child(tip(IconName::MessageCircle, m.tip_auto)),
            )
            .child(
                Button::new("digest-make")
                    .primary()
                    .icon(IconName::NotebookPen)
                    .label(m.make)
                    .tooltip(self.start_title())
                    .disabled(self.choice.is_none() || self.pending)
                    .on_click(cx.listener(|this, _, window, cx| this.start(false, window, cx))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.chosen().map_or_else(|| self.start_title(), |llm| (m.made_with)(&llm))),
            )
            .into_any_element()
    }

    fn render_entry(&self, entry: &DigestSlide, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let (m, theme) = (&es_i18n::msg().digest, cx.theme().clone());
        let title = if entry.title.trim().is_empty() {
            div().text_color(theme.muted_foreground).child(m.untitled)
        } else {
            div().font_weight(FontWeight::SEMIBOLD).child(entry.title.clone())
        };
        v_flex()
            .id(SharedString::from(format!("digest-entry-{}", entry.slide)))
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(if focused { theme.ring } else { theme.border })
            .child(h_flex().gap_2().text_sm().child(self.slide_chip(entry.slide, cx)).child(title.min_w_0().flex_1()))
            .when(entry.failed, |e| {
                e.child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.danger)
                        .child(Icon::new(IconName::TriangleAlert).xsmall())
                        .child(m.slide_failed),
                )
            })
            .when_some(self.views.get(&entry.slide).filter(|(text, _)| !text.is_empty()), |e, (_, view)| {
                e.child(div().text_sm().child(markdown::render(view, &self.extensions)))
            })
            .into_any_element()
    }

    fn render_missing(&self, slide: u32, text: String, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        h_flex()
            .id(SharedString::from(format!("digest-missing-{slide}")))
            .gap_2()
            .p_2()
            .rounded(theme.radius)
            .border_1()
            .border_dashed()
            .border_color(if focused { theme.ring } else { theme.border })
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(self.slide_chip(slide, cx))
            .child(text)
            .into_any_element()
    }

    /// The lecture summary: its heading, the note that it is older than the slides, its text.
    fn render_summary(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> Div {
        let (m, theme) = (&es_i18n::msg().digest, cx.theme().clone());
        v_flex()
            .gap_2()
            .when(v.summary_outdated, |s| {
                s.child(
                    h_flex()
                        .gap_1()
                        .items_start()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(IconName::TriangleAlert).xsmall().flex_none().mt_0p5())
                        .child(div().flex_1().min_w_0().child(m.outdated)),
                )
            })
            .map(|s| match (&info.summary, self.views.get(&SUMMARY)) {
                (Some(_), Some((_, view))) => s.child(div().text_sm().child(markdown::render(view, &self.extensions))),
                _ => s.child(div().text_sm().text_color(theme.muted_foreground).child(m.no_summary)),
            })
    }

    fn render_current(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> AnyElement {
        let (m, theme) = (&es_i18n::msg().digest, cx.theme().clone());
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
        v_flex()
            .gap_3()
            .child(body)
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        Button::new("digest-prev")
                            .ghost()
                            .xsmall()
                            .icon(IconName::ChevronLeft)
                            .label(format!("p.{prev}"))
                            .disabled(focused <= 1)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DigestEvent::GoTo(prev)))),
                    )
                    .child(format!("p.{focused} / {}", v.total))
                    .child(
                        Button::new("digest-next")
                            .ghost()
                            .xsmall()
                            .label(format!("p.{next}"))
                            .icon(IconName::ChevronRight)
                            .disabled(focused >= v.total)
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DigestEvent::GoTo(next)))),
                    ),
            )
            .when(info.summary.is_some(), |col| {
                let open = self.summary_open;
                col.child(
                    v_flex()
                        .gap_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .id("digest-summary-toggle")
                                .gap_1()
                                .text_sm()
                                .cursor_pointer()
                                .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
                                .child(Icon::new(IconName::BookOpen).xsmall())
                                .child((m.whole_summary)(v.summary_outdated))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.summary_open = !this.summary_open;
                                    cx.notify();
                                })),
                        )
                        .when(open, |s| s.child(self.render_summary(info, v, cx))),
                )
            })
            .into_any_element()
    }

    /// 전체: the summary, then every slide (row n of the list is slide n, for scrolling to it).
    fn render_all(&self, info: &DigestInfo, v: &DigestView, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = &es_i18n::msg().digest;
        let theme = cx.theme().clone();
        let mut rows = vec![
            v_flex()
                .gap_2()
                .pb_2()
                .border_b_1()
                .border_color(theme.border)
                .child(h_flex().gap_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(Icon::new(IconName::BookOpen).xsmall()).child(m.summary))
                .child(self.render_summary(info, v, cx))
                .into_any_element(),
        ];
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
        let (m, theme) = (&es_i18n::msg().digest, cx.theme().clone());
        let info = self.info.clone();
        let view = self.view();
        let mut panel = v_flex().size_full().child(self.render_toolbar(cx));
        if let (Some(info), Some(v)) = (&info, &view)
            && (v.has_any || v.running)
        {
            panel = panel.child(self.render_status(info, v, cx));
        }
        if let (Some(_), Some(error)) = (&info, &self.error) {
            panel = panel.child(
                h_flex()
                    .flex_none()
                    .mx_3()
                    .mb_2()
                    .gap_1()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(Icon::new(IconName::TriangleAlert).xsmall())
                    .child((m.refresh_failed)(error)),
            );
        }
        let rows: Vec<AnyElement> = match (&info, &view) {
            (None, _) | (_, None) => vec![match &self.error {
                Some(error) => h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(Icon::new(IconName::TriangleAlert).small())
                    .child((m.load_failed)(error))
                    .into_any_element(),
                None => div().text_sm().text_color(theme.muted_foreground).child(es_i18n::msg().main.loading).into_any_element(),
            }],
            (Some(_), Some(v)) if !v.has_any && !v.running => vec![self.render_intro(v, cx)],
            (Some(info), Some(v)) if !self.all => vec![self.render_current(info, v, cx)],
            (Some(info), Some(v)) => self.render_all(info, v, cx),
        };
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
                .px_3()
                .pb_4()
                .gap_2()
                .children(rows),
        )
    }
}
