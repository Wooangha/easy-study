//! The app on a server: the top bar, then the library (library.rs) or a lecture (viewer.rs). One per connection; its
//! requests run on the background executor and come back here.

use std::sync::Arc;
use std::time::Duration;

use es_api::{Client, Course, DocMeta, HealthResponse, LibraryLayout};
use es_core::layout::{layout_entries, normalize_layout};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::images::ServerImages;
use crate::state::{self, UiState};
use crate::viewer::Viewer;
use crate::{ChangeConnection, VERSION};

/// How often the lectures that are being converted are asked for again (web/src/hooks/useDocs.ts POLL_MS).
const POLL: Duration = Duration::from_millis(800);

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
}

/// The library as the server has it.
pub struct LibraryData {
    pub docs: Load<Vec<DocMeta>>,
    pub courses: Load<Vec<Course>>,
    /// The arrangement normalised against the courses; the error when it could not be read (the courses are then
    /// shown in the order they were made).
    pub layout: LibraryLayout,
    pub layout_error: Option<String>,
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
        let ui = UiState::load(ui_file, remote.as_deref().unwrap_or(state::LOCAL));
        let mut this = Workspace {
            client,
            health,
            remote,
            lib: LibraryData { docs: Load::Loading, courses: Load::Loading, layout: LibraryLayout::default(), layout_error: None },
            shelf: Shelf::Uncategorized,
            screen: Screen::Library,
            ui,
            generation: 0,
            polling: false,
        };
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
                let (courses, failed) = match courses {
                    Ok(c) => (c, None),
                    Err(e) => (Vec::new(), Some(e.to_string())),
                };
                this.lib.layout_error = layout.as_ref().err().map(|e| e.to_string());
                this.lib.layout = normalize_layout(layout.ok().as_ref(), &courses);
                this.lib.courses = match failed {
                    Some(e) => Load::Failed(e),
                    None => Load::Ready(courses),
                };
                if first {
                    this.choose_remembered_shelf();
                    // Where one was: the lecture open last (as the web client reopened it).
                    if let Some(doc_id) = this.ui.get().last_doc {
                        this.open_lecture(&doc_id, window, cx);
                    }
                } else if let Shelf::Course(id) = &this.shelf
                    && !this.courses().iter().any(|c| &c.id == id)
                {
                    this.shelf = this.first_shelf();
                }
                this.poll_processing(window, cx);
                cx.notify();
            });
        })
        .detach();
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
    fn poll_processing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub fn open_lecture(&mut self, doc_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc(doc_id).cloned() else { return };
        if doc.status != "ready" {
            return;
        }
        self.ui.server().last_doc = Some(doc.id.clone());
        self.ui.save();
        let start = self.ui.get().slide(&doc.id, doc.deck_rev.unwrap_or(0)).unwrap_or(1);
        let client = self.client.clone();
        let viewer = cx.new(|cx| Viewer::new(doc, client, start, window, cx));
        cx.subscribe(&viewer, |this, _, event: &crate::viewer::ViewerEvent, cx| match event {
            crate::viewer::ViewerEvent::SlideChanged { doc_id, slide, deck_rev } => {
                this.ui.server().remember_slide(doc_id, *slide, *deck_rev);
                this.ui.save();
                let _ = cx;
            }
        })
        .detach();
        self.screen = Screen::Lecture(viewer);
        cx.notify();
    }

    pub fn back_to_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The lecture's course is where the library opens (web: the upload course follows the open lecture).
        if let Screen::Lecture(viewer) = &self.screen {
            let doc_id = viewer.read(cx).doc.id.clone();
            let course = self.courses().iter().find(|c| c.doc_ids.contains(&doc_id)).map(|c| c.id.clone());
            self.choose_shelf(course.map(Shelf::Course).unwrap_or(Shelf::Uncategorized), cx);
        }
        self.screen = Screen::Library;
        self.ui.server().last_doc = None;
        self.ui.save();
        self.reload(false, window, cx);
        cx.notify();
    }

    fn render_top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = es_i18n::msg();
        let theme = cx.theme().clone();
        let place = match &self.remote {
            Some(origin) => (m.main.connected_remote)(origin.trim_end_matches('/')),
            None => m.main.connected_local.to_string(),
        };
        let server_version = self.health.version.clone().unwrap_or_default();
        let lecture = match &self.screen {
            Screen::Lecture(viewer) => Some(viewer.read(cx).doc.title.clone()),
            Screen::Library => None,
        };
        h_flex()
            .flex_none()
            .px_4()
            .py_2()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .when_some(lecture, |bar, title| {
                bar.child(
                    Button::new("back-to-library")
                        .small()
                        .ghost()
                        .label(format!("← {}", m.org.back_to_library))
                        .on_click(cx.listener(|this, _, window, cx| this.back_to_library(window, cx))),
                )
                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(title))
            })
            .when(matches!(self.screen, Screen::Library), |bar| {
                bar.child(div().font_weight(FontWeight::BOLD).child("easy-study"))
                    .child(div().text_sm().text_color(theme.muted_foreground).child(place))
            })
            .child(div().flex_1())
            .when(!server_version.is_empty() && matches!(self.screen, Screen::Library), |bar| {
                bar.child(div().text_xs().text_color(theme.muted_foreground).child(format!("server {server_version} · app {VERSION}")))
            })
            .child(Button::new("change-connection").small().outline().label(m.main.change_connection).on_click(|_, window, cx| {
                window.dispatch_action(Box::new(ChangeConnection), cx);
            }))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.screen {
            Screen::Library => self.render_library(window, cx).into_any_element(),
            Screen::Lecture(viewer) => viewer.clone().into_any_element(),
        };
        v_flex_full().child(self.render_top_bar(cx)).child(div().flex_1().min_h_0().child(body))
    }
}

fn v_flex_full() -> Div {
    div().size_full().flex().flex_col()
}
