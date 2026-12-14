//! Organising the library (DESIGN §12, §18): new courses, groups and sections, renames, deletions, moving lectures,
//! uploading PDFs. Course, group and section changes go through the organizer queue (es_core::organizer, the web
//! client's store): they show at once and are undone, with a message, when the server refuses them. The menus, the
//! name fields and the confirmations call `Workspace::act`, which is also what the tests drive.

use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;

use es_core::layout::{LectureMove, UnitChange, UnitTarget, find_group, layout_entries};
use es_core::organizer::{Done, FailKind, Failure, Gone, Job, Move, Op};
use es_core::types::LayoutItem;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::palette::tokens;
use crate::workspace::{Load, Shelf, Workspace};

/// What a name field names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameTarget {
    NewCourse { group_id: Option<String> },
    NewGroup { parent_id: Option<String> },
    NewUnit { course_id: String },
    Course(String),
    Group(String),
    Unit { course_id: String, unit_id: String },
    Lecture(String),
}

/// The name field open in the library (one at a time).
pub struct Naming {
    pub target: NameTarget,
    pub input: Entity<InputState>,
    /// Enter was pressed while a syllable was being composed: saved once it is (the G1 spike's "B").
    enter_pending: bool,
    _subscription: Subscription,
}

/// Everything the library's menus and buttons do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    NewCourse(Option<String>),
    NewGroup(Option<String>),
    NewUnit(String),
    RenameCourse(String),
    RenameGroup(String),
    RenameUnit(String, String),
    RenameLecture(String),
    DeleteCourse(String),
    DeleteGroup(String),
    DeleteUnit(String, String),
    DeleteLecture(String),
    /// Into a course (None: 미분류), into a section of it.
    MoveLecture { doc_id: String, course_id: Option<String>, unit: UnitTarget },
    /// Pick PDFs to upload into a course (None: 미분류).
    Upload(Option<String>),
    /// 새 버전 올리기: pick the lecture's new PDF (versions.rs).
    NewVersion(String),
    /// 녹음 파일 올리기: pick audio or video files for the lecture (recording_bar.rs).
    UploadRecording(String),
    /// 정리본 N개 만들기: the course's ready lectures without one (asked first).
    MakeDigests(String),
}

/// A menu as it is opened (built then, from what the library shows then).
#[derive(Clone, Debug)]
pub enum MenuOf {
    Course(String),
    Group(String),
    Unit(String, String),
    Lecture(String),
}

/// A menu's line (the web's PopoverMenu): an item, the heading of the items after it, or the line between two sections.
#[derive(Clone)]
enum Entry {
    Item { label: String, act: Act, icon: Option<IconName>, hint: Option<String>, danger: bool },
    Heading(String),
    Separator,
}

fn item(icon: IconName, label: impl Into<String>, act: Act) -> Entry {
    Entry::Item { label: label.into(), act, icon: Some(icon), hint: None, danger: false }
}

fn hinted(icon: Option<IconName>, label: impl Into<String>, hint: impl Into<String>, act: Act) -> Entry {
    Entry::Item { label: label.into(), act, icon, hint: Some(hint.into()), danger: false }
}

/// A menu's last item: deleting (asks first).
fn delete(label: impl Into<String>, act: Act) -> Entry {
    Entry::Item { label: label.into(), act, icon: Some(IconName::Trash), hint: None, danger: true }
}

/// The sections one after another, a line between two; one without items is left out (with its heading).
fn sections(sections: Vec<Vec<Entry>>) -> Vec<Entry> {
    let mut out = Vec::new();
    for section in sections.into_iter().filter(|s| s.iter().any(|e| matches!(e, Entry::Item { .. }))) {
        if !out.is_empty() {
            out.push(Entry::Separator);
        }
        out.extend(section);
    }
    out
}

/// The builder of a menu (a dropdown or a right click) on `of`: the web's .popover-menu, 200 to 340 px wide.
pub fn menu(ws: WeakEntity<Workspace>, of: MenuOf) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, _, cx| {
        let entries = ws.read_with(cx, |w, _| w.menu_entries(&of)).unwrap_or_default();
        entries.iter().fold(menu.min_w(px(200.)).max_w(px(340.)), |menu, entry| menu.item(menu_item(&ws, entry)))
    }
}

/// An entry as the web draws it: a .popover-item (13 px, the icon before the label, a dimmed hint at the end, the
/// accent's soft color under the pointer) or a .popover-heading (11.5 px, bold, dimmed). The kit's item pads 8 px
/// a side; the web's pads 10, and its highlight covers the item's whole width.
fn menu_item(ws: &WeakEntity<Workspace>, entry: &Entry) -> PopupMenuItem {
    match entry {
        Entry::Separator => PopupMenuItem::separator(),
        Entry::Heading(text) => {
            let text = SharedString::from(text.clone());
            PopupMenuItem::element(move |_, cx| {
                div().px(px(2.)).pt(px(4.)).pb(px(2.)).text_size(px(11.5)).font_weight(FontWeight::BOLD).text_color(tokens(cx).muted).child(text.clone())
            })
            .disabled(true)
        }
        Entry::Item { label, act, icon, hint, danger } => {
            let (label, hint, icon, danger) = (SharedString::from(label.clone()), hint.clone().map(SharedString::from), *icon, *danger);
            let (ws, act) = (ws.clone(), act.clone());
            PopupMenuItem::element(move |_, cx| {
                let t = tokens(cx);
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .mx(px(-8.))
                    .px(px(10.))
                    .py(px(7.))
                    .gap(px(8.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .hover(|s| s.bg(t.accent_soft))
                    .when(danger, |d| d.text_color(t.danger))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .children(icon.map(|i| Icon::new(i).size(px(15.)).flex_none()))
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label.clone())),
                    )
                    .children(hint.clone().map(|h| {
                        div()
                            .ml_auto()
                            .pl(px(8.))
                            .flex_none()
                            // The web's 45 % of a 200 px menu's item.
                            .max_w(px(80.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .text_color(t.muted)
                            .child(h)
                    }))
            })
            .on_click(move |_, window, cx| {
                let _ = ws.update(cx, |w, cx| w.act(act.clone(), window, cx));
            })
        }
    }
}

/// 64 random bits for a section's id.
fn random_bits() -> impl FnMut() -> u64 {
    let state = RandomState::new();
    let mut n = 0u64;
    move || {
        n += 1;
        state.hash_one(n)
    }
}

impl Workspace {
    pub fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let m = es_i18n::msg();
        match act {
            Act::NewCourse(group_id) => {
                if let Some(g) = &group_id {
                    self.expand(es_core::layout::collapse_key::group(g));
                }
                self.start_naming(NameTarget::NewCourse { group_id }, "", m.organize.new_course_name, window, cx)
            }
            Act::NewGroup(parent_id) => {
                if let Some(g) = &parent_id {
                    self.expand(es_core::layout::collapse_key::group(g));
                }
                self.start_naming(NameTarget::NewGroup { parent_id }, "", m.organize.new_group_name, window, cx)
            }
            Act::NewUnit(course_id) => self.start_naming(NameTarget::NewUnit { course_id }, "", m.organize.new_unit_name, window, cx),
            Act::RenameCourse(id) => {
                let title = self.courses().iter().find(|c| c.id == id).map(|c| c.title.clone()).unwrap_or_default();
                self.start_naming(NameTarget::Course(id), &title, "", window, cx)
            }
            Act::RenameGroup(id) => {
                let title = find_group(&self.lib.layout, &id).map(|g| g.title.clone()).unwrap_or_default();
                self.start_naming(NameTarget::Group(id), &title, "", window, cx)
            }
            Act::RenameUnit(course_id, unit_id) => {
                let title = self.unit(&course_id, &unit_id).map(|u| u.title.clone()).unwrap_or_default();
                self.expand(es_core::layout::collapse_key::unit(&course_id, &unit_id));
                self.start_naming(NameTarget::Unit { course_id, unit_id }, &title, "", window, cx)
            }
            Act::RenameLecture(id) => {
                let title = self.doc(&id).map(|d| d.title.clone()).unwrap_or_default();
                self.start_naming(NameTarget::Lecture(id), &title, "", window, cx)
            }
            Act::DeleteCourse(id) => {
                let Some(course) = self.courses().iter().find(|c| c.id == id).cloned() else { return };
                let n = self.lecture_count(&course);
                let kept = if n > 0 { (m.organize.delete_course_kept)(n) } else { m.organize.delete_course_empty.to_string() };
                let op = Op::DeleteCourse { course_id: id };
                self.confirm((m.organize.delete_course_title)(&course.title), kept, m.organize.delete_course, window, cx, move |w, window, cx| {
                    w.organize(op.clone(), window, cx)
                });
            }
            Act::DeleteGroup(id) => {
                let Some(group) = find_group(&self.lib.layout, &id).cloned() else { return };
                let groups = group.items.iter().filter(|i| matches!(i, LayoutItem::Group(_))).count();
                let courses = group.items.len() - groups;
                let kept = if groups + courses > 0 { (m.organize.delete_group_kept)(groups, courses) } else { m.organize.delete_group_empty.to_string() };
                let op = Op::DeleteGroup { group_id: id };
                self.confirm((m.organize.delete_group_title)(&group.title), kept, m.organize.delete_group, window, cx, move |w, window, cx| {
                    w.organize(op.clone(), window, cx)
                });
            }
            Act::DeleteUnit(course_id, unit_id) => {
                let Some(course) = self.courses().iter().find(|c| c.id == course_id).cloned() else { return };
                let Some(at) = course.units.iter().position(|u| u.id == unit_id) else { return };
                let unit = &course.units[at];
                let above = at.checked_sub(1).map(|i| course.units[i].title.as_str());
                let n = unit.doc_ids.iter().filter(|d| self.doc(d).is_some()).count();
                let op = Op::Unit { course_id, change: UnitChange::Delete { unit_id } };
                self.confirm((m.organize.delete_unit_title)(&unit.title), (m.organize.delete_unit_kept)(n, above), m.organize.delete_unit, window, cx, move |w, window, cx| {
                    w.organize(op.clone(), window, cx)
                });
            }
            Act::DeleteLecture(id) => {
                let Some(doc) = self.doc(&id).cloned() else { return };
                self.confirm((m.organize.delete_lecture_title)(&doc.title), m.organize.delete_lecture_message.into(), m.organize.delete, window, cx, move |w, window, cx| {
                    w.delete_lecture(&id, window, cx)
                });
            }
            Act::MoveLecture { doc_id, course_id, unit } => {
                let mv = LectureMove { doc_id, course_id, before_doc_id: None, unit };
                self.organize(Op::Move(Move::Lecture(mv)), window, cx);
            }
            Act::Upload(course_id) => self.pick_and_upload(course_id, window, cx),
            Act::NewVersion(doc_id) => self.pick_new_version(doc_id, window, cx),
            Act::UploadRecording(doc_id) => self.pick_recording_files(doc_id, window, cx),
            Act::MakeDigests(course_id) => {
                let targets = self.lectures_without_digest(&course_id);
                if !targets.is_empty() {
                    self.digest_lectures(targets, window, cx);
                }
            }
        }
    }

    fn expand(&mut self, key: String) {
        if self.ui.server().collapsed.remove(&key) {
            self.ui.save();
        }
    }

    fn unit(&self, course_id: &str, unit_id: &str) -> Option<&es_api::CourseUnit> {
        self.courses().iter().find(|c| c.id == course_id)?.units.iter().find(|u| u.id == unit_id)
    }

    /// Queues a change of courses, groups or sections; it shows at once.
    pub fn organize(&mut self, op: Op, window: &mut Window, cx: &mut Context<Self>) {
        self.organizer.enqueue(op);
        self.sync_library();
        self.run_queue(window, cx);
        cx.notify();
    }

    /// Sends the change whose turn it is, on the background executor; then the next one.
    pub(crate) fn run_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Job { id, op, mut confirmed }) = self.organizer.next_job() else { return };
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (confirmed, op, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = es_core::organizer::run(&mut confirmed, &op, &*client);
                    (confirmed, op, result)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.organizer.finish(id, confirmed, result.is_err());
                match result {
                    Ok(Done::Course(course)) => this.choose_shelf(Shelf::Course(course.id), cx),
                    Ok(_) => {}
                    Err(failure) if op != Op::Refresh => {
                        let text = (es_i18n::msg().organize.failed)(fail_text(op.fail_kind()), &failure_text(&failure));
                        crate::toast::error(text, cx);
                    }
                    Err(_) => {}
                }
                this.sync_library();
                this.run_queue(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn start_naming(&mut self, target: NameTarget, initial: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder.to_string()).default_value(initial.to_string()));
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        let subscription = cx.subscribe_in(&input, window, |this, state, event: &InputEvent, window, cx| {
            let composing = state.read(cx).is_composing();
            match event {
                InputEvent::PressEnter { .. } if composing => {
                    if let Some(naming) = &mut this.naming {
                        naming.enter_pending = true;
                    }
                }
                InputEvent::PressEnter { .. } => this.commit_naming(window, cx),
                InputEvent::Change if !composing && this.naming.as_ref().is_some_and(|n| n.enter_pending) => this.commit_naming(window, cx),
                InputEvent::Blur => this.commit_naming(window, cx),
                _ => {}
            }
        });
        self.naming = Some(Naming { target, input, enter_pending: false, _subscription: subscription });
        cx.notify();
    }

    pub fn cancel_naming(&mut self, cx: &mut Context<Self>) {
        if self.naming.take().is_some() {
            cx.notify();
        }
    }

    /// Saves what the name field holds (nothing when it is empty or unchanged).
    pub fn commit_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(naming) = self.naming.take() else { return };
        cx.notify();
        let title = naming.input.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        match naming.target {
            NameTarget::NewCourse { group_id } => self.organize(Op::CreateCourse { title, group_id }, window, cx),
            NameTarget::NewGroup { parent_id } => self.organize(Op::CreateGroup { title, course_ids: Vec::new(), parent_id }, window, cx),
            NameTarget::NewUnit { course_id } => {
                if self.organizer.create_unit(&course_id, &title, random_bits()).is_some() {
                    self.sync_library();
                    self.run_queue(window, cx);
                }
            }
            NameTarget::Course(id) => {
                if self.courses().iter().any(|c| c.id == id && c.title != title) {
                    self.organize(Op::RenameCourse { course_id: id, title }, window, cx);
                }
            }
            NameTarget::Group(id) => {
                if find_group(&self.lib.layout, &id).is_some_and(|g| g.title != title) {
                    self.organize(Op::RenameGroup { group_id: id, title }, window, cx);
                }
            }
            NameTarget::Unit { course_id, unit_id } => {
                if self.unit(&course_id, &unit_id).is_some_and(|u| u.title != title) {
                    self.organize(Op::Unit { course_id, change: UnitChange::Rename { unit_id, title } }, window, cx);
                }
            }
            NameTarget::Lecture(id) => self.rename_lecture(id, title, window, cx),
        }
    }

    /// The name field, when it is open for `target`.
    pub(crate) fn name_field(&self, target: &NameTarget, cx: &mut Context<Self>) -> Option<AnyElement> {
        let naming = self.naming.as_ref().filter(|n| &n.target == target)?;
        Some(
            div()
                .flex_1()
                .min_w_0()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let composing = this.naming.as_ref().is_some_and(|n| n.input.read(cx).is_composing());
                    if event.keystroke.key == "escape" && !composing {
                        this.cancel_naming(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(Input::new(&naming.input).small())
                .into_any_element(),
        )
    }

    pub fn rename_lecture(&mut self, doc_id: String, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc(&doc_id) else { return };
        if doc.title == title {
            return;
        }
        let old = doc.title.clone();
        self.set_doc_title(&doc_id, &title);
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.rename_doc(&doc_id, &title).map_err(|e| (doc_id, e)) }).await;
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(doc) => this.set_doc_title(&doc.id, &doc.title),
                    Err((doc_id, e)) => {
                        this.set_doc_title(&doc_id, &old);
                        let m = es_i18n::msg();
                        crate::toast::error((m.organize.failed)(m.organize.fail.rename_lecture, &e.to_string()), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_doc_title(&mut self, doc_id: &str, title: &str) {
        if let Load::Ready(docs) = &mut self.lib.docs
            && let Some(doc) = docs.iter_mut().find(|d| d.id == doc_id)
        {
            doc.title = title.to_string();
        }
    }

    /// Deletes a lecture (no question: `Act::DeleteLecture` asks first).
    pub fn delete_lecture(&mut self, doc_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let id = doc_id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn({
                let id = id.clone();
                async move { client.delete_doc(&id) }
            });
            let result = result.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        if let Load::Ready(docs) = &mut this.lib.docs {
                            docs.retain(|d| d.id != id);
                        }
                        // The server took it out of its course too.
                        this.organize(Op::Refresh, window, cx);
                    }
                    Err(e) => {
                        let m = es_i18n::msg();
                        crate::toast::error((m.organize.failed)(m.organize.fail.delete_lecture, &e.to_string()), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The question before a deletion; `then` when the answer is yes.
    fn confirm(
        &mut self,
        title: String,
        description: String,
        ok: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) {
        let ws = cx.entity().downgrade();
        crate::palette::confirm_deletion(window, cx, title, description, ok, move |window, cx| {
            let _ = ws.update(cx, |w, cx| then(w, window, cx));
        });
    }

    pub fn pick_and_upload(&mut self, course_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(es_i18n::msg().organize.pick_pdfs.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.upload_files(paths, course_id, window, cx));
        })
        .detach();
    }

    /// Uploads lecture PDFs (picked or dropped) into a course (None: 미분류), each on its own.
    pub fn upload_files(&mut self, paths: Vec<PathBuf>, course_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let m = es_i18n::msg();
        for path in paths {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !name.to_lowercase().ends_with(".pdf") || !path.is_file() {
                crate::toast::error((m.organize.not_pdf)(&name), cx);
                continue;
            }
            self.uploading.push(name.clone());
            let (client, course) = (self.client.clone(), course_id.clone());
            cx.spawn_in(window, async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn({
                        let name = name.clone();
                        async move {
                            let pdf = std::fs::read(&path).map_err(|e| e.to_string())?;
                            client.upload_doc(pdf, &name, course.as_deref()).map_err(|e| e.to_string())
                        }
                    })
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(at) = this.uploading.iter().position(|n| n == &name) {
                        this.uploading.remove(at);
                    }
                    match result {
                        Ok(doc) => {
                            if let Some(course) = &doc.course_id {
                                this.organizer.add_lecture_locally(course, &doc.id);
                                this.sync_library();
                            }
                            if let Load::Ready(docs) = &mut this.lib.docs {
                                docs.push(doc);
                            }
                            this.poll_processing(window, cx);
                        }
                        Err(e) => crate::toast::error((es_i18n::msg().organize.upload_failed)(&name, &e), cx),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// What a menu's items do (as the menu would show them now).
    pub fn menu_acts(&self, of: &MenuOf) -> Vec<Act> {
        self.menu_entries(of)
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item { act, .. } => Some(act),
                Entry::Heading(_) | Entry::Separator => None,
            })
            .collect()
    }

    /// The menus as the web's (LibraryPanes, LibraryTree, CourseUnits, LectureRow).
    fn menu_entries(&self, of: &MenuOf) -> Vec<Entry> {
        let m = es_i18n::msg();
        let o = &m.organize;
        match of {
            MenuOf::Course(id) => {
                let missing = self.lectures_without_digest(id).len();
                let digests = (missing > 0 && self.llm_choice().is_some())
                    .then(|| hinted(Some(IconName::NotebookPen), (o.make_digests)(missing), o.make_digests_hint, Act::MakeDigests(id.clone())));
                sections(vec![
                    [item(IconName::Pencil, o.rename, Act::RenameCourse(id.clone()))].into_iter().chain(digests).collect(),
                    vec![delete(o.delete_course, Act::DeleteCourse(id.clone()))],
                ])
            }
            MenuOf::Group(id) => sections(vec![
                vec![
                    item(IconName::Folder, o.group_add_course, Act::NewCourse(Some(id.clone()))),
                    item(IconName::FolderPlus, o.group_add_group, Act::NewGroup(Some(id.clone()))),
                    item(IconName::Pencil, o.rename, Act::RenameGroup(id.clone())),
                ],
                vec![delete(o.delete_group, Act::DeleteGroup(id.clone()))],
            ]),
            MenuOf::Unit(course_id, unit_id) => sections(vec![
                vec![item(IconName::Pencil, o.rename, Act::RenameUnit(course_id.clone(), unit_id.clone()))],
                vec![delete(o.delete_unit, Act::DeleteUnit(course_id.clone(), unit_id.clone()))],
            ]),
            MenuOf::Lecture(doc_id) => self.lecture_menu(doc_id),
        }
    }

    /// A course's ready lectures without a finished (or running) 정리본: their summaries are missing from the course
    /// context.
    pub(crate) fn lectures_without_digest(&self, course_id: &str) -> Vec<(String, String)> {
        let Some(course) = self.courses().iter().find(|c| c.id == course_id) else { return Vec::new() };
        course
            .doc_ids
            .iter()
            .filter_map(|id| self.doc(id))
            .filter(|d| d.status == "ready" && d.digest_status != "ready" && d.digest_status != "running")
            .map(|d| (d.id.clone(), d.title.clone()))
            .collect()
    }

    fn lecture_menu(&self, doc_id: &str) -> Vec<Entry> {
        let m = es_i18n::msg();
        let o = &m.organize;
        let Some(doc) = self.doc(doc_id) else { return Vec::new() };
        let ready = doc.status == "ready";
        let course = self.courses().iter().find(|c| c.doc_ids.iter().any(|d| d == doc_id));
        let mv = |course_id: Option<&str>, unit: UnitTarget| Act::MoveLecture { doc_id: doc_id.to_string(), course_id: course_id.map(Into::into), unit };
        let mut own = vec![item(IconName::Pencil, o.rename, Act::RenameLecture(doc_id.to_string()))];
        if ready {
            own.push(hinted(Some(IconName::Mic), o.upload_recording, o.upload_recording_hint, Act::UploadRecording(doc_id.to_string())));
            own.push(hinted(Some(IconName::FileUp), m.versions.menu, m.versions.menu_hint, Act::NewVersion(doc_id.to_string())));
        }
        let out_of_course = match course {
            Some(_) => vec![hinted(None, o.remove_from_course, o.remove_from_course_hint, mv(None, UnitTarget::Auto))],
            None => Vec::new(),
        };
        let mut units = Vec::new();
        if let Some(course) = course
            && !course.units.is_empty()
        {
            let current = course.units.iter().find(|u| u.doc_ids.iter().any(|d| d == doc_id)).map(|u| u.id.clone());
            units.push(Entry::Heading(o.move_to_unit.into()));
            units.extend(
                course
                    .units
                    .iter()
                    .filter(|u| Some(&u.id) != current.as_ref())
                    .map(|u| item(IconName::ListTree, u.title.clone(), mv(Some(&course.id), UnitTarget::Unit(u.id.clone())))),
            );
            if current.is_some() {
                units.push(hinted(None, o.remove_from_unit, o.remove_from_unit_hint, mv(Some(&course.id), UnitTarget::Loose)));
            }
        }
        let mut courses = vec![Entry::Heading(o.move_to_course.into())];
        courses.extend(layout_entries(&self.lib.layout, self.courses()).iter().filter(|e| Some(&e.course.id) != course.map(|c| &c.id)).map(|e| {
            let path = e.path.iter().map(|g| g.title.as_str()).collect::<Vec<_>>().join(" › ");
            let act = mv(Some(&e.course.id), UnitTarget::Auto);
            match path.is_empty() {
                true => item(IconName::Folder, e.course.title.clone(), act),
                false => hinted(Some(IconName::Folder), e.course.title.clone(), path, act),
            }
        }));
        let removal = match doc.status == "processing" {
            true => Vec::new(),
            false => vec![delete(o.delete, Act::DeleteLecture(doc_id.to_string()))],
        };
        sections(vec![own, out_of_course, units, courses, removal])
    }
}

fn fail_text(kind: FailKind) -> &'static str {
    let f = &es_i18n::msg().organize.fail;
    match kind {
        FailKind::UncategorizeLecture => f.uncategorize_lecture,
        FailKind::MoveLecture => f.move_lecture,
        FailKind::MoveCourse => f.move_course,
        FailKind::MoveGroup => f.move_group,
        FailKind::RenameCourse => f.rename_course,
        FailKind::RenameGroup => f.rename_group,
        FailKind::DeleteCourse => f.delete_course,
        FailKind::DeleteGroup => f.delete_group,
        FailKind::CreateCourse => f.create_course,
        FailKind::CreateGroup => f.create_group,
        FailKind::MoveUnit => f.move_unit,
        FailKind::CreateUnit => f.create_unit,
        FailKind::RenameUnit => f.rename_unit,
        FailKind::DeleteUnit => f.delete_unit,
        FailKind::Refresh => f.refresh,
    }
}

fn failure_text(failure: &Failure<es_api::ApiError>) -> String {
    let o = &es_i18n::msg().organize;
    match failure {
        Failure::Api(es_api::ApiError::Status { status: 409, .. }) => o.conflict.to_string(),
        Failure::Api(e) => e.to_string(),
        Failure::Gone(Gone::TargetCourse) => o.gone.target_course.into(),
        Failure::Gone(Gone::Course) => o.gone.course.into(),
        Failure::Gone(Gone::TargetGroup) => o.gone.target_group.into(),
        Failure::Gone(Gone::Group) => o.gone.group.into(),
        Failure::Gone(Gone::Unit) => o.gone.unit.into(),
    }
}
