//! The 메모 tab of the side panel (DESIGN §25): every memo of the lecture from the annotation summary (no slide is
//! loaded for it), searched over text and tags (es_core::memo_list), filtered by a tag or to the focused slide. A row
//! opens the memo on its slide; its 🗑 deletes it (after a question when it holds text).

use es_api::{ApiError, Client, MemoSummary, RemovedSlide};
use es_core::memo_list::{MemoListFilter, filter_memos, memo_lines, memo_tag_counts};
use es_core::versions::{RemovedText, removed_rows};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::annotations::Annotations;
use crate::layer::annot_color;
use crate::notes::ui::{self, Tone};
use crate::palette::tokens;

pub enum MemoListEvent {
    /// Show the memo on its slide, selected and unfolded.
    Open { slide: u32, id: String },
    GoTo(u32),
}

pub struct MemoList {
    annotations: Entity<Annotations>,
    search: Entity<InputState>,
    tag: Option<String>,
    current_only: bool,
    focused: u32,
    /// 빠진 슬라이드: the archive with 필기 on it (loaded once: the tab is made again for a new deck), and unfolded.
    removed: Option<Result<Vec<RemovedSlide>, String>>,
    removed_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MemoListEvent> for MemoList {}

impl MemoList {
    pub fn new(annotations: Entity<Annotations>, focused: u32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(es_i18n::msg().memos.search));
        let subscriptions = vec![
            cx.observe(&annotations, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let (client, doc_id) = {
            let a = annotations.read(cx);
            (a.client(), a.doc_id.clone())
        };
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.removed_slides(&doc_id) }).await;
            let _ = this.update(cx, |this, cx| {
                this.removed = Some(match result {
                    Ok(slides) => Ok(slides.into_iter().filter(|s| !s.items.is_empty()).collect()),
                    // A server without the archive has nothing to show.
                    Err(ApiError::Status { status: 404, .. }) => Ok(Vec::new()),
                    Err(e) => Err(e.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
        MemoList { annotations, search, tag: None, current_only: false, focused, removed: None, removed_open: false, _subscriptions: subscriptions }
    }

    /// Folds 빠진 슬라이드 open or shut.
    pub fn toggle_removed(&mut self, cx: &mut Context<Self>) {
        self.removed_open = !self.removed_open;
        cx.notify();
    }

    /// The archive's slides with 필기, once loaded.
    pub fn removed(&self) -> Option<&[RemovedSlide]> {
        self.removed.as_ref()?.as_ref().ok().map(Vec::as_slice)
    }

    /// 빠진 슬라이드 under the list (`.removed-slides`): a fold with the count of rows, each slide's old thumbnail and
    /// "예전 p.N", and a row per item (read-only).
    fn removed_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let m = &es_i18n::msg().memos;
        let slides = match self.removed.as_ref()? {
            Err(e) => return Some(ui::inline_error((m.removed_load_failed)(e), &t).into_any_element()),
            Ok(slides) if slides.is_empty() => return None,
            Ok(slides) => slides,
        };
        let count: usize = slides.iter().map(|s| removed_rows(&s.items).len()).sum();
        let open = self.removed_open;
        let client = self.annotations.read(cx).client();
        let doc_id = self.annotations.read(cx).doc_id.clone();
        let hover = t.surface_2;
        let head = h_flex()
            .id("removed-head")
            .gap(px(5.))
            .px(px(12.))
            .py(px(8.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.text_2)
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hover))
            .tooltip(ui::tip(m.removed_title))
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).opacity(0.7))
            .child(m.removed_heading)
            .child(div().font_weight(FontWeight::MEDIUM).opacity(0.8).child(count.to_string()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_removed(cx)));
        let body = open.then(|| {
            v_flex().children(slides.iter().map(|s| {
                let rows = removed_rows(&s.items);
                v_flex()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t.border)
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .when(s.thumb, |h| {
                                h.child(
                                    div()
                                        .flex_none()
                                        .w(px(96.))
                                        .h(px(54.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(t.border)
                                        .overflow_hidden()
                                        .bg(t.surface)
                                        .child(img(client.url(&Client::removed_thumb_path(&doc_id, s.rev, s.slide))).size_full().object_fit(ObjectFit::Contain)),
                                )
                            })
                            .child(
                                div()
                                    .px(px(7.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(t.border)
                                    .bg(t.surface_2)
                                    .text_color(t.accent)
                                    .text_size(px(11.))
                                    .line_height(px(17.6))
                                    .font_weight(FontWeight::BOLD)
                                    .child((m.old_page)(s.slide)),
                            ),
                    )
                    .child(v_flex().gap(px(4.)).children(rows.into_iter().map(|row| {
                        let color = match row.text {
                            RemovedText::Ink(_) => crate::layer::ink_color(row.color),
                            _ => crate::layer::annot_color(row.color),
                        };
                        let text = match row.text {
                            RemovedText::Text(t) => t.to_string(),
                            RemovedText::Kind(name) => (m.kind)(name).to_string(),
                            RemovedText::Ink(n) => (m.ink_strokes)(n),
                        };
                        h_flex()
                            .items_stretch()
                            .gap(px(8.))
                            .text_size(px(13.))
                            .child(div().flex_none().w(px(4.)).rounded_r(px(3.)).bg(color))
                            .child(div().min_w_0().truncate().child(text))
                    })))
            }))
        });
        Some(v_flex().flex_none().rounded(px(10.)).border_1().border_color(t.border).bg(t.surface).overflow_hidden().child(head).children(body).into_any_element())
    }

    pub fn set_focused(&mut self, slide: u32, cx: &mut Context<Self>) {
        if self.focused != slide {
            self.focused = slide;
            if self.current_only {
                cx.notify();
            }
        }
    }

    /// The memos the tab lists now, with the filter in place.
    pub fn shown(&self, cx: &App) -> Vec<MemoSummary> {
        let Some(summary) = &self.annotations.read(cx).summary else { return Vec::new() };
        let filter = MemoListFilter { query: self.search.read(cx).value().to_string(), tag: self.tag.clone(), slide: self.current_only.then_some(self.focused) };
        filter_memos(&summary.memos, &filter).into_iter().cloned().collect()
    }

    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_value(query.to_string(), window, cx));
        cx.notify();
    }

    fn remove(&mut self, memo: MemoSummary, window: &mut Window, cx: &mut Context<Self>) {
        let annotations = self.annotations.clone();
        if memo.text.trim().is_empty() {
            annotations.update(cx, |a, cx| a.remove_memo(memo.slide, memo.id, cx));
            return;
        }
        let m = &es_i18n::msg().memos;
        let first = memo_lines(&memo.text).map(|(first, _)| first.to_string()).unwrap_or_default();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (annotations, memo) = (annotations.clone(), memo.clone());
            alert
                .title(m.delete_title)
                .description(first.clone())
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(es_i18n::msg().annot.delete)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let memo = memo.clone();
                    annotations.update(cx, |a, cx| a.remove_memo(memo.slide, memo.id, cx));
                    true
                })
        });
    }

    /// `.memo-row`: the memo's color bar, p.N, when, 튜터 숨김, its first two lines and its tags; the 🗑 under the pointer.
    fn row(&self, memo: &MemoSummary, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let m = &es_i18n::msg().memos;
        let (first, second) = memo_lines(&memo.text).map_or((m.blank.to_string(), None), |(a, b)| (a.to_string(), b.map(str::to_string)));
        let (slide, id) = (memo.slide, memo.id.clone());
        let removed = memo.clone();
        let (hover, hover_border) = (t.surface_2, t.border_strong);
        h_flex()
            .id(SharedString::from(format!("memo-row-{}", memo.id)))
            .group("memo-row")
            .flex_none()
            .items_stretch()
            .gap(px(8.))
            .pt(px(8.))
            .pr(px(8.))
            .pb(px(8.))
            .border_b_1()
            .border_color(t.border)
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hover))
            .tooltip(ui::tip(m.open_title))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(MemoListEvent::Open { slide, id: id.clone() })))
            .child(div().flex_none().w(px(4.)).rounded_r(px(3.)).bg(annot_color(memo.color)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                ui::slide_chip(SharedString::from(format!("memo-go-{}", memo.id)), format!("p.{slide}"), 11., &t)
                                    .tooltip(ui::tip((m.go_to_slide)(slide)))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(MemoListEvent::GoTo(slide));
                                    })),
                            )
                            .child(div().text_size(px(12.)).text_color(t.muted).child(es_i18n::format_time(&memo.updated_at)))
                            .when(!memo.tutor, |r| r.child(Icon::new(IconName::EyeOff).size(px(14.)).text_color(t.muted))),
                    )
                    .child(div().text_size(px(13.)).text_color(t.text).truncate().child(first))
                    .when_some(second, |c, s| c.child(div().text_size(px(12.)).text_color(t.muted).truncate().child(s)))
                    .when(!memo.tags.is_empty(), |c| {
                        c.child(h_flex().flex_wrap().gap(px(4.)).children(memo.tags.iter().map(|tag| {
                            div()
                                .px(px(6.))
                                .rounded_full()
                                .bg(t.accent_soft)
                                .text_color(t.accent)
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .whitespace_nowrap()
                                .child(format!("#{tag}"))
                        })))
                    }),
            )
            .child(
                div().flex_none().invisible().group_hover("memo-row", |s| s.visible()).child(
                    h_flex()
                        .id(SharedString::from(format!("memo-del-{}", memo.id)))
                        .size(px(26.))
                        .justify_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface)
                        .text_color(t.text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover).border_color(hover_border))
                        .child(Icon::new(IconName::Delete).size(px(14.)))
                        .tooltip(ui::tip(m.delete))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.remove(removed.clone(), window, cx);
                        })),
                ),
            )
            .into_any_element()
    }
}

impl Render for MemoList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let m = &es_i18n::msg().memos;
        let (summary, error) = {
            let a = self.annotations.read(cx);
            (a.summary.clone(), a.summary_error.clone())
        };
        let tags = summary.as_ref().map(|s| memo_tag_counts(&s.memos)).unwrap_or_default();
        let shown = self.shown(cx);
        let filtering = !self.search.read(cx).value().trim().is_empty() || self.tag.is_some() || self.current_only;
        let toolbar = ui::toolbar(&t)
            .child(div().flex_1().min_w(px(120.)).child(Input::new(&self.search).small().cleanable(true)))
            .child(
                div().text_size(px(13.)).child(Checkbox::new("memos-current").small().label(m.current_only).checked(self.current_only).on_click(cx.listener(
                    |this, checked: &bool, _, cx| {
                        this.current_only = *checked;
                        cx.notify();
                    },
                ))),
            )
            .child(
                ui::small_button("memos-refresh", Some(IconName::RefreshCw), None, Tone::Plain, true, &t)
                    .tooltip(ui::tip(m.refresh))
                    .on_click(cx.listener(|this, _, _, cx| this.annotations.update(cx, |a, cx| a.load_summary(cx)))),
            );
        let tag_bar = (!tags.is_empty()).then(|| {
            h_flex().flex_none().flex_wrap().gap(px(6.)).px(px(12.)).py(px(8.)).border_b_1().border_color(t.border).children(tags.into_iter().map(|tag| {
                let on = self.tag.as_deref() == Some(tag.tag.as_str());
                let name = tag.tag.clone();
                let (fg, border, bg) = if on { (t.accent, t.accent, t.accent_soft) } else { (t.text_2, t.border, t.surface_2) };
                h_flex()
                    .id(SharedString::from(format!("memo-tag-{}", tag.tag)))
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(1.))
                    .rounded_full()
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .text_color(fg)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(format!("#{}", tag.tag))
                    .child(div().font_weight(FontWeight::MEDIUM).opacity(0.8).child(tag.count.to_string()))
                    .tooltip(ui::tip(if on { m.clear_tag.to_string() } else { (m.only_tag)(&tag.tag) }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tag = if this.tag.as_deref() == Some(name.as_str()) { None } else { Some(name.clone()) };
                        cx.notify();
                    }))
            }))
        });
        let body: Vec<AnyElement> = match (&summary, error) {
            (None, Some(e)) => vec![ui::inline_error((m.load_failed)(&e), &t).into_any_element()],
            (None, None) => vec![ui::quiet(es_i18n::msg().main.loading, &t).into_any_element()],
            (Some(s), _) if s.memos.is_empty() => vec![ui::empty(IconName::StickyNote, m.empty, Some(m.empty_hint.into()), &t).into_any_element()],
            (Some(_), _) if shown.is_empty() => vec![ui::quiet(if filtering { m.no_match } else { m.none }, &t).into_any_element()],
            (Some(_), _) => shown.iter().map(|memo| self.row(memo, cx)).collect(),
        };
        let removed = self.removed_section(cx);
        v_flex()
            .size_full()
            .bg(t.surface)
            .child(toolbar)
            .children(tag_bar)
            .child(v_flex().id("memo-scroll").flex_1().min_h_0().overflow_y_scroll().p(px(12.)).gap(px(14.)).children(body).children(removed))
    }
}
