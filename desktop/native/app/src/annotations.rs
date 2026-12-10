//! The 필기 of the open lecture (DESIGN §25), as the server has it: es_core::annotation_store::DocAnnotations run against
//! the API. Writes are optimistic (the slide shows them at once) and go out one PATCH per slide at a time, with this
//! app's client id so its own writes are not sent back on the stream; the lecture's event stream (a thread: the client
//! blocks) brings other devices' edits. The slides near the focused one are loaded, the far ones dropped. The text
//! layouts (word boxes, for 형광펜 snapping and 텍스트 형광) are asked for when a highlight tool presses on a slide.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_api::{
    AnnotationEvent, AnnotationOp, AnnotationSummary, ApiError, Client, DocMeta, ItemKind, PatchSlideAnnotationsRequest, SlideAnnotations, SlideTextLayout, WriteError,
};
use es_core::annotation_store::{AfterFailure, DocAnnotations, Failure, LOAD_RETRY_MS, NETWORK_RETRY_MS, Notice, Refusal, Step};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::*;

/// How long the stream waits before connecting again after it ended or failed.
const RECONNECT: Duration = Duration::from_secs(2);
/// A text layout the server is still making is asked for again after this long.
const LAYOUT_RETRY: Duration = Duration::from_secs(5);
/// The summary (the 메모 tab) is fetched again this long after the last change that touched it.
const SUMMARY_DEBOUNCE: Duration = Duration::from_millis(400);

/// What the window shows or does for the store.
pub enum AnnotationsEvent {
    /// A toast: the text, and whether it is an error.
    Notice(String, bool),
    /// The lecture's deck was swapped elsewhere (DESIGN §28): `rev`, and the old slides' new numbers when known.
    DeckChanged { rev: u32, old_to_new: Option<Vec<Option<u32>>> },
}

/// A slide's word boxes: being asked for, there, or not (yet).
pub enum TextLayout {
    Loading,
    Ready(Arc<SlideTextLayout>),
    /// None now; `pending`: the server is still making them (asked again after LAYOUT_RETRY).
    Missing { pending: bool, at: Instant },
}

pub struct Annotations {
    pub doc_id: String,
    deck_rev: u32,
    page_count: u32,
    client: Arc<Client>,
    /// Sent with writes and on the stream (the server does not echo our own writes).
    client_id: String,
    pub core: DocAnnotations,
    loading: HashSet<u32>,
    failed_at: HashMap<u32, Instant>,
    pub layouts: HashMap<u32, TextLayout>,
    /// The stream's thread stops at its next event (the server pings) once this is false.
    live: Arc<AtomicBool>,
    focus: u32,
    zoom: f32,
    /// Every memo of the lecture and the slides' counts (GET …/annotations), for the 메모 tab; its last error.
    pub summary: Option<AnnotationSummary>,
    pub summary_error: Option<String>,
    summary_gen: u64,
    /// Every tag of the library (GET /api/annotations/tags), asked for once when a memo's tags are edited.
    library_tags: Option<Vec<es_api::TagCount>>,
}

impl EventEmitter<AnnotationsEvent> for Annotations {}

impl Drop for Annotations {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Relaxed);
    }
}

/// Random bytes for ids (an item's `an-…`, the client id): the std hasher's random keys, mixed with the clock.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let mut filled = 0;
    while filled < N {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_usize(filled);
        for b in h.finish().to_le_bytes() {
            if filled < N {
                out[filled] = b;
                filled += 1;
            }
        }
    }
    out
}

/// Milliseconds since the epoch (the undo history's clock).
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Now as the server writes times (an item's createdAt / updatedAt; the server replaces updatedAt).
pub fn now_iso() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

impl Annotations {
    pub fn new(doc: &DocMeta, client: Arc<Client>, focus: u32, cx: &mut Context<Self>) -> Self {
        let mut this = Annotations {
            doc_id: doc.id.clone(),
            deck_rev: doc.deck_rev.unwrap_or(0),
            page_count: doc.page_count,
            client,
            client_id: es_core::annotations::new_client_id(random_bytes()),
            core: DocAnnotations::new(),
            loading: HashSet::new(),
            failed_at: HashMap::new(),
            layouts: HashMap::new(),
            live: Arc::new(AtomicBool::new(true)),
            focus,
            zoom: 1.,
            summary: None,
            summary_error: None,
            summary_gen: 0,
            library_tags: None,
        };
        this.listen(cx);
        this.load_summary(cx);
        this.set_window(focus, 1., cx);
        this
    }

    pub fn slide(&self, slide: u32) -> Option<&SlideAnnotations> {
        self.core.slide(slide)
    }

    // ---- loading --------------------------------------------------------------------------------------------------

    /// The viewer's focus moved (or the zoom changed): load the slides in view, drop the far ones.
    pub fn set_window(&mut self, focus: u32, zoom: f32, cx: &mut Context<Self>) {
        self.focus = focus;
        self.zoom = zoom;
        for slide in self.core.set_window(focus, zoom, self.page_count) {
            self.load(slide, false, cx);
        }
    }

    /// Asks for a slide's document (`force`: also when one failed a moment ago).
    fn load(&mut self, slide: u32, force: bool, cx: &mut Context<Self>) {
        if self.core.stopped || !self.loading.insert(slide) {
            return;
        }
        if !force && self.failed_at.get(&slide).is_some_and(|at| at.elapsed() < Duration::from_millis(LOAD_RETRY_MS)) {
            self.loading.remove(&slide);
            return;
        }
        let (client, doc_id) = (self.client.clone(), self.doc_id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.slide_annotations(&doc_id, slide) }).await;
            let _ = this.update(cx, |this, cx| {
                this.loading.remove(&slide);
                match result {
                    Ok(doc) => {
                        this.failed_at.remove(&slide);
                        this.core.fetched(slide, doc);
                    }
                    Err(_) => {
                        this.failed_at.insert(slide, Instant::now());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The word boxes of a slide when they are here (not asked for).
    pub fn ready_layout(&self, slide: u32) -> Option<Arc<SlideTextLayout>> {
        match self.layouts.get(&slide) {
            Some(TextLayout::Ready(layout)) => Some(layout.clone()),
            _ => None,
        }
    }

    /// The word boxes of a slide, asked for once (again after LAYOUT_RETRY while the server makes them).
    pub fn text_layout(&mut self, slide: u32, cx: &mut Context<Self>) -> Option<Arc<SlideTextLayout>> {
        match self.layouts.get(&slide) {
            Some(TextLayout::Ready(layout)) => return Some(layout.clone()),
            Some(TextLayout::Loading) => return None,
            Some(TextLayout::Missing { pending: false, .. }) => return None,
            Some(TextLayout::Missing { pending: true, at }) if at.elapsed() < LAYOUT_RETRY => return None,
            _ => {}
        }
        self.layouts.insert(slide, TextLayout::Loading);
        let (client, doc_id) = (self.client.clone(), self.doc_id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.text_layout(&doc_id, slide) }).await;
            let _ = this.update(cx, |this, cx| {
                let state = match result {
                    Ok(Ok(layout)) => TextLayout::Ready(Arc::new(layout)),
                    Ok(Err(pending)) => TextLayout::Missing { pending, at: Instant::now() },
                    Err(_) => TextLayout::Missing { pending: true, at: Instant::now() },
                };
                this.layouts.insert(slide, state);
                cx.notify();
            });
        })
        .detach();
        None
    }

    pub fn client(&self) -> Arc<Client> {
        self.client.clone()
    }

    /// Fetches the summary now (the 메모 tab's 새로고침, the first time).
    pub fn load_summary(&mut self, cx: &mut Context<Self>) {
        self.summary_gen += 1;
        let gen_ = self.summary_gen;
        let (client, doc_id) = (self.client.clone(), self.doc_id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.annotation_summary(&doc_id) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.summary_gen != gen_ {
                    return;
                }
                match result {
                    Ok(summary) => {
                        this.summary = Some(summary);
                        this.summary_error = None;
                    }
                    Err(e) => this.summary_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetches the summary again once changes stop coming for a moment.
    fn summary_soon(&mut self, cx: &mut Context<Self>) {
        self.summary_gen += 1;
        let gen_ = self.summary_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SUMMARY_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                if this.summary_gen == gen_ {
                    this.load_summary(cx);
                }
            });
        })
        .detach();
    }

    /// The library's tags, asked for once (when a memo is first edited).
    pub fn want_library_tags(&mut self, cx: &mut Context<Self>) {
        if self.library_tags.is_none() {
            self.library_tags = Some(Vec::new());
            let client = self.client.clone();
            cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move { client.annotation_tags() }).await;
                if let Ok(tags) = result {
                    let _ = this.update(cx, |this, cx| {
                        this.library_tags = Some(tags.tags);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    /// The tags a memo's tag field suggests: this lecture's (the summary's), then the library's.
    pub fn tag_candidates(&self) -> Vec<es_api::TagCount> {
        let mut out = self.summary.as_ref().map(|s| s.tags.clone()).unwrap_or_default();
        out.extend(self.library_tags.iter().flatten().cloned());
        out
    }

    /// Deletes a memo from the 메모 tab: its slide is loaded first when it is not held (a far slide).
    pub fn remove_memo(&mut self, slide: u32, id: String, cx: &mut Context<Self>) {
        let remove = move |this: &mut Self, cx: &mut Context<Self>| {
            let held = this.core.slide(slide).is_some_and(|d| d.items.iter().any(|it| it.id == id && matches!(it.kind, ItemKind::Memo { .. })));
            if held {
                this.mutate(slide, vec![AnnotationOp::Remove { id: id.clone() }], true, cx);
            } else {
                cx.emit(AnnotationsEvent::Notice(es_i18n::msg().memos.already_deleted.to_string(), false));
                this.summary_soon(cx);
            }
        };
        if self.core.slide(slide).is_some() {
            remove(self, cx);
            return;
        }
        let (client, doc_id) = (self.client.clone(), self.doc_id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.slide_annotations(&doc_id, slide) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(doc) = result {
                    this.core.fetched(slide, doc);
                }
                remove(this, cx);
            });
        })
        .detach();
    }

    // ---- writes ---------------------------------------------------------------------------------------------------

    /// Applies ops to a slide (shown at once, recorded for undo when `undoable`) and sends them; false when they change nothing or a
    /// cap refuses them (a toast says which).
    pub fn mutate(&mut self, slide: u32, ops: Vec<AnnotationOp>, undoable: bool, cx: &mut Context<Self>) -> bool {
        match self.core.mutate(slide, &ops, undoable, now_ms()) {
            Ok(()) => {
                self.flush(slide, cx);
                cx.notify();
                true
            }
            Err(refusal) => {
                self.refused(&refusal, cx);
                false
            }
        }
    }

    /// Sends the slide's next PATCH, if one is due.
    fn flush(&mut self, slide: u32, cx: &mut Context<Self>) {
        let Some(patch) = self.core.next_patch(slide) else { return };
        let (client, doc_id, deck_rev, client_id) = (self.client.clone(), self.doc_id.clone(), self.deck_rev, self.client_id.clone());
        cx.spawn(async move |this, cx| {
            let request = PatchSlideAnnotationsRequest { base_rev: patch.base_rev, ops: patch.ops };
            let result = cx
                .background_executor()
                .spawn(async move { client.patch_slide_annotations(&doc_id, slide, deck_rev, &client_id, &request) })
                .await;
            let _ = this.update(cx, |this, cx| this.written(slide, result, cx));
        })
        .detach();
    }

    fn written(&mut self, slide: u32, result: Result<SlideAnnotations, WriteError>, cx: &mut Context<Self>) {
        let failure = match result {
            Ok(doc) => {
                if self.core.patched(slide, doc) {
                    self.load(slide, true, cx);
                }
                self.summary_soon(cx);
                self.flush(slide, cx);
                cx.notify();
                return;
            }
            Err(WriteError::Conflict(current)) => Failure::Conflict(*current),
            Err(WriteError::Api(ApiError::Transport(_))) => Failure::Network,
            Err(WriteError::Api(ApiError::Status { status: 409, message })) => Failure::DeckChanged(message),
            Err(WriteError::Api(ApiError::Status { status, message })) => Failure::Refused { status, message },
            Err(WriteError::Api(ApiError::Unauthorized(message))) => Failure::Refused { status: 401, message },
            Err(WriteError::Api(ApiError::Decode(message))) => Failure::Refused { status: 0, message },
        };
        let deck = matches!(failure, Failure::DeckChanged(_));
        let after = self.core.failed(slide, failure);
        self.after_failure(slide, after, cx);
        if deck {
            cx.emit(AnnotationsEvent::DeckChanged { rev: self.deck_rev + 1, old_to_new: None });
        }
        cx.notify();
    }

    fn after_failure(&mut self, slide: u32, after: AfterFailure, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().annot;
        if let Some(notice) = after.notice {
            let (text, error) = match notice {
                Notice::ConflictReloaded => (m.conflict_reloaded.to_string(), false),
                Notice::TooMuchOnSlide => (m.too_much_on_slide.to_string(), true),
                Notice::SaveFailed(reason) => ((m.save_failed)(&reason), true),
                Notice::DeckChanged(message) => (message, false),
            };
            cx.emit(AnnotationsEvent::Notice(text, error));
        }
        if after.refetch {
            self.load(slide, true, cx);
        }
        if after.flush {
            self.flush(slide, cx);
        }
        if after.retry_later {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(NETWORK_RETRY_MS)).await;
                let _ = this.update(cx, |this, cx| this.flush(slide, cx));
            })
            .detach();
        }
    }

    /// Sends every slide's unsent ops (the stream came back: the server can be reached again).
    fn flush_all(&mut self, cx: &mut Context<Self>) {
        for slide in self.core.waiting() {
            self.flush(slide, cx);
        }
    }

    /// ⌘Z: the most recent edit of the lecture, wherever it is; the slide it was on.
    pub fn undo(&mut self, cx: &mut Context<Self>) -> Option<(u32, Option<String>)> {
        let step = self.core.undo(now_ms());
        self.after_step(step, cx)
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) -> Option<(u32, Option<String>)> {
        let step = self.core.redo(now_ms());
        self.after_step(step, cx)
    }

    /// Sends what the step changed, or says which cap refused it (the step is used up all the same).
    fn after_step(&mut self, step: Option<Step>, cx: &mut Context<Self>) -> Option<(u32, Option<String>)> {
        let step = step?;
        match &step.refused {
            Some(refusal) => self.refused(refusal, cx),
            None => self.flush(step.slide, cx),
        }
        cx.notify();
        Some((step.slide, step.item))
    }

    fn refused(&mut self, refusal: &Refusal, cx: &mut Context<Self>) {
        let m = &es_i18n::msg().annot;
        let text = match refusal {
            Refusal::Unchanged => return,
            Refusal::TooManyItems => (m.too_many_items)(es_api::MAX_ANNOTATION_ITEMS),
            Refusal::TooManyHidden => m.too_many_hidden.to_string(),
            Refusal::TooMuchOnSlide => m.too_much_on_slide.to_string(),
        };
        cx.emit(AnnotationsEvent::Notice(text, true));
    }

    // ---- the stream -----------------------------------------------------------------------------------------------

    /// The lecture's event stream on a thread of its own, connected again after it ends, its events applied here.
    fn listen(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = mpsc::unbounded::<Option<AnnotationEvent>>();
        let (client, doc_id, client_id, live) = (self.client.clone(), self.doc_id.clone(), self.client_id.clone(), self.live.clone());
        std::thread::Builder::new()
            .name("annotation-events".into())
            .spawn(move || {
                let mut first = true;
                while live.load(Ordering::Relaxed) {
                    // A reconnect: what was missed is loaded again (None asks for that).
                    if !first && tx.unbounded_send(None).is_err() {
                        return;
                    }
                    first = false;
                    let _ = client.annotation_events(&doc_id, &client_id, |event| {
                        if let Some(event) = event
                            && tx.unbounded_send(Some(event)).is_err()
                        {
                            return false;
                        }
                        live.load(Ordering::Relaxed)
                    });
                    std::thread::sleep(RECONNECT);
                }
            })
            .ok();
        cx.spawn(async move |this, cx| {
            while let Some(event) = rx.next().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn on_event(&mut self, event: Option<AnnotationEvent>, cx: &mut Context<Self>) {
        let Some(event) = event else {
            self.resync(cx);
            return;
        };
        let after = self.core.event(&event);
        if let Some(slide) = after.refetch {
            self.load(slide, true, cx);
        }
        if after.summary || matches!(event, AnnotationEvent::Slide { .. } | AnnotationEvent::SlideReset { .. }) {
            self.summary_soon(cx);
        }
        if after.deck
            && let AnnotationEvent::Deck { rev, old_to_new, .. } = event
        {
            self.live.store(false, Ordering::Relaxed);
            cx.emit(AnnotationsEvent::DeckChanged { rev, old_to_new: Some(old_to_new) });
        }
        cx.notify();
    }

    /// After a reconnect: every held slide not being written is loaded again, and what waits is sent.
    fn resync(&mut self, cx: &mut Context<Self>) {
        let held: Vec<u32> = self.core.slides.keys().copied().filter(|&s| !self.core.busy(s)).collect();
        for slide in held {
            self.load(slide, true, cx);
        }
        self.flush_all(cx);
        self.summary_soon(cx);
    }
}
