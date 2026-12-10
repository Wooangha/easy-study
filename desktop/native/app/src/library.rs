//! The library (DESIGN §18 "Web", the two columns the user chose): on the left the courses as a tree — groups (folded
//! per device), courses with their lecture count —, then 미분류; on the right the chosen course — where it is, its name,
//! its lectures (the first slide, "3. title", "41장 · 2026.9.26 올림", the 정리본 badge), in its sections (섹션) when it
//! has some — or 미분류. Organising (new, rename, delete, drag and drop) comes next.

use es_api::{Course, CourseUnit, DocMeta, slide_path};
use es_core::layout::{LayoutRow, collapse_key, courses_inside, group_path, layout_rows};
use es_core::types::LayoutItem;
use es_core::units::loose_doc_ids;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::workspace::{Load, Shelf, Workspace};

const TREE_WIDTH: f32 = 264.;
const INDENT: f32 = 14.;
const THUMB: (f32, f32) = (72., 45.);

impl Workspace {
    pub fn render_library(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        if let Load::Failed(e) = &self.lib.docs {
            return div().p_6().text_color(theme.danger).child((m.org.load_failed)(e)).into_any_element();
        }
        if matches!(self.lib.docs, Load::Loading) {
            return div().p_6().text_color(theme.muted_foreground).child(m.main.loading).into_any_element();
        }
        h_flex()
            .size_full()
            .items_start()
            .child(
                div()
                    .id("library-tree")
                    .flex_none()
                    .w(px(TREE_WIDTH))
                    .h_full()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(theme.border)
                    .child(self.render_tree(cx)),
            )
            .child(div().id("library-shelf").flex_1().h_full().overflow_y_scroll().child(self.render_shelf(cx)))
            .into_any_element()
    }

    fn lecture_count(&self, course: &Course) -> usize {
        course.doc_ids.iter().filter(|id| self.doc(id).is_some()).count()
    }

    fn render_tree(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let courses = self.courses().to_vec();
        let layout = self.lib.layout.clone();
        let rows = layout_rows(&layout, &courses);
        let mut list = v_flex().py_3().px_2().gap_0p5();
        list = list.child(
            div().px_2().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(m.org.courses),
        );
        if let Some(e) = &self.lib.layout_error {
            list = list.child(div().px_2().pb_1().text_xs().text_color(theme.warning).child((m.org.layout_failed)(e)));
        }
        if let Load::Failed(e) = &self.lib.courses {
            list = list.child(div().px_2().pb_1().text_xs().text_color(theme.danger).child((m.org.load_failed)(e)));
        }
        let mut elements = Vec::new();
        self.tree_rows(&rows, &layout, 0, &mut elements, cx);
        list = list.children(elements);
        if courses.is_empty() {
            list = list.child(div().px_2().py_1().text_xs().text_color(theme.muted_foreground).child(m.org.course_hint));
        }
        let loose = self.docs().iter().filter(|d| d.course_id.is_none()).count();
        let selected = self.shelf == Shelf::Uncategorized;
        list.child(div().h_2()).child(
            tree_row("shelf-uncategorized", 0, selected, cx)
                .child(Icon::new(IconName::Inbox).small().text_color(theme.muted_foreground))
                .child(div().flex_1().truncate().child(m.org.uncategorized))
                .child(div().text_xs().text_color(theme.muted_foreground).child(loose.to_string()))
                .on_click(cx.listener(|this, _, _, cx| this.choose_shelf(Shelf::Uncategorized, cx))),
        )
    }

    fn tree_rows(&self, rows: &[LayoutRow], layout: &es_api::LibraryLayout, depth: usize, out: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        for row in rows {
            match row {
                LayoutRow::Course { course, .. } => {
                    let id = course.id.clone();
                    let selected = self.shelf == Shelf::Course(id.clone());
                    out.push(
                        tree_row(SharedString::from(format!("tree-course-{id}")), depth, selected, cx)
                            .child(div().w(px(14.)))
                            .child(div().flex_1().truncate().child(course.title.clone()))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(self.lecture_count(course).to_string()))
                            .on_click(cx.listener(move |this, _, _, cx| this.choose_shelf(Shelf::Course(id.clone()), cx)))
                            .into_any_element(),
                    );
                }
                LayoutRow::Group { group, children, .. } => {
                    let key = collapse_key::group(&group.id);
                    let collapsed = self.is_collapsed(&key);
                    let groups_inside = group.items.iter().filter(|i| matches!(i, LayoutItem::Group(_))).count();
                    let contents = (m.org.group_contents)(groups_inside, courses_inside(layout, &group.id).len());
                    let toggle = key.clone();
                    out.push(
                        tree_row(SharedString::from(format!("tree-group-{}", group.id)), depth, false, cx)
                            .child(
                                Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                                    .small()
                                    .text_color(theme.muted_foreground),
                            )
                            .child(div().flex_1().truncate().font_weight(FontWeight::MEDIUM).child(group.title.clone()))
                            .when(collapsed, |row| row.child(div().text_xs().text_color(theme.muted_foreground).child(contents)))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_collapsed(toggle.clone(), cx)))
                            .into_any_element(),
                    );
                    if !collapsed {
                        if children.is_empty() {
                            out.push(
                                div()
                                    .pl(px(8. + (depth + 1) as f32 * INDENT + 20.))
                                    .py_0p5()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(m.org.group_empty)
                                    .into_any_element(),
                            );
                        }
                        self.tree_rows(children, layout, depth + 1, out, cx);
                    }
                }
            }
        }
    }

    fn render_shelf(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let content = v_flex().w_full().max_w(px(980.)).mx_auto().px_6().py_5().gap_3();
        if self.docs().is_empty() && self.courses().is_empty() {
            return content.child(div().text_color(theme.muted_foreground).child(m.org.no_docs_yet));
        }
        match self.shelf.clone() {
            Shelf::Uncategorized => {
                let docs: Vec<DocMeta> = self.docs().iter().filter(|d| d.course_id.is_none()).cloned().collect();
                content
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(m.org.uncategorized))
                    .child(if docs.is_empty() {
                        div().text_sm().text_color(theme.muted_foreground).child(m.org.uncategorized_empty).into_any_element()
                    } else {
                        lecture_list(docs.iter().map(|d| self.lecture_row(d, None, cx).into_any_element()).collect(), cx).into_any_element()
                    })
            }
            Shelf::Course(id) => {
                let Some(course) = self.courses().iter().find(|c| c.id == id).cloned() else { return content };
                let path: Vec<String> =
                    group_path(&self.lib.layout, &LayoutItem::Course(course.id.clone())).iter().map(|g| g.title.clone()).collect();
                let count = self.lecture_count(&course);
                let mut pane = content
                    .when(!path.is_empty(), |c| c.child(div().text_xs().text_color(theme.muted_foreground).child(path.join(" › "))))
                    .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(course.title.clone()))
                    .child(div().text_sm().text_color(theme.muted_foreground).child((m.org.lecture_count)(count)));
                if count == 0 && course.units.is_empty() {
                    return pane.child(div().text_sm().text_color(theme.muted_foreground).child(m.org.course_empty));
                }
                // Numbers follow the course order (Course.doc_ids), across its sections.
                let number = |doc_id: &str| course.doc_ids.iter().filter(|id| self.doc(id).is_some()).position(|id| id == doc_id).map(|i| i + 1);
                let loose: Vec<String> = loose_doc_ids(&course.doc_ids, &course.units);
                let rows = |ids: &[String], this: &Self, cx: &mut Context<Self>| -> Vec<AnyElement> {
                    ids.iter().filter_map(|id| this.doc(id).cloned()).map(|d| this.lecture_row(&d, number(&d.id), cx).into_any_element()).collect()
                };
                let loose_rows = rows(&loose, self, cx);
                if !loose_rows.is_empty() {
                    pane = pane.child(lecture_list(loose_rows, cx));
                }
                for unit in &course.units {
                    let unit_rows = rows(&unit.doc_ids, self, cx);
                    pane = pane.child(self.unit_section(&course, unit, unit_rows, cx));
                }
                pane
            }
        }
    }

    fn unit_section(&self, course: &Course, unit: &CourseUnit, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let key = collapse_key::unit(&course.id, &unit.id);
        let collapsed = self.is_collapsed(&key);
        let count = rows.len();
        let toggle = key.clone();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .id(SharedString::from(format!("unit-{}-{}", course.id, unit.id)))
                    .gap_2()
                    .py_1()
                    .cursor_pointer()
                    .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).small().text_color(theme.muted_foreground))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(unit.title.clone()))
                    .child(div().text_xs().text_color(theme.muted_foreground).child((m.org.lecture_count)(count)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_collapsed(toggle.clone(), cx))),
            )
            .when(!collapsed, |s| {
                if rows.is_empty() {
                    s.child(div().pl_6().text_sm().text_color(theme.muted_foreground).child(m.org.unit_empty))
                } else {
                    s.child(lecture_list(rows, cx))
                }
            })
    }

    fn lecture_row(&self, doc: &DocMeta, number: Option<usize>, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let ready = doc.status == "ready";
        let state = if ready {
            (m.org.slide_count)(doc.page_count)
        } else if doc.status == "error" {
            m.org.failed.to_string()
        } else {
            m.org.converting.to_string()
        };
        let sub = format!("{state} · {}", (m.org.uploaded_on)(&es_i18n::format_date(&doc.created_at)));
        let ratio = if doc.aspect_ratio > 0. { doc.aspect_ratio as f32 } else { 16. / 9. };
        let thumb_h = (THUMB.0 / ratio).min(THUMB.1 * 1.4);
        let thumb = div()
            .flex_none()
            .w(px(THUMB.0))
            .h(px(thumb_h))
            .rounded_sm()
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .when(ready, |t| {
                let url = self.client.url(&slide_path::thumb(&doc.id, doc.deck_rev.unwrap_or(0), 1));
                t.child(img(url).size_full().object_fit(ObjectFit::Contain))
            });
        let digest = match doc.digest_status.as_str() {
            "ready" => Some(m.org.digest_ready),
            "running" => Some(m.org.digest_running),
            "error" | "aborted" => Some(m.org.digest_partial),
            _ => None,
        };
        let progress = (doc.status == "processing").then(|| {
            if doc.page_count == 0 { m.org.analyzing_pdf.to_string() } else { (m.org.converting_slides)(doc.progress, doc.page_count) }
        });
        let id = doc.id.clone();
        h_flex()
            .id(SharedString::from(format!("lecture-{}", doc.id)))
            .gap_3()
            .px_3()
            .py_2()
            .when(ready, |row| row.cursor_pointer().hover(|s| s.bg(theme.accent.opacity(0.5))))
            .child(thumb)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_1()
                            .when_some(number, |t, n| t.child(div().text_color(theme.muted_foreground).child(format!("{n}."))))
                            .child(div().truncate().child(doc.title.clone())),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(sub))
                    .when_some(progress, |c, p| c.child(div().text_xs().text_color(theme.muted_foreground).child(p)))
                    .when(doc.status == "error", |c| {
                        c.child(div().text_xs().text_color(theme.danger).child(doc.error.clone().unwrap_or_else(|| m.org.processing_error.to_string())))
                    }),
            )
            .when_some(digest, |row, label| {
                row.child(div().flex_none().px_2().py_0p5().rounded_full().text_xs().bg(theme.secondary).text_color(theme.secondary_foreground).child(label))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.open_lecture(&id, window, cx)))
    }
}

fn tree_row(id: impl Into<ElementId>, depth: usize, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.accent.opacity(0.6);
    h_flex()
        .id(id)
        .gap_1p5()
        .pl(px(8. + depth as f32 * INDENT))
        .pr_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .when(selected, |r| r.bg(theme.accent).text_color(theme.accent_foreground))
        .when(!selected, |r| r.hover(move |s| s.bg(hover)))
}

fn lecture_list(rows: Vec<AnyElement>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut list = v_flex().rounded_lg().border_1().border_color(theme.border).overflow_hidden();
    let n = rows.len();
    for (i, row) in rows.into_iter().enumerate() {
        list = list.child(div().when(i + 1 < n, |d| d.border_b_1().border_color(theme.border)).child(row));
    }
    list
}
