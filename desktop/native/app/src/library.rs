//! The library (DESIGN §18 "Web", the two columns the user chose), drawn as the web client draws it
//! (web/src/styles.css .lib-side / .lib-main): on the left, on white, PDF 올리기, then the courses as a tree — groups
//! (folded per device), courses with their lecture count —, then 미분류; on the right the chosen course — where it
//! is, its name, ＋ 강의 추가 / 섹션 추가 / ⋯, its lectures (the first slide, "3. title", "41장 · 2026.9.26 올림",
//! the 정리본 badge) in a white card, in its sections (섹션) when it has some — or 미분류; under it where the library
//! is kept. Every row has its menu (the ⋯ button, or a right click) with what organize.rs does; PDFs dropped on a
//! course, on 미분류 or on the shelf are uploaded there.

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
use crate::palette::{self, Tokens, ghost_button, pill};
use crate::workspace::{Load, Shelf, Workspace};

const TREE_WIDTH: f32 = 264.;
const INDENT: f32 = 14.;
const THUMB: (f32, f32) = (72., 45.);
/// .tree-toggle / .tree-select
const TREE_TEXT: f32 = 13.5;

impl Workspace {
    pub fn render_library(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = palette::tokens(cx);
        let m = es_i18n::msg();
        if let Load::Failed(e) = &self.lib.docs {
            return div().p_6().text_color(t.danger).child((m.org.load_failed)(e)).into_any_element();
        }
        if matches!(self.lib.docs, Load::Loading) {
            return div().p_6().text_color(t.muted).child(m.main.loading).into_any_element();
        }
        let shelf_course = match &self.shelf {
            Shelf::Course(id) => Some(id.clone()),
            Shelf::Uncategorized => None,
        };
        h_flex()
            .size_full()
            .items_start()
            .bg(t.bg)
            .child(
                div()
                    .id("library-tree")
                    .flex_none()
                    .w(px(TREE_WIDTH))
                    .h_full()
                    .overflow_y_scroll()
                    .bg(t.surface)
                    .border_r_1()
                    .border_color(t.border)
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
        let t = palette::tokens(cx);
        let m = es_i18n::msg();
        let courses = self.courses().to_vec();
        let layout = self.lib.layout.clone();
        let rows = layout_rows(&layout, &courses);
        let upload_to = match &self.shelf {
            Shelf::Course(id) => Some(id.clone()),
            Shelf::Uncategorized => None,
        };
        let accent = t.accent;
        let mut list = v_flex().pt(px(14.)).px(px(10.)).pb(px(12.)).gap(px(2.));
        // .lib-upload: into the course on the shelf (or 미분류).
        list = list.child(
            h_flex()
                .id("tree-upload")
                .h(px(36.))
                .mx(px(2.))
                .mb(px(10.))
                .justify_center()
                .gap(px(7.))
                .border_1()
                .border_color(t.border_strong)
                .rounded(px(9.))
                .bg(t.surface_2)
                .text_color(t.text)
                .text_size(px(TREE_TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(move |s| s.border_color(accent).text_color(accent))
                .child(Icon::new(IconName::Upload).size(px(15.)))
                .child(m.organize.upload_pdf)
                .on_click(cx.listener(move |this, _, window, cx| this.act(Act::Upload(upload_to.clone()), window, cx))),
        );
        list = list.child(
            h_flex()
                .pl(px(18.))
                .pt(px(2.))
                .pb(px(6.))
                .gap(px(4.))
                .child(div().mr(px(4.)).text_size(px(11.5)).font_weight(FontWeight::BOLD).text_color(t.muted).child(m.org.courses))
                .child(div().flex_1())
                .child(side_add("new-course", m.organize.add_course, &t).on_click(cx.listener(|this, _, window, cx| this.act(Act::NewCourse(None), window, cx))))
                .child(side_add("new-group", m.organize.add_group, &t).on_click(cx.listener(|this, _, window, cx| this.act(Act::NewGroup(None), window, cx)))),
        );
        if let Some(e) = &self.lib.layout_error {
            list = list.child(div().px_2().pb_1().text_size(px(12.)).text_color(t.warn).child((m.org.layout_failed)(e)));
        }
        if let Load::Failed(e) = &self.lib.courses {
            list = list.child(div().px_2().pb_1().text_size(px(12.)).text_color(t.danger).child((m.org.load_failed)(e)));
        }
        let mut elements = Vec::new();
        self.tree_rows(&rows, &layout, 0, &mut elements, cx);
        self.new_name_rows(None, 0, &mut elements, cx);
        // .tree: its rows touch (32px apart).
        list = list.child(v_flex().children(elements));
        if courses.is_empty() && self.naming.is_none() {
            list = list.child(div().mx(px(8.)).mt(px(4.)).mb(px(6.)).text_size(px(12.)).text_color(t.muted).child(m.org.course_hint));
        }
        let in_courses: HashSet<&str> = courses.iter().flat_map(|c| c.doc_ids.iter().map(String::as_str)).collect();
        let loose = self.docs().iter().filter(|d| !in_courses.contains(d.id.as_str())).count();
        let selected = self.shelf == Shelf::Uncategorized;
        let fg = if selected { t.accent } else { t.muted };
        let uncategorized = droppable(tree_row("shelf-uncategorized", 0, selected, &t), Row::Uncategorized, self, cx);
        list.child(div().h(px(8.))).child(
            uncategorized
                .child(div().flex_none().w(px(16.)))
                .child(
                    tree_label(selected, &t)
                        .child(div().flex_none().w(px(14.)))
                        .child(Icon::new(IconName::Inbox).size(px(15.)).text_color(fg))
                        .child(div().flex_1().min_w_0().truncate().child(m.org.uncategorized))
                        .child(count_label(loose.to_string(), fg, None)),
                )
                .drag_over::<ExternalPaths>(drop_highlight(cx))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.upload_files(paths.paths().to_vec(), None, window, cx)))
                .on_click(cx.listener(|this, _, _, cx| this.choose_shelf(Shelf::Uncategorized, cx))),
        )
    }

    fn tree_rows(&self, rows: &[LayoutRow], layout: &es_api::LibraryLayout, depth: usize, out: &mut Vec<AnyElement>, cx: &mut Context<Self>) {
        let t = palette::tokens(cx);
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
                    let fg = if selected { t.accent } else { t.muted };
                    let icon = Icon::new(IconName::Folder).size(px(15.)).text_color(fg);
                    let mut row = tree_row(row_id.clone(), depth, selected, &t).group(row_id.clone()).child(grip(&row_id, 16., &t));
                    row = droppable(row, Row::TreeCourse(id.clone()), self, cx);
                    let label = tree_label(selected, &t).child(div().flex_none().w(px(14.))).child(icon);
                    row = match field {
                        Some(field) => row.child(label.child(field)),
                        None => {
                            let open = id.clone();
                            let dragged = Dragged::Course { course_id: id.clone(), title: course.title.clone() };
                            row.on_drag(dragged, preview)
                                .child(
                                    label
                                        .child(div().flex_1().min_w_0().truncate().child(course.title.clone()))
                                        .child(count_label(self.lecture_count(course).to_string(), fg, Some(row_id.clone()))),
                                )
                                .child(menu_button(row_id.clone(), &ws, MenuOf::Course(id.clone()), MenuShown::OnHover))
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
                    let chevron = Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(14.)).text_color(t.muted);
                    let label = tree_label(false, &t)
                        .text_color(t.text)
                        .font_weight(FontWeight(650.))
                        .child(chevron)
                        .child(Icon::new(IconName::Folders).size(px(15.)).text_color(t.muted));
                    let mut row = tree_row(row_id.clone(), depth, false, &t).group(row_id.clone()).child(grip(&row_id, 16., &t));
                    row = droppable(row, Row::TreeGroup(group.id.clone()), self, cx);
                    row = match self.name_field(&NameTarget::Group(group.id.clone()), cx) {
                        Some(field) => row.child(label.child(field)),
                        None => {
                            let toggle = key.clone();
                            let dragged = Dragged::Group { group_id: group.id.clone(), title: group.title.clone() };
                            row.on_drag(dragged, preview)
                                .child(
                                    label
                                        .child(div().flex_1().min_w_0().truncate().child(group.title.clone()))
                                        .when(collapsed, |l| l.child(count_label(contents, t.muted, Some(row_id.clone())).font_weight(FontWeight::NORMAL))),
                                )
                                .child(menu_button(row_id.clone(), &ws, MenuOf::Group(group.id.clone()), MenuShown::OnHover))
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_collapsed(toggle.clone(), cx)))
                        }
                    };
                    out.push(row.context_menu(menu(ws.clone(), MenuOf::Group(group.id.clone()))).into_any_element());
                    if !collapsed {
                        let naming_inside = self.naming.as_ref().is_some_and(|n| {
                            matches!(&n.target, NameTarget::NewCourse { group_id: Some(g) } | NameTarget::NewGroup { parent_id: Some(g) } if g == &group.id)
                        });
                        if children.is_empty() && !naming_inside {
                            // .tree-empty
                            out.push(
                                div()
                                    .pl(px((depth + 1) as f32 * INDENT + 38.))
                                    .pt(px(4.))
                                    .pb(px(6.))
                                    .text_size(px(12.))
                                    .text_color(t.muted)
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
        let t = palette::tokens(cx);
        let parent = parent.map(String::from);
        let targets = [NameTarget::NewCourse { group_id: parent.clone() }, NameTarget::NewGroup { parent_id: parent }];
        for target in targets {
            if let Some(field) = self.name_field(&target, cx) {
                let icon = if matches!(target, NameTarget::NewGroup { .. }) { IconName::Folders } else { IconName::Folder };
                out.push(
                    h_flex()
                        .gap(px(6.))
                        .pl(px(depth as f32 * INDENT + 16.))
                        .pr_1()
                        .pt(px(4.))
                        .pb(px(6.))
                        .child(Icon::new(icon).size(px(15.)).text_color(t.muted))
                        .child(field)
                        .into_any_element(),
                );
            }
        }
    }

    fn render_shelf(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = palette::tokens(cx);
        let m = es_i18n::msg();
        let ws = cx.entity().downgrade();
        // .lib-main / .lib-pane
        let content = v_flex().w_full().max_w(px(1200.)).mx_auto().px(px(32.)).pt(px(24.)).pb(px(40.));
        let uploading = (!self.uploading.is_empty()).then(|| {
            v_flex().gap_1().mb(px(8.)).children(
                self.uploading.iter().map(|name| div().text_size(px(13.)).text_color(t.muted).child((m.organize.uploading)(name))),
            )
        });
        let pane = match self.shelf.clone() {
            Shelf::Uncategorized => {
                let in_courses: HashSet<&str> = self.courses().iter().flat_map(|c| c.doc_ids.iter().map(String::as_str)).collect();
                let docs: Vec<DocMeta> = self.docs().iter().filter(|d| !in_courses.contains(d.id.as_str())).cloned().collect();
                let empty = if self.docs().is_empty() && self.courses().is_empty() { m.org.no_docs_yet } else { m.org.uncategorized_empty };
                content
                    .child(crumb(Vec::new(), &t))
                    .child(
                        pane_head(IconName::Inbox, div().child(m.org.uncategorized).into_any_element(), &t).child(
                            ghost_button("shelf-upload", IconName::Upload, m.organize.upload_pdf, &t)
                                .on_click(cx.listener(|this, _, window, cx| this.act(Act::Upload(None), window, cx))),
                        ),
                    )
                    .child(div().h(px(16.)))
                    .children(uploading)
                    .child(if docs.is_empty() {
                        pane_empty("shelf-empty", empty, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.act(Act::Upload(None), window, cx)))
                            .into_any_element()
                    } else {
                        lecture_list(docs.iter().map(|d| self.lecture_row(d, None, cx)).collect(), &t).into_any_element()
                    })
            }
            Shelf::Course(id) => {
                let Some(course) = self.courses().iter().find(|c| c.id == id).cloned() else { return content };
                let path: Vec<String> =
                    group_path(&self.lib.layout, &LayoutItem::Course(course.id.clone())).iter().map(|g| g.title.clone()).collect();
                let count = self.lecture_count(&course);
                let title = match self.name_field(&NameTarget::Course(course.id.clone()), cx) {
                    Some(field) => div().flex_1().min_w_0().child(field).into_any_element(),
                    None => div().min_w_0().truncate().child(course.title.clone()).into_any_element(),
                };
                let (upload, unit) = (course.id.clone(), course.id.clone());
                let (summary_id, summary_name) = (course.id.clone(), crate::workspace::markdown_name(&course.title, "COURSE.md"));
                let mut pane = content
                    .child(crumb(path, &t))
                    .child(
                        pane_head(IconName::Folder, title, &t)
                            .child(
                                ghost_button("shelf-course-md", IconName::FileText, "COURSE.md", &t)
                                    .tooltip(crate::notes::ui::tip(es_i18n::msg().main.course_file_title))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let id = summary_id.clone();
                                        this.open_markdown(move |c| c.course_markdown(&id), summary_name.clone(), window, cx)
                                    })),
                            )
                            .child(
                                ghost_button("shelf-upload", IconName::Plus, m.organize.add_lecture, &t)
                                    .on_click(cx.listener(move |this, _, window, cx| this.act(Act::Upload(Some(upload.clone())), window, cx))),
                            )
                            .child(
                                ghost_button("shelf-add-unit", IconName::ListPlus, m.organize.add_unit, &t)
                                    .on_click(cx.listener(move |this, _, window, cx| this.act(Act::NewUnit(unit.clone()), window, cx))),
                            )
                            .child(
                                Button::new("shelf-course-menu")
                                    .outline()
                                    .w(px(30.))
                                    .h(px(30.))
                                    .icon(Icon::new(IconName::Ellipsis))
                                    .dropdown_menu(menu(ws.clone(), MenuOf::Course(course.id.clone()))),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(10.))
                            .mt(px(6.))
                            .mb(px(16.))
                            .text_size(px(13.))
                            .text_color(t.muted)
                            .child((m.org.lecture_count)(count))
                            .child(self.course_badges(&course, &t)),
                    )
                    .children(uploading);
                // Numbers follow the course order (Course.doc_ids), across its sections.
                let number = |doc_id: &str| course.doc_ids.iter().filter(|id| self.doc(id).is_some()).position(|id| id == doc_id).map(|i| i + 1);
                let rows = |ids: &[String], this: &Self, cx: &mut Context<Self>| -> Vec<AnyElement> {
                    ids.iter().filter_map(|id| this.doc(id).cloned()).map(|d| this.lecture_row(&d, number(&d.id), cx)).collect()
                };
                let loose_rows = rows(&loose_doc_ids(&course.doc_ids, &course.units), self, cx);
                let new_unit = self.name_field(&NameTarget::NewUnit { course_id: course.id.clone() }, cx);
                if count == 0 && course.units.is_empty() && self.uploading.is_empty() && new_unit.is_none() {
                    let upload = course.id.clone();
                    pane = pane.child(
                        pane_empty("shelf-empty", m.org.course_empty, &t)
                            .on_click(cx.listener(move |this, _, window, cx| this.act(Act::Upload(Some(upload.clone())), window, cx))),
                    );
                }
                let loose = !loose_rows.is_empty();
                if loose {
                    pane = pane.child(lecture_list(loose_rows, &t));
                }
                for (i, unit) in course.units.iter().enumerate() {
                    let unit_rows = rows(&unit.doc_ids, self, cx);
                    pane = pane.child(self.unit_section(&course, unit, unit_rows, i == 0 && !loose, cx));
                }
                if let Some(field) = new_unit {
                    let top = if course.units.is_empty() && !loose { 4. } else { 24. };
                    pane = pane.child(
                        h_flex().gap(px(6.)).pt(px(top)).pb(px(8.)).child(Icon::new(IconName::ListPlus).size(px(15.)).text_color(t.muted)).child(field),
                    );
                }
                pane
            }
        };
        let dir = self.health.library_dir.clone();
        pane.when(!dir.is_empty(), |pane| {
            // .library-path
            pane.child(
                h_flex()
                    .mt(px(28.))
                    .justify_center()
                    .flex_wrap()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(es_i18n::msg().org.stored_at)
                    .child(div().text_size(px(11.)).font_family(cx.theme().mono_font_family.clone()).child(dir)),
            )
        })
    }

    /// .course-badges: 정리본 n/total, then what is under way.
    fn course_badges(&self, course: &Course, t: &Tokens) -> impl IntoElement {
        let m = es_i18n::msg();
        let lectures: Vec<&DocMeta> = course.doc_ids.iter().filter_map(|id| self.doc(id)).collect();
        let count = |f: &dyn Fn(&DocMeta) -> bool| lectures.iter().filter(|d| f(d)).count();
        let ready = count(&|d| d.digest_status == "ready");
        let running = count(&|d| d.digest_status == "running");
        let processing = count(&|d| d.status == "processing");
        let failed = count(&|d| d.status == "error");
        let all = !lectures.is_empty() && ready == lectures.len();
        h_flex()
            .gap(px(4.))
            .when(!lectures.is_empty(), |b| {
                let (bg, fg) = if all { (t.ok_soft, t.ok) } else { (t.surface_3, t.text_2) };
                b.child(pill((m.org.summary_digests)(ready, lectures.len()), bg, fg, all.then_some(IconName::Check)))
            })
            .when(running > 0, |b| b.child(pill((m.org.summary_running)(running), t.accent_soft, t.accent, Some(IconName::Hourglass))))
            .when(processing > 0, |b| b.child(pill((m.org.summary_converting)(processing), t.accent_soft, t.accent, None)))
            .when(failed > 0, |b| b.child(pill((m.org.summary_failed)(failed), t.warn_soft, t.warn, Some(IconName::TriangleAlert))))
            .when(!self.uploading.is_empty(), |b| b.child(pill((m.org.summary_uploading)(self.uploading.len()), t.accent_soft, t.accent, None)))
    }

    fn unit_section(&self, course: &Course, unit: &CourseUnit, rows: Vec<AnyElement>, first: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = palette::tokens(cx);
        let m = es_i18n::msg();
        let ws = cx.entity().downgrade();
        let key = collapse_key::unit(&course.id, &unit.id);
        let collapsed = self.is_collapsed(&key);
        let count = rows.len();
        let toggle = key.clone();
        let header_id = SharedString::from(format!("unit-{}-{}", course.id, unit.id));
        let chevron = Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(15.)).text_color(t.muted);
        let field = self.name_field(&NameTarget::Unit { course_id: course.id.clone(), unit_id: unit.id.clone() }, cx);
        // .unit-row
        let header = h_flex().id(header_id.clone()).group(header_id.clone()).gap(px(6.)).min_h(px(30.)).rounded(px(8.)).child(grip(&header_id, 22., &t));
        let mut header = droppable(header, Row::Unit(course.id.clone(), unit.id.clone()), self, cx);
        let hover = t.surface_2;
        header = match field {
            Some(field) => header.child(chevron).child(div().flex_1().child(field)),
            None => header
                .on_drag(Dragged::Unit { course_id: course.id.clone(), unit_id: unit.id.clone(), title: unit.title.clone() }, preview)
                .cursor_pointer()
                .child(
                    h_flex()
                        .flex_none()
                        .max_w(relative(0.7))
                        .min_w_0()
                        .gap(px(6.))
                        .pl(px(2.))
                        .pr(px(6.))
                        .py(px(2.))
                        .rounded(px(6.))
                        .group_hover(header_id.clone(), move |s| s.bg(hover))
                        .child(chevron)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if collapsed { t.muted } else { t.text })
                                .child(unit.title.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .px(px(7.))
                        .py(px(1.))
                        .rounded_full()
                        .bg(t.surface_3)
                        .text_color(t.muted)
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(count.to_string()),
                )
                .child(div().flex_1().h(px(1.)).ml(px(8.)).bg(t.border))
                .child(div().mr(px(8.)).child(menu_button(header_id.clone(), &ws, MenuOf::Unit(course.id.clone(), unit.id.clone()), MenuShown::Always)))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_collapsed(toggle.clone(), cx))),
        };
        v_flex()
            // .unit-head
            .child(div().pt(px(if first { 4. } else { 24. })).pb(px(8.)).child(header.context_menu(menu(ws, MenuOf::Unit(course.id.clone(), unit.id.clone())))))
            .when(!collapsed, |s| {
                if rows.is_empty() {
                    // .unit-empty
                    s.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .min_h(px(64.))
                            .border(px(1.5))
                            .border_dashed()
                            .border_color(t.border)
                            .rounded(px(12.))
                            .text_size(px(13.))
                            .text_color(t.muted)
                            .child(m.org.unit_empty),
                    )
                } else {
                    s.child(lecture_list(rows, &t))
                }
            })
    }

    fn lecture_row(&self, doc: &DocMeta, number: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let t = palette::tokens(cx);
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
        // .lecture-thumb: the first slide, else what is happening.
        let thumb = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .w(px(THUMB.0))
            .h(px(THUMB.1))
            .rounded(px(5.))
            .overflow_hidden()
            .border_1()
            .border_color(t.border)
            .bg(t.surface_3)
            .text_color(t.muted)
            .map(|th| {
                if ready {
                    let url = self.client.url(&slide_path::thumb(&doc.id, doc.deck_rev.unwrap_or(0), 1));
                    th.child(img(url).size_full().object_fit(ObjectFit::Cover))
                } else if doc.status == "error" {
                    th.child(Icon::new(IconName::TriangleAlert).size(px(16.)))
                } else {
                    th.child(Icon::new(IconName::Hourglass).size(px(16.)))
                }
            });
        let digest = match doc.digest_status.as_str() {
            "ready" => Some((m.org.digest_ready, t.ok_soft, t.ok)),
            "running" => Some((m.org.digest_running, t.accent_soft, t.accent)),
            "error" | "aborted" => Some((m.org.digest_partial, t.warn_soft, t.warn)),
            _ => None,
        };
        let progress = (doc.status == "processing").then(|| {
            if doc.page_count == 0 { m.org.analyzing_pdf.to_string() } else { (m.org.converting_slides)(doc.progress, doc.page_count) }
        });
        let field = self.name_field(&NameTarget::Lecture(doc.id.clone()), cx);
        let renaming = field.is_some();
        let title = match field {
            Some(field) => field,
            None => div().min_w_0().truncate().child(doc.title.clone()).into_any_element(),
        };
        let row_id = SharedString::from(format!("lecture-{}", doc.id));
        let id = doc.id.clone();
        let (hover_bg, hover_border) = (t.surface_2, t.border);
        let row = h_flex().id(row_id.clone()).group(row_id.clone());
        droppable(row, Row::Lecture(doc.id.clone()), self, cx)
            .when(!renaming, |row| row.on_drag(Dragged::Lecture { doc_id: doc.id.clone(), title: doc.title.clone() }, preview))
            // .lib-pane .lecture-row
            .gap(px(2.))
            .pl(px(2.))
            .pr(px(10.))
            .py(px(6.))
            .child(grip(&row_id, 22., &t))
            .child(
                // .lecture-open
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(14.))
                    .px(px(6.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(transparent_black())
                    .when(ready && !renaming, |open| {
                        open.cursor_pointer().group_hover(row_id.clone(), move |s| s.bg(hover_bg).border_color(hover_border))
                    })
                    .child(thumb)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .when_some(number, |l, n| l.child(div().flex_none().mr(px(5.)).text_color(t.muted).child(format!("{n}."))))
                                    .child(title),
                            )
                            .child(div().text_size(px(12.)).text_color(t.muted).child(sub))
                            .when_some(progress, |c, p| c.child(div().text_size(px(12.)).text_color(t.muted).child(p)))
                            .when(doc.status == "error", |c| {
                                c.child(div().text_size(px(12.)).text_color(t.danger).child(doc.error.clone().unwrap_or_else(|| m.org.processing_error.to_string())))
                            }),
                    )
                    .when_some(digest, |open, (label, bg, fg)| open.child(pill(label, bg, fg, None))),
            )
            .child(menu_button(row_id, &ws, MenuOf::Lecture(doc.id.clone()), MenuShown::Always))
            .when(!renaming, |row| row.on_click(cx.listener(move |this, _, window, cx| this.open_lecture(&id, window, cx))))
            .context_menu(menu(ws, MenuOf::Lecture(doc.id.clone())))
            .into_any_element()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum MenuShown {
    Always,
    /// While the pointer is on the row (the tree's rows: over the count, which then hides).
    OnHover,
}

/// The ⋯ of a row (`group`: the row's group name); a click on it opens the menu, not the row.
fn menu_button(group: SharedString, ws: &WeakEntity<Workspace>, of: MenuOf, shown: MenuShown) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("{group}-menu")))
        .flex_none()
        .when(shown == MenuShown::OnHover, |d| d.absolute().right(px(4.)).top(px(3.)).invisible().group_hover(group.clone(), |s| s.visible()))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            Button::new(SharedString::from(format!("{group}-menu-button")))
                .small()
                .ghost()
                .icon(Icon::new(IconName::Ellipsis))
                .dropdown_menu(menu(ws.clone(), of)),
        )
}

/// The ≡ a row is dragged by (any part of the row drags it): shown while the pointer is on the row.
fn grip(group: &SharedString, width: f32, t: &Tokens) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .justify_center()
        .w(px(width))
        .text_color(t.muted)
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .child(Icon::new(IconName::GripVertical).size(px(14.)))
}

/// ＋ 과목 / ＋ 그룹 beside the tree's heading (.lib-side-add).
fn side_add(id: &'static str, label: &'static str, t: &Tokens) -> Stateful<Div> {
    let accent = t.accent;
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(24.))
        .px(px(8.))
        .border_1()
        .border_color(t.border)
        .rounded(px(6.))
        .bg(t.surface)
        .text_color(t.text_2)
        .text_size(px(12.))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.border_color(accent).text_color(accent))
        .child(label)
}

/// .pane-crumb: the groups the course is in.
fn crumb(path: Vec<String>, t: &Tokens) -> impl IntoElement {
    div().min_h(px(18.)).mb(px(4.)).text_size(px(12.5)).text_color(t.muted).when(!path.is_empty(), |c| c.child(path.join(" › ")))
}

/// .pane-head: the icon, the name, then (as children) its buttons.
fn pane_head(icon: IconName, title: AnyElement, t: &Tokens) -> Div {
    h_flex()
        .gap(px(6.))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .mr(px(4.))
                .child(Icon::new(icon).size(px(22.)).text_color(t.accent))
                .child(div().min_w_0().flex_1().text_size(px(24.)).font_weight(FontWeight(750.)).text_color(t.text).child(title)),
        )
}

/// .pane-empty: a dashed box that picks PDFs.
fn pane_empty(id: &'static str, label: &'static str, t: &Tokens) -> Stateful<Div> {
    let accent = t.accent;
    h_flex()
        .id(id)
        .w_full()
        .justify_center()
        .gap(px(8.))
        .py(px(34.))
        .px(px(16.))
        .border(px(1.5))
        .border_dashed()
        .border_color(t.border_strong)
        .rounded(px(12.))
        .text_size(px(13.5))
        .text_color(t.muted)
        .cursor_pointer()
        .hover(move |s| s.border_color(accent).text_color(accent))
        .child(Icon::new(IconName::Upload).size(px(15.)))
        .child(label)
}

fn drop_highlight(cx: &App) -> impl Fn(StyleRefinement, &ExternalPaths, &mut Window, &mut App) -> StyleRefinement + 'static {
    let color = palette::tokens(cx).accent_soft;
    move |style, _, _, _| style.bg(color)
}

/// .tree-row: hover tint, the chosen one in the accent's soft color.
fn tree_row(id: impl Into<ElementId>, depth: usize, selected: bool, t: &Tokens) -> Stateful<Div> {
    let hover = t.surface_2;
    h_flex()
        .id(id)
        .gap(px(2.))
        .pl(px(depth as f32 * INDENT))
        .min_h(px(32.))
        .rounded(px(7.))
        .cursor_pointer()
        .when(selected, |r| r.bg(t.accent_soft))
        .when(!selected, |r| r.hover(move |s| s.bg(hover)))
}

/// .tree-select / .tree-toggle: chevron, icon, name, count.
fn tree_label(selected: bool, t: &Tokens) -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(6.))
        .h(px(32.))
        .pr(px(8.))
        .text_size(px(TREE_TEXT))
        .text_color(if selected { t.accent } else { t.text_2 })
        .when(selected, |l| l.font_weight(FontWeight::BOLD))
}

/// .tree-count (hidden under the ⋯ while the pointer is on the row).
fn count_label(text: String, color: Hsla, row: Option<SharedString>) -> Div {
    div()
        .flex_none()
        .pl(px(8.))
        .text_size(px(12.))
        .text_color(color)
        .when_some(row, |c, row| c.group_hover(row, |s| s.invisible()))
        .child(text)
}

/// .lecture-list: the white card, its rows ruled.
fn lecture_list(rows: Vec<AnyElement>, t: &Tokens) -> impl IntoElement {
    let mut list = v_flex().rounded(px(12.)).border_1().border_color(t.border).bg(t.surface).overflow_hidden();
    for (i, row) in rows.into_iter().enumerate() {
        list = list.child(div().when(i > 0, |d| d.border_t_1().border_color(t.border)).child(row));
    }
    list
}
