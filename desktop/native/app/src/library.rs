//! The library (DESIGN §18 "Web", the two columns the user chose): on the left the courses as a tree — groups (folded
//! per device), courses with their lecture count —, then 미분류; on the right the chosen course — where it is, its name,
//! its lectures (the first slide, "3. title", "41장 · 2026.9.26 올림", the 정리본 badge), in its sections (섹션) when it
//! has some — or 미분류. Every row has its menu (the ⋯ button, or a right click) with what organize.rs does; PDFs
//! dropped on a course, on 미분류 or on the shelf are uploaded there.

use std::collections::HashSet;

use es_api::{Course, CourseUnit, DocMeta, slide_path};
use es_core::layout::{LayoutRow, collapse_key, courses_inside, group_path, layout_rows};
use es_core::types::LayoutItem;
use es_core::units::loose_doc_ids;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::dnd::{Dragged, Row, droppable, preview};
use crate::organize::{Act, MenuOf, NameTarget, menu};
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
        let shelf_course = match &self.shelf {
            Shelf::Course(id) => Some(id.clone()),
            Shelf::Uncategorized => None,
        };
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
            .child(
                div()
                    .id("library-shelf")
                    .flex_1()
                    .h_full()
                    .overflow_y_scroll()
                    .drag_over::<ExternalPaths>(drop_highlight(cx))
                    .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                        this.upload_files(paths.paths().to_vec(), shelf_course.clone(), window, cx)
                    }))
                    .child(self.render_shelf(cx)),
            )
            .into_any_element()
    }

    pub(crate) fn lecture_count(&self, course: &Course) -> usize {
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
            h_flex()
                .pl_2()
                .pb_1()
                .gap_1()
                .child(div().flex_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.muted_foreground).child(m.org.courses))
                .child(
                    Button::new("new-course")
                        .xsmall()
                        .ghost()
                        .label(m.organize.add_course)
                        .on_click(cx.listener(|this, _, window, cx| this.act(Act::NewCourse(None), window, cx))),
                )
                .child(
                    Button::new("new-group")
                        .xsmall()
                        .ghost()
                        .label(m.organize.add_group)
                        .on_click(cx.listener(|this, _, window, cx| this.act(Act::NewGroup(None), window, cx))),
                ),
        );
        if let Some(e) = &self.lib.layout_error {
            list = list.child(div().px_2().pb_1().text_xs().text_color(theme.warning).child((m.org.layout_failed)(e)));
        }
        if let Load::Failed(e) = &self.lib.courses {
            list = list.child(div().px_2().pb_1().text_xs().text_color(theme.danger).child((m.org.load_failed)(e)));
        }
        let mut elements = Vec::new();
        self.tree_rows(&rows, &layout, 0, &mut elements, cx);
        self.new_name_rows(None, 0, &mut elements, cx);
        list = list.children(elements);
        if courses.is_empty() && self.naming.is_none() {
            list = list.child(div().px_2().py_1().text_xs().text_color(theme.muted_foreground).child(m.org.course_hint));
        }
        let in_courses: HashSet<&str> = courses.iter().flat_map(|c| c.doc_ids.iter().map(String::as_str)).collect();
        let loose = self.docs().iter().filter(|d| !in_courses.contains(d.id.as_str())).count();
        let selected = self.shelf == Shelf::Uncategorized;
        let uncategorized = droppable(tree_row("shelf-uncategorized", 0, selected, cx), Row::Uncategorized, self, cx);
        list.child(div().h_2()).child(
            uncategorized
                .child(Icon::new(IconName::Inbox).small().text_color(theme.muted_foreground))
                .child(div().flex_1().truncate().child(m.org.uncategorized))
                .child(div().text_xs().text_color(theme.muted_foreground).child(loose.to_string()))
                .drag_over::<ExternalPaths>(drop_highlight(cx))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.upload_files(paths.paths().to_vec(), None, window, cx)))
                .on_click(cx.listener(|this, _, _, cx| this.choose_shelf(Shelf::Uncategorized, cx))),
        )
    }

    fn tree_rows(&self, rows: &[LayoutRow], layout: &es_api::LibraryLayout, depth: usize, out: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let ws = cx.entity().downgrade();
        for row in rows {
            match row {
                LayoutRow::Course { course, .. } => {
                    let id = course.id.clone();
                    let selected = self.shelf == Shelf::Course(id.clone());
                    // Renamed here unless it is the course on the shelf (its name field is there).
                    let field = if selected { None } else { self.name_field(&NameTarget::Course(id.clone()), cx) };
                    let row_id = SharedString::from(format!("tree-course-{id}"));
                    let mut row = tree_row(row_id.clone(), depth, selected, cx).group(row_id.clone()).child(div().w(px(14.)));
                    row = droppable(row, Row::TreeCourse(id.clone()), self, cx);
                    row = match field {
                        Some(field) => row.child(field),
                        None => {
                            let open = id.clone();
                            let dragged = Dragged::Course { course_id: id.clone(), title: course.title.clone() };
                            row.on_drag(dragged, preview)
                                .child(div().flex_1().truncate().child(course.title.clone()))
                                .child(div().text_xs().text_color(theme.muted_foreground).child(self.lecture_count(course).to_string()))
                                .child(menu_button(row_id.clone(), &ws, MenuOf::Course(id.clone())))
                                .on_click(cx.listener(move |this, _, _, cx| this.choose_shelf(Shelf::Course(open.clone()), cx)))
                        }
                    };
                    let upload = id.clone();
                    out.push(
                        row.drag_over::<ExternalPaths>(drop_highlight(cx))
                            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                                this.upload_files(paths.paths().to_vec(), Some(upload.clone()), window, cx)
                            }))
                            .context_menu(menu(ws.clone(), MenuOf::Course(id)))
                            .into_any_element(),
                    );
                }
                LayoutRow::Group { group, children, .. } => {
                    let key = collapse_key::group(&group.id);
                    let collapsed = self.is_collapsed(&key);
                    let groups_inside = group.items.iter().filter(|i| matches!(i, LayoutItem::Group(_))).count();
                    let contents = (m.org.group_contents)(groups_inside, courses_inside(layout, &group.id).len());
                    let row_id = SharedString::from(format!("tree-group-{}", group.id));
                    let chevron = Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).small().text_color(theme.muted_foreground);
                    let mut row = tree_row(row_id.clone(), depth, false, cx).group(row_id.clone()).child(chevron);
                    row = droppable(row, Row::TreeGroup(group.id.clone()), self, cx);
                    row = match self.name_field(&NameTarget::Group(group.id.clone()), cx) {
                        Some(field) => row.child(field),
                        None => {
                            let toggle = key.clone();
                            let dragged = Dragged::Group { group_id: group.id.clone(), title: group.title.clone() };
                            row.on_drag(dragged, preview)
                                .child(div().flex_1().truncate().font_weight(FontWeight::MEDIUM).child(group.title.clone()))
                                .when(collapsed, |row| row.child(div().text_xs().text_color(theme.muted_foreground).child(contents)))
                                .child(menu_button(row_id.clone(), &ws, MenuOf::Group(group.id.clone())))
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_collapsed(toggle.clone(), cx)))
                        }
                    };
                    out.push(row.context_menu(menu(ws.clone(), MenuOf::Group(group.id.clone()))).into_any_element());
                    if !collapsed {
                        let naming_inside = self.naming.as_ref().is_some_and(|n| {
                            matches!(&n.target, NameTarget::NewCourse { group_id: Some(g) } | NameTarget::NewGroup { parent_id: Some(g) } if g == &group.id)
                        });
                        if children.is_empty() && !naming_inside {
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
                        self.new_name_rows(Some(&group.id), depth + 1, out, cx);
                    }
                }
            }
        }
    }

    /// The name field of a new course or group at the end of the top level or of a group.
    fn new_name_rows(&self, parent: Option<&str>, depth: usize, out: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let parent = parent.map(String::from);
        let targets = [NameTarget::NewCourse { group_id: parent.clone() }, NameTarget::NewGroup { parent_id: parent }];
        for target in targets {
            if let Some(field) = self.name_field(&target, cx) {
                let icon = if matches!(target, NameTarget::NewGroup { .. }) { IconName::Folder } else { IconName::Plus };
                out.push(
                    h_flex()
                        .gap_1p5()
                        .pl(px(8. + depth as f32 * INDENT))
                        .pr_2()
                        .py_0p5()
                        .child(Icon::new(icon).small().text_color(cx.theme().muted_foreground))
                        .child(field)
                        .into_any_element(),
                );
            }
        }
    }

    fn render_shelf(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let ws = cx.entity().downgrade();
        let content = v_flex().w_full().max_w(px(980.)).mx_auto().px_6().py_5().gap_3();
        let uploading = (!self.uploading.is_empty()).then(|| {
            v_flex().gap_1().children(
                self.uploading.iter().map(|name| div().text_sm().text_color(theme.muted_foreground).child((m.organize.uploading)(name))),
            )
        });
        match self.shelf.clone() {
            Shelf::Uncategorized => {
                let in_courses: HashSet<&str> = self.courses().iter().flat_map(|c| c.doc_ids.iter().map(String::as_str)).collect();
                let docs: Vec<DocMeta> = self.docs().iter().filter(|d| !in_courses.contains(d.id.as_str())).cloned().collect();
                let empty = if self.docs().is_empty() && self.courses().is_empty() { m.org.no_docs_yet } else { m.org.uncategorized_empty };
                content
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().text_xl().font_weight(FontWeight::SEMIBOLD).child(m.org.uncategorized))
                            .child(upload_button(None, cx)),
                    )
                    .children(uploading)
                    .child(if docs.is_empty() {
                        div().text_sm().text_color(theme.muted_foreground).child(empty).into_any_element()
                    } else {
                        lecture_list(docs.iter().map(|d| self.lecture_row(d, None, cx)).collect(), cx).into_any_element()
                    })
            }
            Shelf::Course(id) => {
                let Some(course) = self.courses().iter().find(|c| c.id == id).cloned() else { return content };
                let path: Vec<String> =
                    group_path(&self.lib.layout, &LayoutItem::Course(course.id.clone())).iter().map(|g| g.title.clone()).collect();
                let count = self.lecture_count(&course);
                let title = match self.name_field(&NameTarget::Course(course.id.clone()), cx) {
                    Some(field) => field,
                    None => div().flex_1().min_w_0().truncate().text_xl().font_weight(FontWeight::SEMIBOLD).child(course.title.clone()).into_any_element(),
                };
                let mut pane = content
                    .when(!path.is_empty(), |c| c.child(div().text_xs().text_color(theme.muted_foreground).child(path.join(" › "))))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(title)
                            .child(upload_button(Some(course.id.clone()), cx))
                            .child(
                                Button::new("shelf-course-menu")
                                    .small()
                                    .ghost()
                                    .icon(Icon::new(IconName::Ellipsis))
                                    .dropdown_menu(menu(ws.clone(), MenuOf::Course(course.id.clone()))),
                            ),
                    )
                    .child(div().text_sm().text_color(theme.muted_foreground).child((m.org.lecture_count)(count)))
                    .children(uploading);
                // Numbers follow the course order (Course.doc_ids), across its sections.
                let number = |doc_id: &str| course.doc_ids.iter().filter(|id| self.doc(id).is_some()).position(|id| id == doc_id).map(|i| i + 1);
                let rows = |ids: &[String], this: &Self, cx: &mut Context<Self>| -> Vec<AnyElement> {
                    ids.iter().filter_map(|id| this.doc(id).cloned()).map(|d| this.lecture_row(&d, number(&d.id), cx)).collect()
                };
                let loose_rows = rows(&loose_doc_ids(&course.doc_ids, &course.units), self, cx);
                if count == 0 && course.units.is_empty() && self.uploading.is_empty() {
                    pane = pane.child(div().text_sm().text_color(theme.muted_foreground).child(m.org.course_empty));
                }
                if !loose_rows.is_empty() {
                    pane = pane.child(lecture_list(loose_rows, cx));
                }
                for unit in &course.units {
                    let unit_rows = rows(&unit.doc_ids, self, cx);
                    pane = pane.child(self.unit_section(&course, unit, unit_rows, cx));
                }
                if let Some(field) = self.name_field(&NameTarget::NewUnit { course_id: course.id.clone() }, cx) {
                    pane = pane.child(h_flex().gap_2().child(Icon::new(IconName::Plus).small().text_color(theme.muted_foreground)).child(field));
                }
                pane
            }
        }
    }

    fn unit_section(&self, course: &Course, unit: &CourseUnit, rows: Vec<AnyElement>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let ws = cx.entity().downgrade();
        let key = collapse_key::unit(&course.id, &unit.id);
        let collapsed = self.is_collapsed(&key);
        let count = rows.len();
        let toggle = key.clone();
        let header_id = SharedString::from(format!("unit-{}-{}", course.id, unit.id));
        let chevron = Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).small().text_color(theme.muted_foreground);
        let field = self.name_field(&NameTarget::Unit { course_id: course.id.clone(), unit_id: unit.id.clone() }, cx);
        let header = h_flex().id(header_id.clone()).group(header_id.clone()).gap_2().py_1().px_1().rounded_md().child(chevron);
        let mut header = droppable(header, Row::Unit(course.id.clone(), unit.id.clone()), self, cx);
        header = match field {
            Some(field) => header.child(field),
            None => header
                .on_drag(Dragged::Unit { course_id: course.id.clone(), unit_id: unit.id.clone(), title: unit.title.clone() }, preview)
                .cursor_pointer()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(unit.title.clone()))
                .child(div().text_xs().text_color(theme.muted_foreground).child((m.org.lecture_count)(count)))
                .child(div().flex_1())
                .child(menu_button(header_id.clone(), &ws, MenuOf::Unit(course.id.clone(), unit.id.clone())))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_collapsed(toggle.clone(), cx))),
        };
        v_flex()
            .gap_1()
            .child(header.context_menu(menu(ws, MenuOf::Unit(course.id.clone(), unit.id.clone()))))
            .when(!collapsed, |s| {
                if rows.is_empty() {
                    s.child(div().pl_6().text_sm().text_color(theme.muted_foreground).child(m.org.unit_empty))
                } else {
                    s.child(lecture_list(rows, cx))
                }
            })
    }

    fn lecture_row(&self, doc: &DocMeta, number: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let m = es_i18n::msg();
        let ws = cx.entity().downgrade();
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
        let field = self.name_field(&NameTarget::Lecture(doc.id.clone()), cx);
        let renaming = field.is_some();
        let title = match field {
            Some(field) => field,
            None => div().truncate().child(doc.title.clone()).into_any_element(),
        };
        let row_id = SharedString::from(format!("lecture-{}", doc.id));
        let id = doc.id.clone();
        let row = h_flex().id(row_id.clone()).group(row_id.clone());
        droppable(row, Row::Lecture(doc.id.clone()), self, cx)
            .when(!renaming, |row| row.on_drag(Dragged::Lecture { doc_id: doc.id.clone(), title: doc.title.clone() }, preview))
            .gap_3()
            .px_3()
            .py_2()
            .when(ready && !renaming, |row| row.cursor_pointer().hover(|s| s.bg(theme.accent.opacity(0.5))))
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
                            .child(title),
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
            .child(menu_button(row_id, &ws, MenuOf::Lecture(doc.id.clone())))
            .when(!renaming, |row| row.on_click(cx.listener(move |this, _, window, cx| this.open_lecture(&id, window, cx))))
            .context_menu(menu(ws, MenuOf::Lecture(doc.id.clone())))
            .into_any_element()
    }
}

/// The ⋯ of a row: shown while the pointer is on the row (`group`: the row's group name); a click on it opens the
/// menu, not the row.
fn menu_button(group: SharedString, ws: &WeakEntity<Workspace>, of: MenuOf) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("{group}-menu")))
        .flex_none()
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            Button::new(SharedString::from(format!("{group}-menu-button")))
                .xsmall()
                .ghost()
                .icon(Icon::new(IconName::Ellipsis))
                .dropdown_menu(menu(ws.clone(), of)),
        )
}

fn upload_button(course_id: Option<String>, cx: &mut Context<Workspace>) -> impl IntoElement {
    Button::new("shelf-upload")
        .small()
        .outline()
        .label(es_i18n::msg().organize.upload_pdf)
        .on_click(cx.listener(move |this, _, window, cx| this.act(Act::Upload(course_id.clone()), window, cx)))
}

fn drop_highlight(cx: &App) -> impl Fn(StyleRefinement, &ExternalPaths, &mut Window, &mut App) -> StyleRefinement + 'static {
    let color = cx.theme().accent.opacity(0.7);
    move |style, _, _, _| style.bg(color)
}

fn tree_row(id: impl Into<ElementId>, depth: usize, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.accent.opacity(0.6);
    h_flex()
        .id(id)
        .gap_1p5()
        .pl(px(8. + depth as f32 * INDENT))
        .pr_1()
        .py_0p5()
        .min_h(px(28.))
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
