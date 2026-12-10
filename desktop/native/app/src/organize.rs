//! Organising the library (DESIGN §12, §18): new courses, groups and sections, renames, deletions, moving lectures,
//! uploading PDFs. Course, group and section changes go through the organizer queue (es_core::organizer, the web
//! client's store): they show at once and are undone, with a message, when the server refuses them. The menus, the
//! name fields and the confirmations call `Workspace::act`, which is also what the tests drive.

use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::rc::Rc;

use es_core::layout::{LectureMove, UnitChange, UnitTarget, find_group, layout_entries};
use es_core::organizer::{Done, FailKind, Failure, Gone, Job, Move, Op};
use es_core::types::LayoutItem;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::Sizable;
use gpui_kit::*;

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
}

/// A menu as it is opened (built then, from what the library shows then).
#[derive(Clone, Debug)]
pub enum MenuOf {
    Course(String),
    Group(String),
    Unit(String, String),
    Lecture(String),
}

#[derive(Clone)]
enum Entry {
    Item { label: String, act: Act, danger: bool },
    Separator,
    Sub { label: String, items: Vec<Entry> },
}

fn item(label: impl Into<String>, act: Act) -> Entry {
    Entry::Item { label: label.into(), act, danger: false }
}

/// The builder of a menu (a dropdown or a right click) on `of`.
pub fn menu(ws: WeakEntity<Workspace>, of: MenuOf) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let entries = ws.read_with(cx, |w, _| w.menu_entries(&of)).unwrap_or_default();
        entries.iter().fold(menu, |menu, entry| add_entry(menu, &ws, entry, window, cx))
    }
}

fn add_entry(menu: PopupMenu, ws: &WeakEntity<Workspace>, entry: &Entry, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    match entry {
        Entry::Item { label, act, danger } => {
            let (ws, act) = (ws.clone(), act.clone());
            let mut item = PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                let _ = ws.update(cx, |w, cx| w.act(act.clone(), window, cx));
            });
            if *danger {
                item = item.danger();
            }
            menu.item(item)
        }
        Entry::Separator => menu.separator(),
        Entry::Sub { label, items } => {
            let (ws, items) = (ws.clone(), items.clone());
            menu.submenu(label.clone(), window, cx, move |m, window, cx| items.iter().fold(m, |m, e| add_entry(m, &ws, e, window, cx)))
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
                        window.push_notification(Notification::error(text), cx);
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
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(doc) => this.set_doc_title(&doc.id, &doc.title),
                    Err((doc_id, e)) => {
                        this.set_doc_title(&doc_id, &old);
                        let m = es_i18n::msg();
                        window.push_notification(Notification::error((m.organize.failed)(m.organize.fail.rename_lecture, &e.to_string())), cx);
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
                        window.push_notification(Notification::error((m.organize.failed)(m.organize.fail.delete_lecture, &e.to_string())), cx);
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
        let then = Rc::new(then);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (ws, then) = (ws.clone(), then.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(ok)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = ws.update(cx, |w, cx| then(w, window, cx));
                    true
                })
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
                window.push_notification(Notification::warning((m.organize.not_pdf)(&name)), cx);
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
                        Err(e) => window.push_notification(Notification::error((es_i18n::msg().organize.upload_failed)(&name, &e)), cx),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// What a menu's items do, its submenus' included (as the menu would show them now).
    pub fn menu_acts(&self, of: &MenuOf) -> Vec<Act> {
        fn walk(entries: &[Entry], out: &mut Vec<Act>) {
            for entry in entries {
                match entry {
                    Entry::Item { act, .. } => out.push(act.clone()),
                    Entry::Sub { items, .. } => walk(items, out),
                    Entry::Separator => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.menu_entries(of), &mut out);
        out
    }

    fn menu_entries(&self, of: &MenuOf) -> Vec<Entry> {
        let m = es_i18n::msg();
        let o = &m.organize;
        match of {
            MenuOf::Course(id) => vec![
                item(o.rename, Act::RenameCourse(id.clone())),
                item(o.add_unit, Act::NewUnit(id.clone())),
                item(o.upload_pdf, Act::Upload(Some(id.clone()))),
                Entry::Separator,
                Entry::Item { label: o.delete_course.into(), act: Act::DeleteCourse(id.clone()), danger: true },
            ],
            MenuOf::Group(id) => vec![
                item(o.group_add_course, Act::NewCourse(Some(id.clone()))),
                item(o.group_add_group, Act::NewGroup(Some(id.clone()))),
                item(o.rename, Act::RenameGroup(id.clone())),
                Entry::Separator,
                Entry::Item { label: o.delete_group.into(), act: Act::DeleteGroup(id.clone()), danger: true },
            ],
            MenuOf::Unit(course_id, unit_id) => vec![
                item(o.rename, Act::RenameUnit(course_id.clone(), unit_id.clone())),
                Entry::Separator,
                Entry::Item { label: o.delete_unit.into(), act: Act::DeleteUnit(course_id.clone(), unit_id.clone()), danger: true },
            ],
            MenuOf::Lecture(doc_id) => self.lecture_menu(doc_id),
        }
    }

    fn lecture_menu(&self, doc_id: &str) -> Vec<Entry> {
        let o = &es_i18n::msg().organize;
        let Some(doc) = self.doc(doc_id) else { return Vec::new() };
        let processing = doc.status == "processing";
        let course = self.courses().iter().find(|c| c.doc_ids.iter().any(|d| d == doc_id));
        let mv = |course_id: Option<&str>, unit: UnitTarget| Act::MoveLecture { doc_id: doc_id.to_string(), course_id: course_id.map(Into::into), unit };
        let mut entries = Vec::new();
        if !processing {
            entries.push(item(o.rename, Act::RenameLecture(doc_id.to_string())));
        }
        if let Some(course) = course
            && !course.units.is_empty()
        {
            let current = course.units.iter().find(|u| u.doc_ids.iter().any(|d| d == doc_id)).map(|u| u.id.clone());
            let mut units: Vec<Entry> = course
                .units
                .iter()
                .filter(|u| Some(&u.id) != current.as_ref())
                .map(|u| item(u.title.clone(), mv(Some(&course.id), UnitTarget::Unit(u.id.clone()))))
                .collect();
            if current.is_some() {
                units.push(Entry::Separator);
                units.push(item(o.remove_from_unit, mv(Some(&course.id), UnitTarget::Loose)));
            }
            entries.push(Entry::Sub { label: o.move_to_unit.into(), items: units });
        }
        let targets: Vec<Entry> = layout_entries(&self.lib.layout, self.courses())
            .iter()
            .filter(|e| Some(&e.course.id) != course.map(|c| &c.id))
            .map(|e| item(e.label(), mv(Some(&e.course.id), UnitTarget::Auto)))
            .collect();
        if !targets.is_empty() {
            entries.push(Entry::Sub { label: o.move_to_course.into(), items: targets });
        }
        if course.is_some() {
            entries.push(item(o.remove_from_course, mv(None, UnitTarget::Auto)));
        }
        if doc.status == "ready" {
            entries.push(Entry::Separator);
            entries.push(item(es_i18n::msg().versions.menu, Act::NewVersion(doc_id.to_string())));
        }
        if !processing {
            entries.push(Entry::Separator);
            entries.push(Entry::Item { label: o.delete.into(), act: Act::DeleteLecture(doc_id.to_string()), danger: true });
        }
        entries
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
