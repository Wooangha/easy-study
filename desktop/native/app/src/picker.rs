//! The top bar's lecture picker (DESIGN §13; web/src/components/LecturePicker.tsx): a button with the open lecture —
//! its course, its place there and its title — between ‹ › to the course's previous / next lecture, opening a panel
//! with a search field (⌘K / Ctrl+K from anywhere), the lectures opened last on this device, and the courses in library
//! order (the open lecture's course unfolded, the others folded) with 미분류 last. Each row: the title (the search's
//! matches marked), where it was left on this device or its slide count. ↑↓ move, → / ← unfold / fold a course, Enter
//! opens, Esc closes. The model and the search are es_core::picker.

use std::collections::HashSet;

use es_api::DocMeta;
use es_core::picker::{PickerModel, highlight_parts, push_recent, recent_lectures, title_has_number};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::organize::Act;
use crate::workspace::{Screen, Shelf, Workspace};

actions!(picker, [TogglePicker, PickerUp, PickerDown, PickerEnter, PickerEscape, PickerUnfold, PickerFold]);

/// The keys the panel takes from its search field (later bindings of the same depth win over the field's own).
const IN_FIELD: &str = "LecturePicker > Input";

pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([KeyBinding::new("cmd-k", TogglePicker, None)]);
    // Ctrl+K stays the Mac's "delete to the end of the line" in a text field.
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new("ctrl-k", TogglePicker, None)]);
    cx.bind_keys([
        KeyBinding::new("up", PickerUp, Some(IN_FIELD)),
        KeyBinding::new("down", PickerDown, Some(IN_FIELD)),
        KeyBinding::new("enter", PickerEnter, Some(IN_FIELD)),
        KeyBinding::new("escape", PickerEscape, Some(IN_FIELD)),
        KeyBinding::new("right", PickerUnfold, Some(IN_FIELD)),
        KeyBinding::new("left", PickerFold, Some(IN_FIELD)),
    ]);
}

pub const SHORTCUT: &str = if cfg!(target_os = "macos") { "⌘K" } else { "Ctrl K" };

const UNCATEGORIZED: &str = "__uncategorized__";
const PANEL_WIDTH: f32 = 480.;
const PANEL_HEIGHT: f32 = 560.;
/// Recent lectures shown above the courses.
const RECENT: usize = 3;

/// The open panel.
pub struct PickerPanel {
    pub input: Entity<InputState>,
    /// The row the keys act on.
    pub active: usize,
    /// The unfolded courses (the open lecture's starts unfolded).
    pub unfolded: HashSet<String>,
    /// What had the focus before it opened (closing gives it back: the slides, say).
    before: Option<FocusHandle>,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

/// One row of the panel's list, in the order ↑↓ walk it.
#[derive(Clone, Debug, PartialEq)]
pub enum PickerRow {
    Lecture {
        doc: Box<DocMeta>,
        /// Its course's label, shown after the title (recent lectures, search results).
        tag: Option<String>,
        /// Its place in its course, before the title (lectures under their course).
        number: Option<usize>,
        /// The search's matches in the title, in characters.
        ranges: Option<Vec<(usize, usize)>>,
    },
    Course {
        id: String,
        label: String,
        count: usize,
        open: bool,
    },
}

impl Workspace {
    fn picker_model(&self) -> PickerModel {
        PickerModel::new(self.docs(), self.courses(), &self.lib.layout)
    }

    pub(crate) fn open_doc_id(&self, cx: &App) -> Option<String> {
        match &self.screen {
            Screen::Lecture(viewer) => Some(viewer.read(cx).doc.id.clone()),
            Screen::Library => None,
        }
    }

    pub fn toggle_picker(&mut self, _: &TogglePicker, window: &mut Window, cx: &mut Context<Self>) {
        // Not over a question (a deletion) nor over the chooser.
        if window.has_active_dialog(cx) {
            return;
        }
        if self.picker.is_some() {
            self.close_picker(window, cx);
        } else {
            self.open_picker(window, cx);
        }
    }

    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = es_i18n::msg();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(m.picker.search_placeholder));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if let (InputEvent::Change, Some(panel)) = (event, this.picker.as_mut()) {
                panel.active = 0;
                panel.scroll.scroll_to_item(0);
                cx.notify();
            }
        });
        let model = self.picker_model();
        let own = self.open_doc_id(cx).map(|id| match model.place_of(&id) {
            Some((course, _)) => course.id.clone(),
            None => UNCATEGORIZED.to_string(),
        });
        let unfolded = match own {
            Some(id) => HashSet::from([id]),
            None if model.courses.is_empty() => HashSet::from([UNCATEGORIZED.to_string()]),
            None => HashSet::new(),
        };
        let before = window.focused(cx);
        input.update(cx, |state, cx| state.focus(window, cx));
        self.picker = Some(PickerPanel { input, active: 0, unfolded, before, scroll: ScrollHandle::new(), _subscription: subscription });
        cx.notify();
    }

    /// Closes the panel and gives the focus back to what had it (else to the library).
    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.picker.take() else { return };
        match panel.before {
            Some(before) => window.focus(&before, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn picker_query(&self, cx: &App) -> String {
        self.picker.as_ref().map(|p| p.input.read(cx).value().to_string()).unwrap_or_default()
    }

    /// The panel's rows and how many of them are recent lectures.
    pub fn picker_rows(&self, cx: &App) -> (Vec<PickerRow>, usize) {
        let Some(panel) = &self.picker else { return (Vec::new(), 0) };
        let model = self.picker_model();
        let query = self.picker_query(cx);
        if !query.trim().is_empty() {
            let rows = model
                .search(&query)
                .into_iter()
                .map(|hit| PickerRow::Lecture {
                    doc: Box::new(hit.doc.clone()),
                    tag: hit.course.map(|c| c.label.clone()),
                    number: None,
                    ranges: Some(hit.ranges),
                })
                .collect();
            return (rows, 0);
        }
        let current = self.open_doc_id(cx);
        let recent: Vec<String> = self.ui.get().recent.into_iter().filter(|id| Some(id) != current.as_ref()).collect();
        let mut rows: Vec<PickerRow> = recent_lectures(&recent, self.docs(), RECENT)
            .into_iter()
            .map(|doc| PickerRow::Lecture {
                doc: Box::new(doc.clone()),
                tag: model.place_of(&doc.id).map(|(c, _)| c.label.clone()),
                number: None,
                ranges: None,
            })
            .collect();
        let recent = rows.len();
        let nested = |doc: &DocMeta, number: Option<usize>| PickerRow::Lecture {
            doc: Box::new(doc.clone()),
            tag: None,
            number: number.filter(|_| !title_has_number(&doc.title)),
            ranges: None,
        };
        for course in &model.courses {
            let open = panel.unfolded.contains(&course.id);
            rows.push(PickerRow::Course { id: course.id.clone(), label: course.label.clone(), count: course.lectures.len(), open });
            if open {
                rows.extend(course.lectures.iter().enumerate().map(|(i, d)| nested(d, Some(i + 1))));
            }
        }
        if !model.uncategorized.is_empty() {
            if model.courses.is_empty() {
                rows.extend(model.uncategorized.iter().map(|d| nested(d, None)));
            } else {
                let open = panel.unfolded.contains(UNCATEGORIZED);
                let label = es_i18n::msg().org.uncategorized.to_string();
                rows.push(PickerRow::Course { id: UNCATEGORIZED.into(), label, count: model.uncategorized.len(), open });
                if open {
                    rows.extend(model.uncategorized.iter().map(|d| nested(d, None)));
                }
            }
        }
        (rows, recent)
    }

    /// Opens a lecture from the picker (the one open already: only the panel closes).
    pub fn pick_lecture(&mut self, doc_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_picker(window, cx);
        if self.open_doc_id(cx).as_deref() != Some(doc_id) {
            self.open_lecture(doc_id, window, cx);
        }
    }

    fn toggle_course(&mut self, id: &str, to: Option<bool>, cx: &mut Context<Self>) {
        let Some(panel) = self.picker.as_mut() else { return };
        let open = to.unwrap_or(!panel.unfolded.contains(id));
        if open {
            panel.unfolded.insert(id.to_string());
        } else {
            panel.unfolded.remove(id);
        }
        cx.notify();
    }

    /// A Korean syllable still being composed: its keys belong to the input method.
    fn composing(&self, cx: &App) -> bool {
        self.picker.as_ref().is_some_and(|p| p.input.read(cx).is_composing())
    }

    fn picker_step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.composing(cx) {
            cx.propagate();
            return;
        }
        let (rows, _) = self.picker_rows(cx);
        let Some(panel) = self.picker.as_mut() else { return };
        if rows.is_empty() {
            return;
        }
        let n = rows.len() as isize;
        let current = panel.active.min(rows.len() - 1) as isize;
        panel.active = (current + by).rem_euclid(n) as usize;
        panel.scroll.scroll_to_item(panel.active);
        cx.notify();
    }

    fn picker_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composing(cx) {
            cx.propagate();
            return;
        }
        let (rows, _) = self.picker_rows(cx);
        let Some(panel) = &self.picker else { return };
        match rows.get(panel.active.min(rows.len().saturating_sub(1))) {
            Some(PickerRow::Lecture { doc, .. }) => {
                let id = doc.id.clone();
                self.pick_lecture(&id, window, cx);
            }
            Some(PickerRow::Course { id, .. }) => {
                let id = id.clone();
                self.toggle_course(&id, None, cx);
            }
            None => {}
        }
    }

    /// → / ← on a course row (and no query): unfold / fold it; else the field's cursor moves.
    fn picker_fold(&mut self, open: bool, cx: &mut Context<Self>) {
        let (rows, _) = self.picker_rows(cx);
        let row = self.picker.as_ref().and_then(|p| rows.get(p.active.min(rows.len().saturating_sub(1))));
        match row {
            Some(PickerRow::Course { id, .. }) if !self.composing(cx) && self.picker_query(cx).is_empty() => {
                let id = id.clone();
                self.toggle_course(&id, Some(open), cx);
            }
            _ => cx.propagate(),
        }
    }

    /// Remembers a lecture as opened last (open_lecture).
    pub(crate) fn remember_recent(&mut self, doc_id: &str) {
        let server = self.ui.server();
        server.recent = push_recent(&server.recent, doc_id);
    }

    /// The course PDFs go into from the picker: the open lecture's, else the one chosen in the library.
    fn upload_course(&self, cx: &App) -> Option<(String, String)> {
        let id = match self.open_doc_id(cx) {
            Some(doc) => self.courses().iter().find(|c| c.doc_ids.contains(&doc)).map(|c| c.id.clone()),
            None => match &self.shelf {
                Shelf::Course(id) => Some(id.clone()),
                Shelf::Uncategorized => None,
            },
        }?;
        let course = self.courses().iter().find(|c| c.id == id)?;
        Some((course.id.clone(), course.title.clone()))
    }

    /// The top bar's part: ‹ the button › and, open, the panel under it.
    pub fn render_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let m = es_i18n::msg();
        let p = &m.picker;
        let theme = cx.theme().clone();
        let model = self.picker_model();
        let current = self.open_doc_id(cx).and_then(|id| self.doc(&id).cloned());
        let around = current.as_ref().and_then(|d| model.neighbours(&d.id)).map(|n| {
            (n.course.label.clone(), n.index, n.total, n.prev.map(|d| (d.id.clone(), d.title.clone())), n.next.map(|d| (d.id.clone(), d.title.clone())))
        });
        let open = self.picker.is_some();

        let label = match &current {
            Some(doc) => h_flex()
                .gap_1p5()
                .min_w_0()
                .when_some(around.as_ref(), |row, (course, index, total, ..)| {
                    row.child(div().flex_shrink(1.).max_w(px(200.)).truncate().text_color(theme.muted_foreground).child(course.clone()))
                        .child(div().flex_none().text_color(theme.muted_foreground).child(format!("· {index}/{total}")))
                })
                .child(div().min_w_0().truncate().child(doc.title.clone())),
            None => h_flex().min_w_0().child(div().truncate().text_color(theme.muted_foreground).child(if self.docs().is_empty() {
                p.no_docs
            } else {
                p.placeholder
            })),
        };
        let tip = (p.button_title)(SHORTCUT);
        // .lp-btn (and .lp-step beside it: one joined control).
        let t = crate::palette::tokens(cx);
        let hover = t.surface_2;
        let button = h_flex()
            .id("lecture-picker")
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .pl(px(10.))
            .pr(px(8.))
            .gap(px(6.))
            .border_1()
            .border_color(if open { t.accent } else { t.border })
            .when(around.is_none(), |b| b.rounded(px(8.)))
            .when(around.is_some(), |b| b.ml(px(-1.)).mr(px(-1.)))
            .bg(t.surface)
            .text_size(px(13.))
            .text_color(t.text)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(&TogglePicker, window, cx)))
            .child(div().flex_1().min_w_0().child(label))
            .child(Icon::new(IconName::ChevronDown).small().text_color(theme.muted_foreground));

        let step = |id: &'static str, icon: IconName, to: Option<(String, String)>, none: &'static str, title: fn(&str) -> String, cx: &mut Context<Self>| {
            let tip = match &to {
                Some((_, t)) => title(t),
                None => none.to_string(),
            };
            let first = id == "lecture-prev";
            let enabled = to.is_some();
            h_flex()
                .id(id)
                .flex_none()
                .justify_center()
                .w(px(30.))
                .h(px(30.))
                .border_1()
                .border_color(t.border)
                .bg(t.surface)
                .text_color(if enabled { t.text } else { t.muted.opacity(0.5) })
                .map(|b| if first { b.rounded_l(px(8.)) } else { b.rounded_r(px(8.)) })
                .when(enabled, |b| b.cursor_pointer().hover(move |s| s.bg(hover)))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(Icon::new(icon).size(px(15.)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some((id, _)) = &to {
                        this.open_lecture(id, window, cx);
                    }
                }))
        };
        let steps = around.as_ref().map(|(.., prev, next)| (prev.clone(), next.clone()));

        // .lecture-picker: as wide as what it says, up to 460px.
        let mut bar = h_flex().relative().min_w_0().max_w(px(460.));
        if let Some((prev, _)) = &steps {
            bar = bar.child(step("lecture-prev", IconName::ChevronLeft, prev.clone(), p.no_prev, p.prev_title, cx));
        }
        bar = bar.child(button);
        if let Some((_, next)) = &steps {
            bar = bar.child(step("lecture-next", IconName::ChevronRight, next.clone(), p.no_next, p.next_title, cx));
        }
        if open {
            let viewport = window.viewport_size();
            // A press anywhere else closes it (the button too: it is under this).
            let scrim = div()
                .w(viewport.width)
                .h(viewport.height)
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_picker(window, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, _, window, cx| this.close_picker(window, cx)));
            bar = bar
                .child(deferred(anchored().position(point(px(0.), px(0.))).child(scrim)).with_priority(1))
                .child(
                    // Under the button itself (after ‹).
                    div()
                        .absolute()
                        .top_full()
                        .left(px(if steps.is_some() { 29. } else { 0. }))
                        .mt_1()
                        .child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(self.render_panel(window, cx))).with_priority(2)),
                );
        }
        bar
    }

    fn render_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = es_i18n::msg();
        let p = &m.picker;
        let theme = cx.theme().clone();
        let (rows, recent) = self.picker_rows(cx);
        let Some(panel) = &self.picker else { return div().into_any_element() };
        let query = panel.input.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let active = panel.active.min(rows.len().saturating_sub(1));
        // .lp-row.is-active: the row the keys are on, in the web's surface-2.
        let active_bg = crate::palette::tokens(cx).surface_2;
        let has_courses = !self.courses().is_empty();
        let current = self.open_doc_id(cx);
        let width = px(PANEL_WIDTH).min(window.viewport_size().width - px(16.));

        let heading = |text: String| div().px_2().pt_2().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(text);
        let mut list = div().id("lecture-picker-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&panel.scroll).p_1p5();
        for (i, row) in rows.iter().enumerate() {
            let title = if searching {
                (i == 0).then(|| (p.results)(rows.len()))
            } else if recent == 0 {
                None
            } else if i == 0 {
                Some(p.recent.to_string())
            } else if i == recent {
                Some(if has_courses { p.courses } else { p.all_lectures }.to_string())
            } else {
                None
            };
            let item = match row {
                PickerRow::Course { id, label, count, open } => {
                    let toggle = id.clone();
                    h_flex()
                        .id(("picker-row", i))
                        .h(px(34.))
                        .px_2()
                        .mt_0p5()
                        .gap_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == active, |r| r.bg(active_bg))
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_row(i, *hovered, cx)))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_course(&toggle, None, cx)))
                        .child(Icon::new(if *open { IconName::ChevronDown } else { IconName::ChevronRight }).small().text_color(theme.muted_foreground))
                        .child(div().min_w_0().truncate().child(label.clone()))
                        .child(div().flex_none().text_size(px(12.5)).font_weight(FontWeight::NORMAL).text_color(theme.muted_foreground).child(count.to_string()))
                        .into_any_element()
                }
                PickerRow::Lecture { doc, tag, number, ranges } => {
                    let nested = tag.is_none() && ranges.is_none() && i >= recent;
                    let is_current = current.as_deref() == Some(doc.id.as_str());
                    let ready = doc.status == "ready";
                    let color = if is_current {
                        theme.link
                    } else if ready {
                        theme.foreground
                    } else {
                        theme.muted_foreground
                    };
                    let title = match ranges {
                        Some(ranges) => title_with_marks(&doc.title, ranges, theme.link),
                        None => StyledText::new(doc.title.clone()),
                    };
                    let id = doc.id.clone();
                    h_flex()
                        .id(("picker-row", i))
                        .h(px(34.))
                        .px_2()
                        .when(nested, |r| r.pl(px(28.)))
                        .gap_2p5()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == active, |r| r.bg(active_bg))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_row(i, *hovered, cx)))
                        .on_click(cx.listener(move |this, _, window, cx| this.pick_lecture(&id, window, cx)))
                        .when(nested, |r| {
                            r.child(
                                div()
                                    .flex_none()
                                    .w(px(14.))
                                    .text_right()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(number.map(|n| n.to_string()).unwrap_or_default()),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.))
                                .text_color(color)
                                .when(is_current, |t| t.font_weight(FontWeight::SEMIBOLD))
                                .child(title),
                        )
                        .when_some(tag.clone(), |r, tag| {
                            r.child(div().flex_shrink(1.).max_w(px(170.)).truncate().text_xs().text_color(theme.muted_foreground).child(tag))
                        })
                        .child(self.picker_meta(doc, &theme))
                        .into_any_element()
                }
            };
            list = list.child(div().when_some(title, |d, t| d.child(heading(t))).child(item));
        }

        let empty = rows.is_empty().then(|| {
            div().px_4().py_6().text_sm().text_color(theme.muted_foreground).child(if searching { p.no_results } else { p.no_docs })
        });
        let upload = self.upload_course(cx);
        let add_label = match &upload {
            Some((_, title)) => (p.add_pdf_to)(title),
            None => p.add_pdf.to_string(),
        };
        let upload_id = upload.map(|(id, _)| id);
        v_flex()
            .id("lecture-picker-panel")
            .key_context("LecturePicker")
            .on_action(cx.listener(|this, _: &PickerUp, _, cx| this.picker_step(-1, cx)))
            .on_action(cx.listener(|this, _: &PickerDown, _, cx| this.picker_step(1, cx)))
            .on_action(cx.listener(|this, _: &PickerEnter, window, cx| this.picker_enter(window, cx)))
            .on_action(cx.listener(|this, _: &PickerEscape, window, cx| {
                if this.composing(cx) {
                    cx.propagate();
                } else {
                    this.close_picker(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PickerUnfold, _, cx| this.picker_fold(true, cx)))
            .on_action(cx.listener(|this, _: &PickerFold, _, cx| this.picker_fold(false, cx)))
            .occlude()
            .w(width)
            .max_h(px(PANEL_HEIGHT))
            .border_1()
            .border_color(theme.border)
            .rounded_lg()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_lg()
            .overflow_hidden()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(46.))
                    .px_3()
                    .gap_2p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(Icon::new(IconName::Search).size(px(17.)).text_color(theme.muted_foreground))
                    .child(div().flex_1().min_w_0().child(Input::new(&panel.input).appearance(false)))
                    .child(div().flex_none().px_1p5().border_1().border_color(theme.border).rounded_sm().text_xs().text_color(theme.muted_foreground).child("Esc")),
            )
            .children(empty)
            .child(list)
            .child(
                div().flex_none().p_1p5().border_t_1().border_color(theme.border).child(
                    // .lp-add: on the left, like the rows.
                    h_flex()
                        .id("picker-add-pdf")
                        .h(px(36.))
                        .px(px(10.))
                        .gap(px(8.))
                        .rounded(px(6.))
                        .text_size(px(14.))
                        .text_color(theme.foreground)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.secondary))
                        .child(Icon::new(IconName::Plus).size(px(15.)).text_color(theme.muted_foreground))
                        .child(add_label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_picker(window, cx);
                            this.act(Act::Upload(upload_id.clone()), window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn hover_row(&mut self, i: usize, hovered: bool, cx: &mut Context<Self>) {
        if let Some(panel) = self.picker.as_mut()
            && hovered
            && panel.active != i
        {
            panel.active = i;
            cx.notify();
        }
    }

    /// The right end of a row: where the lecture was left on this device ("20/45"), else its slide count; the
    /// conversion state of a lecture that is not ready.
    fn picker_meta(&self, doc: &DocMeta, theme: &gpui_kit::component::theme::Theme) -> Div {
        let m = es_i18n::msg();
        let meta = div().flex_none().text_xs().text_color(theme.muted_foreground);
        match doc.status.as_str() {
            "processing" => {
                let percent = if doc.page_count > 0 { (doc.progress as f64 / doc.page_count as f64 * 100.).round() as u32 } else { 0 };
                meta.child((m.picker.converting)(percent))
            }
            "error" => meta.text_color(theme.danger).child(m.picker.failed),
            _ => match self.ui.get().slide(&doc.id, doc.deck_rev.unwrap_or(0)).filter(|_| doc.page_count > 0) {
                Some(slide) => meta.text_color(theme.foreground).child((m.picker.left_at)(slide.min(doc.page_count), doc.page_count)),
                None => meta.child((m.org.slide_count)(doc.page_count)),
            },
        }
    }
}

/// The title with the search's matches marked.
fn title_with_marks(title: &str, ranges: &[(usize, usize)], color: Hsla) -> StyledText {
    let mut marks = Vec::new();
    let mut at = 0;
    for (text, hit) in highlight_parts(title, ranges) {
        if hit {
            let style = HighlightStyle {
                color: Some(color),
                font_weight: Some(FontWeight::BOLD),
                underline: Some(UnderlineStyle { thickness: px(1.5), color: Some(color), wavy: false }),
                ..Default::default()
            };
            marks.push((at..at + text.len(), style));
        }
        at += text.len();
    }
    StyledText::new(title.to_string()).with_highlights(marks)
}
