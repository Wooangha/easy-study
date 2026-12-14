//! The app on a server: the top bar, then the library (library.rs) or a lecture (viewer.rs). One per connection; its
//! requests run on the background executor and come back here.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use es_api::{Client, Course, DocMeta, HealthResponse, LibraryLayout};
use es_core::layout::layout_entries;
use es_core::organizer::Organizer;
use gpui_kit::assets::IconName;
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::images::ServerImages;
use crate::organize::Naming;
use crate::state::{self, SideTab, UiState};
use crate::viewer::Viewer;

/// How often the lectures that are being converted are asked for again (web/src/hooks/useDocs.ts POLL_MS).
const POLL: Duration = Duration::from_millis(800);
/// The side panel's width, and how far it can be dragged.
/// The side panel's share of the window until it is resized: the web's split (slides 58 %, the panel 42 %).
const SIDE_SHARE: f32 = 0.42;
const SIDE_MIN: f32 = 320.;
const SIDE_MAX: f32 = 900.;

pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }

    pub fn failed(&self) -> Option<&str> {
        match self {
            Load::Failed(e) => Some(e),
            _ => None,
        }
    }
}

/// The library as it shows: the lectures as the server has them, the courses and their arrangement as the organizer
/// shows them (with the changes still being saved).
pub struct LibraryData {
    pub docs: Load<Vec<DocMeta>>,
    pub courses: Load<Vec<Course>>,
    /// The arrangement normalised against the courses; the error when it could not be read (the courses are then
    /// shown in the order they were made).
    pub layout: LibraryLayout,
    pub layout_error: Option<String>,
    /// Changes waiting for or being saved to the server.
    pub pending: usize,
}

/// What the library shows on the right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shelf {
    Course(String),
    Uncategorized,
}

pub enum Screen {
    Library,
    Lecture(Entity<Viewer>),
}

pub struct Workspace {
    pub client: Arc<Client>,
    pub health: HealthResponse,
    /// None: this computer's server.
    pub remote: Option<String>,
    pub lib: LibraryData,
    pub shelf: Shelf,
    pub screen: Screen,
    pub ui: UiState,
    /// Courses, groups and sections: what the server confirmed and the changes on their way (organize.rs).
    pub organizer: Organizer,
    /// The pointer is at the divider between the slides and the side panel: its fold button shows (the web's
    /// .split-toggle, seen by a mouse only there).
    divider_hover: bool,
    /// The name field open in the library.
    pub naming: Option<Naming>,
    /// The names of the PDFs being uploaded.
    pub uploading: Vec<String>,
    /// Where the drag in progress would land (dnd.rs).
    pub drop_spot: Option<crate::dnd::Spot>,
    /// The lecture picker's panel, open (picker.rs).
    pub picker: Option<crate::picker::PickerPanel>,
    /// The workspace's own focus (the library has no other): ⌘K and the window's keys start from it.
    pub focus: FocusHandle,
    /// The open lecture's 정리본 panel, beside the slides (digest.rs).
    pub digest: Option<Entity<crate::digest::DigestPanel>>,
    /// The 메모 tab of the open lecture.
    pub memos: Option<Entity<crate::memos::MemoList>>,
    /// The open lecture's 노트 tab.
    pub notes: Option<Entity<crate::notes::NotesPanel>>,
    /// The open lecture's 채팅 tab.
    pub chat: Option<Entity<crate::chat_panel::ChatPanel>>,
    /// The open lecture's 녹음 tab.
    pub recordings: Option<Entity<crate::recordings_panel::RecordingsPanel>>,
    /// The live recorder of this connection (recorder.rs) and the recordings' live views (feeds.rs).
    pub recorder: Entity<crate::recorder::Recorder>,
    pub feeds: Entity<crate::feeds::RecordingFeeds>,
    /// Where the 녹음 tab's player keeps the audio it downloads (emptied at launch).
    pub audio_cache: std::path::PathBuf,
    /// Recording files being uploaded (recording_uploads.rs).
    pub uploads: Entity<crate::recording_uploads::RecordingUploads>,
    /// The recording whose feed the strip under the bar watches.
    pub strip_feed: Option<(String, String)>,
    /// A record button's action is under way.
    pub rec_busy: bool,
    /// When the composer's "최근 N분 포함" goes stale during a pause.
    pub(crate) speech_expiry: Option<Task<()>>,
    /// Chats of lectures left while an answer was being written (they keep running; reopened with the lecture).
    chats: HashMap<String, Entity<crate::chat::Chat>>,
    /// The library request the answers belong to.
    generation: u64,
    polling: bool,
}

impl Workspace {
    pub fn new(
        client: Client,
        health: HealthResponse,
        remote: Option<String>,
        images: &ServerImages,
        ui_file: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let client = Arc::new(client);
        images.set_client(Some(client.clone()));
        crate::markdown::set_math_client(Some(client.clone()), cx);
        // The recordings of this server not yet on it (one folder per server: they never go to another one).
        let spool = ui_file.with_file_name("recording-spool").join(crate::recorder::spool_key(remote.as_deref()));
        // The player's downloads of an earlier run (it deletes its own files; a crash leaves them).
        let audio_cache = ui_file.with_file_name("audio-cache");
        let _ = std::fs::remove_dir_all(&audio_cache);
        let ui = UiState::load(ui_file, remote.as_deref().unwrap_or(state::LOCAL));
        let recorder = cx.new(|cx| crate::recorder::Recorder::new(client.clone(), spool, cx));
        let feeds = cx.new(|cx| crate::feeds::RecordingFeeds::new(client.clone(), cx));
        cx.subscribe_in(&recorder, window, |this, _, event, window, cx| this.on_recorder_event(event, window, cx)).detach();
        cx.observe(&recorder, |this, _, cx| {
            this.sync_strip_feed(cx);
            this.sync_speech_chip(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&feeds, |this, _, cx| {
            this.sync_speech_chip(cx);
            cx.notify();
        })
        .detach();
        let uploads = cx.new(|_| crate::recording_uploads::RecordingUploads::new(client.clone()));
        cx.subscribe(&uploads, |this, _, crate::recording_uploads::UploadsChanged(doc), cx| {
            if let Some(panel) = this.recordings.clone().filter(|p| p.read(cx).doc.id == *doc) {
                panel.update(cx, |p, cx| p.refresh(cx));
            }
        })
        .detach();
        let mut this = Workspace {
            client,
            health,
            remote,
            lib: LibraryData { docs: Load::Loading, courses: Load::Loading, layout: LibraryLayout::default(), layout_error: None, pending: 0 },
            shelf: Shelf::Uncategorized,
            screen: Screen::Library,
            ui,
            organizer: Organizer::default(),
            divider_hover: false,
            naming: None,
            uploading: Vec::new(),
            drop_spot: None,
            picker: None,
            focus: cx.focus_handle(),
            digest: None,
            memos: None,
            chat: None,
            notes: None,
            recordings: None,
            recorder,
            feeds,
            uploads,
            audio_cache,
            strip_feed: None,
            rec_busy: false,
            speech_expiry: None,
            chats: HashMap::new(),
            generation: 0,
            polling: false,
        };
        window.focus(&this.focus, cx);
        this.reload(true, window, cx);
        this
    }

    /// Asks for the lectures, the courses and their arrangement again. `first`: then choose the remembered course.
    pub fn reload(&mut self, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (docs, courses, layout) = cx
                .background_executor()
                .spawn(async move { (client.docs(), client.courses(), client.layout()) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.lib.docs = match docs {
                    Ok(d) => Load::Ready(d),
                    Err(e) => Load::Failed(e.to_string()),
                };
                // Taken now unless changes are on their way (then loaded again after them).
                this.organizer.loaded(courses.map_err(|e| e.to_string()), layout.map_err(|e| e.to_string()));
                this.sync_library();
                this.update_course_info(cx);
                this.run_queue(window, cx);
                if first {
                    this.choose_remembered_shelf();
                    // Where one was: the lecture open last (as the web client reopened it).
                    if let Some(doc_id) = this.ui.get().last_doc {
                        this.open_lecture(&doc_id, window, cx);
                    }
                }
                this.poll_processing(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The courses and their arrangement as the organizer shows them now; a chosen course that is gone gives way to
    /// the first one.
    pub(crate) fn sync_library(&mut self) {
        let shown = self.organizer.snapshot();
        self.lib.layout = shown.layout;
        self.lib.layout_error = shown.layout_error;
        self.lib.pending = shown.pending;
        self.lib.courses = match (shown.courses, shown.courses_error) {
            (None, _) => Load::Loading,
            (Some(c), Some(e)) if c.is_empty() => Load::Failed(e),
            (Some(c), _) => Load::Ready(c),
        };
        if let Shelf::Course(id) = &self.shelf
            && self.lib.courses.ready().is_some()
            && !self.courses().iter().any(|c| &c.id == id)
        {
            self.shelf = self.first_shelf();
        }
    }

    pub fn courses(&self) -> &[Course] {
        self.lib.courses.ready().map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn docs(&self) -> &[DocMeta] {
        self.lib.docs.ready().map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn doc(&self, id: &str) -> Option<&DocMeta> {
        self.docs().iter().find(|d| d.id == id)
    }

    fn first_shelf(&self) -> Shelf {
        match layout_entries(&self.lib.layout, self.courses()).first() {
            Some(e) => Shelf::Course(e.course.id.clone()),
            None => Shelf::Uncategorized,
        }
    }

    fn choose_remembered_shelf(&mut self) {
        self.shelf = match self.ui.get().course {
            Some(Some(id)) if self.courses().iter().any(|c| c.id == id) => Shelf::Course(id),
            Some(None) => Shelf::Uncategorized,
            _ => self.first_shelf(),
        };
    }

    pub fn choose_shelf(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        self.ui.server().course = Some(match &shelf {
            Shelf::Course(id) => Some(id.clone()),
            Shelf::Uncategorized => None,
        });
        self.ui.save();
        self.shelf = shelf;
        cx.notify();
    }

    pub fn toggle_collapsed(&mut self, key: String, cx: &mut Context<Self>) {
        let collapsed = &mut self.ui.server().collapsed;
        if !collapsed.remove(&key) {
            collapsed.insert(key);
        }
        self.ui.save();
        cx.notify();
    }

    pub fn is_collapsed(&self, key: &str) -> bool {
        self.ui.get().collapsed.contains(key)
    }

    /// While a lecture is being converted, its progress is asked for every POLL; the list is read again when it ends.
    pub(crate) fn poll_processing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.polling || !self.docs().iter().any(|d| d.status == "processing") {
            return;
        }
        self.polling = true;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let Ok(ids) = this.update(cx, |this, _| {
                    this.docs().iter().filter(|d| d.status == "processing").map(|d| d.id.clone()).collect::<Vec<_>>()
                }) else {
                    return;
                };
                if ids.is_empty() {
                    break;
                }
                let Ok(client) = this.update(cx, |this, _| this.client.clone()) else { return };
                let fresh = cx
                    .background_executor()
                    .spawn(async move { ids.iter().filter_map(|id| client.doc(id).ok()).collect::<Vec<_>>() })
                    .await;
                let Ok(done) = this.update(cx, |this, cx| {
                    let mut done = false;
                    if let Load::Ready(docs) = &mut this.lib.docs {
                        for doc in fresh {
                            done |= doc.status != "processing";
                            if let Some(d) = docs.iter_mut().find(|d| d.id == doc.id) {
                                *d = doc;
                            }
                        }
                    }
                    cx.notify();
                    done
                }) else {
                    return;
                };
                if done {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.polling = false;
                this.reload(false, window, cx);
            });
        })
        .detach();
    }

    /// The LLM of new chats and digests: the one stored for this server, else the first usable one.
    pub fn llm_choice(&self) -> Option<es_core::providers::ProviderChoice> {
        es_core::providers::effective_choice(&self.health.providers, self.ui.get().choice.as_ref())
    }

    /// 설정 › 공부 (and the chat's 새 대화): kept for this server; the open 정리본 uses it from now on.
    /// The open chat's course context, after the library changed (a digest finished, a lecture moved).
    fn update_course_info(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.chat.clone() else { return };
        let Some(doc_id) = self.open_doc_id(cx) else { return };
        let course = crate::chat_panel::CourseInfo::of(&doc_id, self.courses(), self.docs());
        panel.update(cx, |p, cx| {
            if p.course != course {
                p.course = course;
                cx.notify();
            }
        });
    }

    /// 이전 강의 정리본 만들기: asked first, then each started with the LLM chosen for new chats.
    fn digest_lectures(&mut self, targets: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().chat;
        let Some(choice) = self.llm_choice() else {
            window.push_notification(Notification::error(es_i18n::msg().llm.no_llm), cx);
            return;
        };
        let who = crate::digest::llm_label(&self.health.providers, &choice.provider, &choice.model, &choice.effort);
        let list = targets.iter().map(|(_, t)| format!("• {t}")).collect::<Vec<_>>().join("\n");
        let message = format!("{list}\n{}", m.digest_confirm_note);
        let (title, ws, client) = ((m.digest_confirm_title)(targets.len(), &who), cx.entity().downgrade(), self.client.clone());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (ws, client, targets, choice) = (ws.clone(), client.clone(), targets.clone(), choice.clone());
            alert
                .title(title.clone())
                .description(message.clone())
                .show_cancel(true)
                .cancel_text(es_i18n::msg().common.cancel)
                .ok_text(es_i18n::msg().chat.digest_confirm_label)
                .on_ok(move |_, window, cx| {
                    let (client, targets, choice) = (client.clone(), targets.clone(), choice.clone());
                    let _ = ws.update(cx, |_, cx| {
                        cx.spawn_in(window, async move |this, cx| {
                            let (started, failed) = cx
                                .background_executor()
                                .spawn(async move {
                                    let (mut started, mut failed) = (0usize, Vec::new());
                                    for (id, title) in &targets {
                                        let request = es_api::StartDigestRequest {
                                            provider: choice.provider.clone(),
                                            model: Some(choice.model.clone()).filter(|m| !m.is_empty()),
                                            effort: Some(choice.effort.clone()).filter(|e| !e.is_empty()),
                                            force: None,
                                        };
                                        match client.start_digest(id, &request) {
                                            // 409: running already.
                                            Ok(_) | Err(es_api::ApiError::Status { status: 409, .. }) => started += 1,
                                            Err(e) => failed.push(format!("{title}: {e}")),
                                        }
                                    }
                                    (started, failed)
                                })
                                .await;
                            let _ = this.update_in(cx, |this, window, cx| {
                                let m = &es_i18n::msg().chat;
                                if started > 0 {
                                    window.push_notification(Notification::success((m.digests_started)(started)), cx);
                                }
                                if !failed.is_empty() {
                                    window.push_notification(Notification::error((m.digests_failed)(&failed.join("\n"))), cx);
                                }
                                this.reload(false, window, cx);
                            });
                        })
                        .detach();
                    });
                    true
                })
        });
    }

    /// The slides sent with a question (±n), as the chat's 앞뒤 ±N.
    pub fn set_neighbors(&mut self, n: u32, cx: &mut Context<Self>) {
        self.ui.layout_mut().neighbors = Some(n);
        self.ui.save();
        if let Some(chat) = &self.chat {
            chat.update(cx, |c, cx| {
                c.neighbors = n;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// 슬라이드에 질문 표시 보기.
    pub fn set_question_markers(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ui.layout_mut().question_markers = Some(on);
        self.ui.save();
        if let Screen::Lecture(viewer) = &self.screen {
            viewer.update(cx, |v, cx| {
                v.markers_shown = on;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// 학생의 메모를 튜터에게 보이기.
    pub fn set_memos_to_tutor(&mut self, on: bool, cx: &mut Context<Self>) {
        self.ui.layout_mut().memos_to_tutor = Some(on);
        self.ui.save();
        if let Some(chat) = &self.chat {
            chat.update(cx, |c, cx| {
                c.memos_to_tutor = on;
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn set_choice(&mut self, choice: es_core::providers::ProviderChoice, cx: &mut Context<Self>) {
        self.ui.server().choice = Some(choice.clone());
        self.ui.save();
        if let Some(digest) = &self.digest {
            digest.update(cx, |d, cx| {
                d.choice = Some(choice.clone());
                cx.notify();
            });
        }
        if let Some(chat) = &self.chat {
            chat.update(cx, |c, cx| {
                c.choice = Some(choice);
                cx.notify();
            });
        }
        cx.notify();
    }

    /// The open lecture's chat goes away: kept (running on) while it writes an answer.
    fn park_chat(&mut self, cx: &mut Context<Self>) {
        self.chats.retain(|_, c| c.read(cx).any_running());
        if let Some(panel) = self.chat.take() {
            let chat = panel.read(cx).chat.clone();
            if chat.read(cx).any_running() {
                let doc = chat.read(cx).doc_id.clone();
                self.chats.insert(doc, chat);
            }
        }
    }

    /// The 채팅 tab of `doc` (its running chat when it was left while answering).
    fn open_chat(&mut self, doc: &DocMeta, start: u32, viewer: &Entity<Viewer>, digest: &Entity<crate::digest::DigestPanel>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::chat_panel::ChatPanelEvent;
        let chat = match self.chats.remove(&doc.id) {
            Some(chat) if chat.read(cx).deck_rev == doc.deck_rev.unwrap_or(0) => chat,
            _ => {
                let saved = self.ui.get().chats.get(&doc.id).cloned();
                let client = self.client.clone();
                cx.new(|cx| crate::chat::Chat::new(client, doc, saved, cx))
            }
        };
        let layout = self.ui.layout().clone();
        let neighbors = layout.neighbors.unwrap_or(crate::chat::DEFAULT_NEIGHBORS);
        let (providers, choice) = (self.health.providers.clone(), self.llm_choice());
        let course = crate::chat_panel::CourseInfo::of(&doc.id, self.courses(), self.docs());
        let panel = cx.new(|cx| {
            let mut p = crate::chat_panel::ChatPanel::new(chat, start, neighbors, providers, choice, window, cx);
            p.memos_to_tutor = layout.memos_to_tutor.unwrap_or(true);
            p.course = course;
            p
        });
        cx.observe(digest, {
            let panel = panel.downgrade();
            move |_, digest, cx| {
                let ready = digest.read(cx).info.as_ref().is_some_and(|i| i.status == "ready");
                let _ = panel.update(cx, |p, cx| {
                    if p.digest_ready != ready {
                        p.digest_ready = ready;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.subscribe_in(&panel, window, {
            let (viewer, digest) = (viewer.downgrade(), digest.downgrade());
            move |this, _, event: &ChatPanelEvent, window, cx| match event {
                ChatPanelEvent::GoTo(slide) => {
                    let _ = viewer.update(cx, |v, cx| v.go_to(*slide, cx));
                }
                ChatPanelEvent::Pinned(_) => {}
                ChatPanelEvent::NeighborsChanged(n) => {
                    this.ui.layout_mut().neighbors = Some(*n);
                    this.ui.save();
                }
                ChatPanelEvent::Selected(sid) => {
                    let Some(doc) = this.open_doc_id(cx) else { return };
                    match sid {
                        Some(sid) => this.ui.server().chats.insert(doc, sid.clone()),
                        None => this.ui.server().chats.remove(&doc),
                    };
                    this.ui.save();
                }
                ChatPanelEvent::SessionCreated => {
                    // The server may have started the lecture's 정리본.
                    let _ = digest.update(cx, |d, cx| d.refresh(window, cx));
                }
                ChatPanelEvent::NotesChanged => {
                    if let Some(notes) = &this.notes {
                        notes.update(cx, |n, cx| n.refresh(cx));
                    }
                }
                ChatPanelEvent::DigestLectures(targets) => this.digest_lectures(targets.clone(), window, cx),
                ChatPanelEvent::ChoiceChanged(choice) => this.set_choice(choice.clone(), cx),
            }
        })
        .detach();
        self.chat = Some(panel);
        self.sync_speech_chip(cx);
    }



    pub fn open_lecture(&mut self, doc_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_lecture_at(doc_id, None, window, cx);
    }

    /// Opens a lecture at `slide` (a memo's link), else where it was left.
    pub fn open_lecture_at(&mut self, doc_id: &str, slide: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc(doc_id).cloned() else { return };
        if doc.status != "ready" {
            return;
        }
        self.ui.server().last_doc = Some(doc.id.clone());
        self.remember_recent(&doc.id);
        self.ui.save();
        let start = slide.map(|s| s.clamp(1, doc.page_count.max(1))).or_else(|| self.ui.get().slide(&doc.id, doc.deck_rev.unwrap_or(0))).unwrap_or(1);
        let client = self.client.clone();
        let zoom = self.ui.get().zoom.unwrap_or(1.);
        let banner = es_core::versions::banner_shown(doc.last_change.as_ref(), self.ui.get().deck_seen.get(&doc.id).copied());
        let (providers, all) = (self.health.providers.clone(), self.ui.layout().digest_all);
        let choice = es_core::providers::effective_choice(&providers, self.ui.get().choice.as_ref());
        let llm = crate::digest::Llm { providers, choice };
        let digest = cx.new(|cx| crate::digest::DigestPanel::new(doc.clone(), client.clone(), llm, start, all, window, cx));
        let pens = self.ui.layout().pens;
        let lectures = self.docs().iter().filter(|d| d.id != doc.id && d.status == "ready").map(|d| (d.id.clone(), d.title.clone())).collect();
        let viewer = cx.new(|cx| Viewer::new(doc.clone(), client, start, zoom, banner, pens, window, cx));
        let recorder = self.recorder.clone();
        viewer.update(cx, |v, _| {
            v.lectures = lectures;
            v.recorder = Some(recorder);
        });
        self.recorder.update(cx, |r, cx| r.slide_viewed(Some(&doc.id), start, cx));
        cx.subscribe_in(&viewer.read(cx).annotations.clone(), window, |this, _, event: &crate::annotations::AnnotationsEvent, window, cx| match event {
            crate::annotations::AnnotationsEvent::Notice(text, error) => {
                let note = if *error { Notification::error(text.clone()) } else { Notification::info(text.clone()) };
                window.push_notification(note, cx);
            }
            crate::annotations::AnnotationsEvent::DeckChanged { old_to_new, .. } => this.deck_changed(old_to_new.clone(), window, cx),
        })
        .detach();
        cx.subscribe(&digest, {
            let viewer = viewer.downgrade();
            move |this, _, event: &crate::digest::DigestEvent, cx| match event {
                crate::digest::DigestEvent::GoTo(slide) => {
                    let _ = viewer.update(cx, |v, cx| v.go_to(*slide, cx));
                }
                crate::digest::DigestEvent::ModeChanged(all) => {
                    this.ui.layout_mut().digest_all = *all;
                    this.ui.save();
                }
            }
        })
        .detach();
        self.park_chat(cx);
        let notes = {
            let (client, remote, providers) = (self.client.clone(), self.remote.is_some(), self.health.providers.clone());
            cx.new(|cx| crate::notes::NotesPanel::new(client, doc.id.clone(), doc.deck_rev.unwrap_or(0), remote, providers, start, cx))
        };
        // The Q&As go to the slides too: their 질문 표시.
        cx.observe(&notes, {
            let viewer = viewer.downgrade();
            move |_, notes, cx| {
                let qa = notes.read(cx).notes.clone();
                let _ = viewer.update(cx, |v, cx| {
                    if v.qa_notes.as_deref() != qa.as_ref() {
                        v.qa_notes = qa.map(std::rc::Rc::new);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        viewer.update(cx, |v, _| v.markers_shown = self.ui.layout().question_markers.unwrap_or(true));
        cx.subscribe(&notes, {
            let viewer = viewer.downgrade();
            move |_, _, event: &crate::notes::NotesEvent, cx| match event {
                crate::notes::NotesEvent::GoTo(slide) => {
                    let _ = viewer.update(cx, |v, cx| v.go_to(*slide, cx));
                }
            }
        })
        .detach();
        self.notes = Some(notes);
        self.open_chat(&doc, start, &viewer, &digest, window, cx);
        self.digest = Some(digest);
        let memos = cx.new(|cx| crate::memos::MemoList::new(viewer.read(cx).annotations.clone(), start, window, cx));
        cx.subscribe_in(&memos, window, {
            let viewer = viewer.downgrade();
            move |_, _, event: &crate::memos::MemoListEvent, window, cx| {
                let _ = viewer.update(cx, |v, cx| match event {
                    crate::memos::MemoListEvent::Open { slide, id } => v.open_memo(*slide, id.clone(), window, cx),
                    crate::memos::MemoListEvent::GoTo(slide) => v.go_to(*slide, cx),
                });
            }
        })
        .detach();
        self.memos = Some(memos);
        self.open_recordings(&doc, start, &viewer, window, cx);
        cx.subscribe_in(&viewer, window, |this, _, event: &crate::viewer::ViewerEvent, window, cx| match event {
            crate::viewer::ViewerEvent::SlideChanged { doc_id, slide, deck_rev } => {
                this.recorder.update(cx, |r, cx| r.slide_viewed(Some(doc_id), *slide, cx));
                this.ui.server().remember_slide(doc_id, *slide, *deck_rev);
                this.ui.save();
                if let Some(digest) = &this.digest {
                    digest.update(cx, |d, cx| d.set_focused(*slide, cx));
                }
                if let Some(memos) = &this.memos {
                    memos.update(cx, |m, cx| m.set_focused(*slide, cx));
                }
                if let Some(chat) = &this.chat {
                    chat.update(cx, |c, cx| c.set_focused(*slide, window, cx));
                }
                if let Some(notes) = &this.notes {
                    notes.update(cx, |n, cx| n.set_focused(*slide, cx));
                }
                if let Some(recordings) = &this.recordings {
                    recordings.update(cx, |r, cx| r.set_focused(*slide, cx));
                }
            }
            crate::viewer::ViewerEvent::OpenLecture { doc_id, slide } => {
                let (doc_id, slide) = (doc_id.clone(), *slide);
                cx.defer_in(window, move |this, window, cx| this.open_lecture_at(&doc_id, slide, window, cx));
            }
            crate::viewer::ViewerEvent::ZoomChanged(zoom) => {
                this.ui.server().zoom = (*zoom != 1.).then_some(*zoom);
                this.ui.save();
            }
            crate::viewer::ViewerEvent::DismissBanner { doc_id, rev } => {
                this.ui.server().deck_seen.insert(doc_id.clone(), *rev);
                this.ui.save();
            }
            crate::viewer::ViewerEvent::Undo { doc_id, from_rev } => this.undo_version(doc_id.clone(), *from_rev, window, cx),
            crate::viewer::ViewerEvent::PensChanged(pens) => {
                this.ui.layout_mut().pens = *pens;
                this.ui.save();
            }
            crate::viewer::ViewerEvent::Region { slide, rect, ask, ink } => {
                let Some(chat) = this.chat.clone() else { return };
                this.ui.layout_mut().side_tab = SideTab::Chat;
                this.ui.save();
                chat.update(cx, |c, cx| c.attach_region(*slide, *rect, None, Vec::new(), *ask, *ink, window, cx));
                cx.notify();
            }
            crate::viewer::ViewerEvent::PlayRecording { rid, t } => {
                this.show_recordings(cx);
                if let Some(panel) = this.recordings.clone() {
                    panel.update(cx, |p, cx| p.play_request(rid, *t, window, cx));
                }
            }
            crate::viewer::ViewerEvent::OpenQa { session_id, message_id } => {
                let Some(chat) = this.chat.clone() else { return };
                this.ui.layout_mut().side_tab = SideTab::Chat;
                this.ui.save();
                chat.update(cx, |c, cx| c.reveal(session_id.clone(), message_id.clone(), cx));
                cx.notify();
            }
            crate::viewer::ViewerEvent::FocusComposer => {
                let Some(chat) = this.chat.clone() else { return };
                this.ui.layout_mut().side_tab = SideTab::Chat;
                this.ui.save();
                chat.update(cx, |c, cx| c.focus_input(window, cx));
                cx.notify();
            }
            crate::viewer::ViewerEvent::AttachItems { slide, items, ink } => {
                let Some(chat) = this.chat.clone() else { return };
                this.ui.layout_mut().side_tab = SideTab::Chat;
                this.ui.save();
                chat.update(cx, |c, cx| c.attach_items(*slide, items, *ink, window, cx));
                cx.notify();
            }
        })
        .detach();
        self.screen = Screen::Lecture(viewer);
        cx.notify();
    }

    /// The open lecture's deck was swapped elsewhere (its 필기 store saw it): the lecture is fetched again and reopened
    /// on the new deck, the remembered slide moved with it.
    fn deck_changed(&mut self, old_to_new: Option<Vec<Option<u32>>>, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Lecture(viewer) = &self.screen else { return };
        let doc_id = viewer.read(cx).doc.id.clone();
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let meta = cx.background_executor().spawn(async move { client.doc(&doc_id) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(meta) = meta {
                    this.version_applied(meta, old_to_new.as_deref(), window, cx);
                }
            });
        })
        .detach();
    }

    /// A markdown file the server makes, opened (open_markdown) with this library's client.
    pub(crate) fn open_markdown(
        &self,
        fetch: impl FnOnce(&Client) -> es_api::Result<Vec<u8>> + Send + 'static,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        open_markdown(self.client.clone(), fetch, name, window, cx);
    }

    pub fn back_to_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The lecture's course is where the library opens (web: the upload course follows the open lecture).
        if let Screen::Lecture(viewer) = &self.screen {
            let doc_id = viewer.read(cx).doc.id.clone();
            let course = self.courses().iter().find(|c| c.doc_ids.contains(&doc_id)).map(|c| c.id.clone());
            self.choose_shelf(course.map(Shelf::Course).unwrap_or(Shelf::Uncategorized), cx);
        }
        self.screen = Screen::Library;
        self.recorder.update(cx, |r, cx| r.slide_viewed(None, 0, cx));
        self.digest = None;
        self.memos = None;
        self.notes = None;
        self.close_recordings(cx);
        self.park_chat(cx);
        window.focus(&self.focus, cx);
        self.ui.server().last_doc = None;
        self.ui.save();
        self.reload(false, window, cx);
        cx.notify();
    }

    /// Shows or folds away the side panel.
    pub fn toggle_side(&mut self, cx: &mut Context<Self>) {
        let layout = self.ui.layout_mut();
        layout.side_hidden = !layout.side_hidden;
        self.ui.save();
        self.sync_recordings_shown(cx);
        cx.notify();
    }

    /// The slides, and the side panel beside them (its width is the user's, kept when the window changes size).
    /// 노트 파일 (the web's top bar): the open lecture's STUDY_NOTES.md, once it has a Q&A.
    fn notes_file_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let Screen::Lecture(viewer) = &self.screen else { return None };
        let doc = viewer.read(cx).doc.clone();
        let has_notes = self.notes.as_ref().and_then(|n| n.read(cx).notes.as_ref()).is_some_and(|n| es_core::notes::note_count(n) > 0);
        let m = &es_i18n::msg().main;
        let button = crate::palette::ghost_button("notes-file", IconName::NotebookPen, m.notes_file, &crate::palette::tokens(cx))
            .tooltip(move |window, cx| Tooltip::new(if has_notes { m.open_notes } else { m.no_notes_yet }).build(window, cx));
        Some(match has_notes {
            true => button.on_click(cx.listener(move |this, _, window, cx| {
                let id = doc.id.clone();
                this.open_markdown(move |c| c.notes_markdown(&id), markdown_name(&doc.title, "STUDY_NOTES.md"), window, cx)
            })),
            false => button.opacity(0.5).cursor_default(),
        })
    }

    /// The web's .split-toggle: a round chevron on the divider that folds the side panel away (toward it) and, on the
    /// strip left at the edge, unfolds it (toward the slides).
    fn split_toggle(&self, folded: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = crate::palette::tokens(cx);
        let m = &es_i18n::msg().main;
        let label = if folded { m.show_side } else { m.hide_side };
        let accent = t.accent;
        h_flex()
            .id("toggle-side")
            .flex_none()
            .size(px(22.))
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(t.border_strong)
            .bg(t.surface)
            .text_color(t.text_2)
            .shadow_sm()
            .cursor_pointer()
            .occlude()
            .hover(move |s| s.text_color(accent).border_color(accent))
            .child(Icon::new(if folded { IconName::ChevronLeft } else { IconName::ChevronRight }).size(px(13.)))
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.divider_hover = false;
                this.toggle_side(cx);
            }))
    }

    fn render_lecture(&self, viewer: Entity<Viewer>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(digest) = self.digest.clone() else { return viewer.into_any_element() };
        let m = es_i18n::msg();
        let t = crate::palette::tokens(cx);
        if self.ui.layout().side_hidden {
            // Folded: the slides take everything and the divider is a strip at the edge with only the button.
            return h_flex()
                .size_full()
                .child(div().flex_1().min_w_0().h_full().child(viewer))
                .child(
                    v_flex()
                        .flex_none()
                        .w(px(24.))
                        .h_full()
                        .items_center()
                        .justify_center()
                        .border_l_1()
                        .border_color(t.border)
                        .bg(t.surface)
                        .child(self.split_toggle(true, cx)),
                )
                .into_any_element();
        }
        // The web's .tab-count: a small rounded count or state after a tab's name.
        let count = move |content: AnyElement, bg: Hsla, fg: Hsla, bold: bool| {
            h_flex()
                .flex_none()
                .gap(px(3.))
                .px(px(6.))
                .rounded_full()
                .bg(bg)
                .text_color(fg)
                .text_size(px(11.))
                .line_height(px(17.))
                .when(bold, |c| c.font_weight(FontWeight::SEMIBOLD))
                .child(content)
                .into_any_element()
        };
        let badge = digest.read(cx).view().zip(digest.read(cx).info.as_ref().map(|i| i.status.clone()));
        let badge = badge.and_then(|(v, status)| match status.as_str() {
            "running" => Some(count(
                h_flex().gap(px(3.)).child(Icon::new(IconName::Hourglass).size(px(11.))).child(format!("{}/{}", v.done, v.total)).into_any_element(),
                t.accent_soft,
                t.accent,
                true,
            )),
            "ready" if v.done < v.total => Some(count(m.digest.partial.into_any_element(), t.warn_soft, t.warn, false)),
            "ready" => Some(count(Icon::new(IconName::Check).size(px(11.)).into_any_element(), t.ok_soft, t.ok, false)),
            _ => None,
        });
        let tab = self.ui.layout().side_tab;
        let memo_count = self.memos.as_ref().and_then(|_| viewer.read(cx).annotations.read(cx).summary.as_ref().map(|s| s.memos.len()));
        let (text, muted, accent) = (t.text, t.muted, t.accent);
        let tab_button = |id: &'static str, which: SideTab, label: &'static str| {
            let on = tab == which;
            h_flex()
                .id(id)
                .flex_none()
                .gap(px(6.))
                .px(px(12.))
                .pt(px(9.))
                .pb(px(7.))
                .border_b_2()
                .border_color(if on { accent } else { transparent_black() })
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if on { text } else { muted })
                .whitespace_nowrap()
                .when(!on, |t| t.hover(move |s| s.text_color(text)))
                .cursor(CursorStyle::PointingHand)
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ui.layout_mut().side_tab = which;
                    this.ui.save();
                    this.sync_recordings_shown(cx);
                    cx.notify();
                }))
        };
        let content: AnyElement = match (tab, &self.memos, &self.chat, &self.notes) {
            (SideTab::Recordings, _, _, _) if self.recordings.is_some() => self.recordings.clone().expect("the tab").into_any_element(),
            (SideTab::Memos, Some(memos), _, _) => memos.clone().into_any_element(),
            (SideTab::Chat, _, Some(chat), _) => chat.clone().into_any_element(),
            (SideTab::Notes, _, _, Some(notes)) => notes.clone().into_any_element(),
            _ => digest.into_any_element(),
        };
        let notes_count = self.notes.as_ref().and_then(|n| n.read(cx).notes.as_ref().map(es_core::notes::note_count)).filter(|n| *n > 0);
        let (rec, rec_soft) = if cx.theme().mode.is_dark() { (rgb(0xff5c68).into(), rgb(0x3a1a1f).into()) } else { (rgb(0xd92d3a).into(), rgb(0xfdecee).into()) };
        let recordings_badge = self.recordings.as_ref().and_then(|r| {
            use es_core::recording::recorder::{TabBadge, tab_badge};
            let panel = r.read(cx);
            let n = panel.list.list().map(|l| l.len() as u32);
            Some(match tab_badge(&self.recorder.read(cx).snapshot, &panel.doc.id, n)? {
                TabBadge::Rec => count(
                    h_flex()
                        .id("rec-tab-live")
                        .gap(px(3.))
                        .child(div().size(px(6.)).rounded_full().bg(rec))
                        .child("REC")
                        .tooltip(|window, cx| Tooltip::new(es_i18n::msg().recording.status.recording).build(window, cx))
                        .into_any_element(),
                    rec_soft,
                    rec,
                    true,
                ),
                TabBadge::Paused => count(Icon::new(IconName::Pause).size(px(11.)).into_any_element(), t.warn_soft, t.warn, false),
                TabBadge::Count(n) => count(n.to_string().into_any_element(), t.accent_soft, t.accent, false),
            })
        });
        let tools = self.chat.as_ref().filter(|_| tab == SideTab::Chat).map(|chat| crate::chat_panel::ChatPanel::head_tools(chat, cx));
        let side = v_flex()
            .size_full()
            .border_l_1()
            .border_color(t.border)
            .bg(t.surface)
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .border_b_1()
                    .border_color(t.border)
                    .child(
                        // A narrow panel scrolls the tabs sideways (as the web's .panel-tabs).
                        h_flex()
                            .id("side-tabs")
                            .flex_1()
                            .min_w_0()
                            .overflow_x_scroll()
                            .px(px(10.))
                            .gap(px(2.))
                            .child(tab_button("tab-chat", SideTab::Chat, m.chat.tab))
                            .child(tab_button("tab-digest", SideTab::Digest, m.digest.tab).children(badge))
                            .child(tab_button("tab-notes", SideTab::Notes, m.chat.notes_tab).when_some(notes_count, |b, n| b.child(count(n.to_string().into_any_element(), t.accent_soft, t.accent, false))))
                            .child(
                                tab_button("tab-memos", SideTab::Memos, m.memos.tab)
                                    .when_some(memo_count.filter(|n| *n > 0), |b, n| b.child(count(n.to_string().into_any_element(), t.accent_soft, t.accent, false)))
                                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().memos.tab_title).build(window, cx)),
                            )
                            .child(
                                tab_button("tab-recordings", SideTab::Recordings, m.chat.recordings_tab)
                                    .children(recordings_badge)
                                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().chat.recordings_tab_title).build(window, cx)),
                            ),
                    )
                    .children(tools),
            )
            .child(div().flex_1().min_h_0().child(content));
        let view_w = f32::from(window.viewport_size().width);
        let width = self.ui.layout().side_width.unwrap_or_else(|| (view_w * SIDE_SHARE).round().clamp(SIDE_MIN, SIDE_MAX));
        let side_w = width.clamp(SIDE_MIN, SIDE_MAX);
        let divider = view_w - side_w;
        let split = h_resizable("lecture-split")
            .child(resizable_panel().child(viewer))
            .child(resizable_panel().size(px(width)).size_range(px(SIDE_MIN)..px(SIDE_MAX)).fixed().child(side))
            .on_resize({
                let ws = cx.entity().downgrade();
                move |state, _, cx| {
                    let Some(&width) = state.read(cx).sizes().get(1) else { return };
                    let _ = ws.update(cx, |this, _| {
                        this.ui.layout_mut().side_width = Some(f32::from(width).round());
                        this.ui.save();
                    });
                }
            });
        let toggle = self.divider_hover.then(|| div().absolute().left(px(divider - 11.)).top(relative(0.5)).mt(px(-11.)).child(self.split_toggle(false, cx)));
        // Where the pointer is, watched before anything takes it (the divider's own handle keeps the moves over it).
        let ws = cx.entity().downgrade();
        let watcher = canvas(
            |_, _, _| {},
            move |area, _, window, _| {
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let near = area.contains(&e.position) && (f32::from(e.position.x - area.right()) + side_w).abs() <= 14.;
                    let _ = ws.update(cx, |this, cx| {
                        if this.divider_hover != near {
                            this.divider_hover = near;
                            cx.notify();
                        }
                    });
                })
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div().relative().size_full().child(split).child(watcher).children(toggle).into_any_element()
    }

    /// The web's .topbar: the book and easy-study (back to the library), the lecture picker, the recording, then
    /// 노트 파일 (in a lecture), the other computer it is connected to (if so) and the gear (the side panel folds at
    /// the divider, as the web's). Versions
    /// and 연결 대상 바꾸기 are in 설정 and in the app menu.
    fn render_top_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = es_i18n::msg();
        let t = crate::palette::tokens(cx);
        let remote = self.remote.as_ref().map(|origin| (m.main.connected_remote)(origin.trim_end_matches('/')));
        let in_lecture = matches!(self.screen, Screen::Lecture(_));
        let picker = self.render_picker(window, cx);
        let hover = t.surface_2;
        h_flex()
            .flex_none()
            .h(px(46.))
            .px(px(12.))
            .gap(px(8.))
            .bg(t.surface)
            .border_b_1()
            .border_color(t.border)
            .child(
                // .brand
                h_flex()
                    .id("back-to-library")
                    .flex_none()
                    .gap(px(4.))
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .when(in_lecture, |b| b.tooltip(move |window, cx| Tooltip::new(es_i18n::msg().org.back_to_library).build(window, cx)))
                    .child(Icon::new(IconName::BookOpen).size(px(17.)))
                    .child("easy-study")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if matches!(this.screen, Screen::Lecture(_)) {
                            this.back_to_library(window, cx)
                        }
                    })),
            )
            .child(picker)
            .children(self.render_record_control(cx))
            .child(div().flex_1())
            .when_some(self.notes_file_button(cx), |bar, button| bar.child(button))
            .when_some(remote, |bar, place| bar.child(div().flex_none().text_size(px(12.)).text_color(t.muted).child(place)))
            .child(
                // .icon-btn
                h_flex()
                    .id("open-settings")
                    .flex_none()
                    .justify_center()
                    .w(px(30.))
                    .h(px(30.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface)
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover).border_color(t.border_strong))
                    .tooltip(|window, cx| Tooltip::new(es_i18n::msg().settings.title).build(window, cx))
                    .child(Icon::new(IconName::Settings).size(px(16.)))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::OpenSettings), cx)),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.screen {
            Screen::Library => self.render_library(window, cx).into_any_element(),
            Screen::Lecture(viewer) => self.render_lecture(viewer.clone(), window, cx),
        };
        v_flex_full()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::toggle_picker))
            // A drag that ends anywhere else leaves no mark behind.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drop_spot.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(self.render_top_bar(window, cx))
            .children(self.render_recording_strip(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

fn v_flex_full() -> Div {
    div().size_full().flex().flex_col()
}

/// A markdown file the server makes (the web opens its link in a tab): fetched with the app's credentials (a remote
/// library's too), written to the temp folder as `name` and opened with the system's app for .md.
pub(crate) fn open_markdown(
    client: Arc<Client>,
    fetch: impl FnOnce(&Client) -> es_api::Result<Vec<u8>> + Send + 'static,
    name: String,
    window: &mut Window,
    cx: &mut App,
) {
    window
        .spawn(cx, async move |cx| {
            let saved = cx
                .background_executor()
                .spawn(async move {
                    let bytes = fetch(&client).map_err(|e| e.to_string())?;
                    let dir = std::env::temp_dir().join("easy-study");
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    let file = dir.join(name);
                    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
                    Ok::<_, String>(file)
                })
                .await;
            let _ = cx.update(|window, cx| match saved {
                Ok(file) => cx.open_with_system(&file),
                Err(e) => window.push_notification(Notification::error((es_i18n::msg().main.open_file_failed)(&e)), cx),
            });
        })
        .detach();
}

/// The name a server markdown file is saved under: "<title> - <file>", the title without the characters a file name
/// cannot hold (and at most 80 of them).
pub(crate) fn markdown_name(title: &str, file: &str) -> String {
    let clean: String = title
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .take(80)
        .collect();
    match clean.trim() {
        "" => file.to_string(),
        title => format!("{title} - {file}"),
    }
}

#[cfg(test)]
mod markdown_name_tests {
    #[test]
    fn a_title_becomes_a_file_name() {
        assert_eq!(super::markdown_name("운영체제 1강: 프로세스/스레드", "STUDY_NOTES.md"), "운영체제 1강_ 프로세스_스레드 - STUDY_NOTES.md");
        assert_eq!(super::markdown_name("  ", "COURSE.md"), "COURSE.md");
        assert_eq!(super::markdown_name(&"가".repeat(100), "COURSE.md").chars().count(), 80 + " - COURSE.md".len());
    }
}
