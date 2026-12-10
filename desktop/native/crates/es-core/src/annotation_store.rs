//! The annotations of one open lecture (DESIGN §25; web/src/lib/annotations/store.ts) as a state machine without I/O:
//! the slide documents near the focused slide, one write queue per slide and the undo history. The app runs the
//! requests it asks for (`next_patch`, the slides to load) and reports back what came of them.
//!
//! Writes are optimistic: `mutate` applies the ops locally with the reducer the server uses (apply_ops); the app then
//! PATCHes them — one request in flight per slide, ops arriving meanwhile go out in the next one. A 409 (another device
//! wrote first) is rebased: the server's document plus our ops, retried once; a second 409 takes the server's document
//! and says so. A network failure keeps the local state, retries once, then marks the slide unsaved until a later
//! write succeeds; a write that only adds, refused because the slide is full, drops just those items.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::annotations::{apply_ops, applied, can_hide_marker, empty_slide_annotations, fits_slide, items_after, rebase_ops, slide_full, stamp_room};
use crate::history::{History, entry_item_id};
use crate::types::{AnnotationEvent, AnnotationOp, MAX_ANNOTATION_ITEMS, MAX_ANNOTATION_OPS, SlideAnnotations};

/// A failed write is sent again after this long, once (ms).
pub const NETWORK_RETRY_MS: u64 = 2000;
/// A failed slide load is not asked for again before this long (ms).
pub const LOAD_RETRY_MS: u64 = 30_000;
/// Slide documents farther than this from the focused slide are dropped.
pub const KEEP_RADIUS: u32 = 24;
/// Slides within ±ceil(LOAD_RADIUS / zoom) of the focused one are loaded.
pub const LOAD_RADIUS: f32 = 3.;
pub const MAX_LOAD_RADIUS: u32 = 12;

/// Why a mutation was not made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The ops change nothing (or the store stopped).
    Unchanged,
    /// MAX_ANNOTATION_ITEMS items other than 펜 strokes.
    TooManyItems,
    /// MAX_HIDDEN_MARKERS.
    TooManyHidden,
    /// The strokes or the document's size (MAX_INK_STROKES, MAX_SLIDE_ANNOTATION_BYTES).
    TooMuchOnSlide,
}

/// What ⌘Z / ⇧⌘Z did: the slide and item it was about (to show where), and the cap that refused it, if one did
/// (the entry moved to the other stack all the same).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub slide: u32,
    pub item: Option<String>,
    pub refused: Option<Refusal>,
}

/// A PATCH to send: `ops` on top of `base_rev`.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub slide: u32,
    pub base_rev: u32,
    pub ops: Vec<AnnotationOp>,
}

/// How a PATCH failed.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// 409 with the document as stored now.
    Conflict(SlideAnnotations),
    /// 409 without one: the lecture is at another deck, or its deck is being swapped.
    DeckChanged(String),
    /// No answer (offline, the server down).
    Network,
    /// Refused (400: an item the server does not take, a cap; 404: the slide is gone).
    Refused { status: u16, message: String },
}

/// What the app tells the user after a failed write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Two 409s in a row: the server's document replaced ours.
    ConflictReloaded,
    /// A write that only added was refused because the slide is full.
    TooMuchOnSlide,
    SaveFailed(String),
    /// The deck changed: the app loads the lecture again.
    DeckChanged(String),
}

/// What the app does after a failed write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AfterFailure {
    /// Send the slide's queue now (a rebase, or what waits behind dropped adds).
    pub flush: bool,
    /// Send it again after NETWORK_RETRY_MS.
    pub retry_later: bool,
    /// Load the slide again.
    pub refetch: bool,
    pub notice: Option<Notice>,
}

/// What the app does after an event of the lecture's stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AfterEvent {
    /// Load this slide again (a gap in the revs).
    pub refetch: Option<u32>,
    /// The summary changed.
    pub summary: bool,
    /// The deck was swapped: the store stopped; the app loads the lecture again.
    pub deck: bool,
}

#[derive(Clone, Debug, Default)]
struct WriteState {
    /// Ops applied locally, not sent yet.
    pending: Vec<AnnotationOp>,
    /// The request on its way.
    inflight: Option<Vec<AnnotationOp>>,
    /// The request in flight is the retry after a 409 rebase.
    rebased: bool,
    /// The request in flight is the retry after a network error.
    network_retried: bool,
    /// An event with a newer rev arrived during the flight: refetch afterwards.
    stale: bool,
}

#[derive(Debug, Default)]
pub struct DocAnnotations {
    /// The loaded slide documents (optimistic: local ops applied).
    pub slides: HashMap<u32, SlideAnnotations>,
    /// Slides whose last write failed (저장 안 됨).
    pub unsaved: BTreeSet<u32>,
    pub history: History,
    /// The deck was swapped: nothing is written or loaded any more.
    pub stopped: bool,
    writes: HashMap<u32, WriteState>,
}

impl DocAnnotations {
    pub fn new() -> DocAnnotations {
        DocAnnotations::default()
    }

    pub fn slide(&self, slide: u32) -> Option<&SlideAnnotations> {
        self.slides.get(&slide)
    }

    /// A slide with writes not acknowledged yet.
    pub fn busy(&self, slide: u32) -> bool {
        self.writes.get(&slide).is_some_and(|w| w.inflight.is_some() || !w.pending.is_empty())
    }

    /// Anything not written yet, on any slide.
    pub fn saving(&self) -> bool {
        self.writes.keys().any(|&s| self.busy(s))
    }

    /// Apply ops to a slide optimistically (and record them for undo unless `undoable` is false); the app then sends
    /// `next_patch`. A slide not loaded yet starts from an empty document (the write's 409 rebases onto the server's).
    pub fn mutate(&mut self, slide: u32, ops: &[AnnotationOp], undoable: bool, now: u64) -> Result<(), Refusal> {
        if self.stopped || ops.is_empty() {
            return Err(Refusal::Unchanged);
        }
        let doc = self.slides.get(&slide).cloned().unwrap_or_else(|| empty_slide_annotations(slide));
        if items_after(&doc, ops) > MAX_ANNOTATION_ITEMS as i64 {
            return Err(Refusal::TooManyItems);
        }
        if ops.iter().any(|op| matches!(op, AnnotationOp::HideMarker { .. })) && !can_hide_marker(&doc) {
            return Err(Refusal::TooManyHidden);
        }
        let mut next = doc.clone();
        if !apply_ops(&mut next, ops) {
            return Err(Refusal::Unchanged);
        }
        if ops.iter().any(|op| matches!(op, AnnotationOp::Add { .. } | AnnotationOp::Update { .. })) {
            let w = self.writes.get(&slide);
            let waiting: Vec<AnnotationOp> =
                w.iter().flat_map(|w| w.inflight.iter().flatten().chain(&w.pending)).chain(ops).cloned().collect();
            if !fits_slide(&next, stamp_room(&next, &waiting)) {
                return Err(Refusal::TooMuchOnSlide);
            }
        }
        if undoable {
            self.history.record(slide, &doc, ops, now);
        }
        self.slides.insert(slide, next);
        self.writes.entry(slide).or_default().pending.extend_from_slice(ops);
        Ok(())
    }

    /// The next PATCH of a slide, if one is due (none in flight, something pending): at most MAX_ANNOTATION_OPS ops,
    /// the rest in the next one.
    pub fn next_patch(&mut self, slide: u32) -> Option<Patch> {
        if self.stopped {
            return None;
        }
        let base_rev = self.slides.get(&slide).map_or(0, |d| d.rev);
        let w = self.writes.get_mut(&slide)?;
        if w.inflight.is_some() || w.pending.is_empty() {
            return None;
        }
        let rest = w.pending.split_off(w.pending.len().min(MAX_ANNOTATION_OPS));
        let ops = std::mem::replace(&mut w.pending, rest);
        w.inflight = Some(ops.clone());
        Some(Patch { slide, base_rev, ops })
    }

    /// The slides with something to send and nothing in flight (after the connection came back).
    pub fn waiting(&mut self) -> Vec<u32> {
        let mut out: Vec<u32> = self.writes.iter_mut().filter(|(_, w)| w.inflight.is_none() && !w.pending.is_empty()).map(|(&s, w)| {
            w.network_retried = false;
            s
        }).collect();
        out.sort_unstable();
        out
    }

    /// A document from the server (a fetch, a write's answer, a 409's `current`) with the ops not acknowledged yet on
    /// top of it. A stale answer (an event applied meanwhile) is ignored.
    pub fn reconcile(&mut self, slide: u32, fetched: SlideAnnotations) {
        if self.slides.get(&slide).is_some_and(|held| fetched.rev < held.rev) {
            return;
        }
        let local: Vec<AnnotationOp> = self.writes.get(&slide).iter().flat_map(|w| w.inflight.iter().flatten().chain(&w.pending)).cloned().collect();
        let doc = if local.is_empty() { fetched } else { applied(&fetched, &local) };
        self.slides.insert(slide, doc);
    }

    /// A slide was loaded.
    pub fn fetched(&mut self, slide: u32, doc: SlideAnnotations) {
        if !self.stopped {
            self.reconcile(slide, doc);
        }
    }

    /// A PATCH succeeded with the slide as stored now; whether to load the slide again (an event came during the flight).
    pub fn patched(&mut self, slide: u32, doc: SlideAnnotations) -> bool {
        let w = self.writes.entry(slide).or_default();
        w.inflight = None;
        w.rebased = false;
        w.network_retried = false;
        let stale = std::mem::take(&mut w.stale);
        if self.stopped {
            return false;
        }
        self.unsaved.remove(&slide);
        self.reconcile(slide, doc);
        stale
    }

    /// A PATCH failed.
    pub fn failed(&mut self, slide: u32, failure: Failure) -> AfterFailure {
        let w = self.writes.entry(slide).or_default();
        let ops = w.inflight.take().unwrap_or_default();
        if self.stopped {
            return AfterFailure::default();
        }
        match failure {
            Failure::DeckChanged(message) => {
                self.stop();
                AfterFailure { notice: Some(Notice::DeckChanged(message)), ..Default::default() }
            }
            Failure::Conflict(current) => {
                if !w.rebased {
                    // Another device wrote first: their document, our ops on top (those that still apply), sent again.
                    w.rebased = true;
                    let rebased = rebase_ops(&current, &ops);
                    let base = applied(&current, &rebased);
                    let rest = rebase_ops(&base, &w.pending);
                    w.pending = rebased.into_iter().chain(rest).collect();
                    let doc = applied(&current, &w.pending);
                    self.slides.insert(slide, doc);
                    return AfterFailure { flush: true, ..Default::default() };
                }
                // Twice in a row: take theirs and say so.
                w.rebased = false;
                w.pending.clear();
                w.stale = false;
                self.slides.insert(slide, current);
                self.history.prune_slide(slide);
                AfterFailure { notice: Some(Notice::ConflictReloaded), ..Default::default() }
            }
            Failure::Network => {
                // Keep the local state, try once more soon, then show it on the slide.
                let mut pending = ops;
                pending.append(&mut w.pending);
                w.pending = pending;
                if !w.network_retried {
                    w.network_retried = true;
                    AfterFailure { retry_later: true, ..Default::default() }
                } else {
                    self.unsaved.insert(slide);
                    AfterFailure::default()
                }
            }
            Failure::Refused { status, message } => {
                let all_adds = ops.iter().all(|op| matches!(op, AnnotationOp::Add { .. }));
                let waiting: Vec<AnnotationOp> = ops.iter().chain(&w.pending).cloned().collect();
                if status == 400 && all_adds && self.slides.get(&slide).is_some_and(|held| slide_full(held, stamp_room(held, &waiting))) {
                    return self.drop_refused_adds(slide, &ops);
                }
                w.rebased = false;
                w.pending.clear();
                self.history.prune_slide(slide);
                AfterFailure { refetch: true, notice: Some(Notice::SaveFailed(message)), ..Default::default() }
            }
        }
    }

    /// The adds of a refused write leave the slide (and the ops waiting that touch those items, and the undo entries
    /// that only made them); what waits behind them is sent.
    fn drop_refused_adds(&mut self, slide: u32, ops: &[AnnotationOp]) -> AfterFailure {
        let ids: HashSet<String> = ops.iter().filter_map(|op| if let AnnotationOp::Add { item } = op { Some(item.id.clone()) } else { None }).collect();
        let w = self.writes.entry(slide).or_default();
        w.rebased = false;
        w.pending.retain(|op| match op {
            AnnotationOp::Add { item } => !ids.contains(&item.id),
            AnnotationOp::Update { id, .. } | AnnotationOp::Remove { id } => !ids.contains(id),
            _ => true,
        });
        let refetch = std::mem::take(&mut w.stale);
        if let Some(held) = self.slides.get_mut(&slide) {
            let removes: Vec<AnnotationOp> = ids.iter().map(|id| AnnotationOp::Remove { id: id.clone() }).collect();
            apply_ops(held, &removes);
        }
        self.history.drop_adds(slide, &ids);
        AfterFailure { flush: true, refetch, notice: Some(Notice::TooMuchOnSlide), ..Default::default() }
    }

    /// An event of the lecture's stream.
    pub fn event(&mut self, event: &AnnotationEvent) -> AfterEvent {
        if self.stopped {
            return AfterEvent::default();
        }
        match event {
            AnnotationEvent::Ping | AnnotationEvent::Qa { .. } => AfterEvent::default(),
            AnnotationEvent::Summary => AfterEvent { summary: true, ..Default::default() },
            AnnotationEvent::Deck { .. } => {
                self.stop();
                AfterEvent { deck: true, ..Default::default() }
            }
            AnnotationEvent::Slide { slide, rev, updated_at, ops } => {
                let Some(held) = self.slides.get(slide) else { return AfterEvent::default() };
                if *rev <= held.rev {
                    return AfterEvent::default();
                }
                let held_rev = held.rev;
                if let Some(w) = self.writes.get_mut(slide)
                    && w.inflight.is_some()
                {
                    w.stale = true;
                    return AfterEvent::default();
                }
                if *rev == held_rev + 1 {
                    let held = self.slides.get_mut(slide).expect("held");
                    apply_ops(held, ops);
                    held.rev = *rev;
                    held.updated_at = updated_at.clone();
                    AfterEvent::default()
                } else {
                    AfterEvent { refetch: Some(*slide), ..Default::default() }
                }
            }
            AnnotationEvent::SlideReset { annotations } => {
                let slide = annotations.slide;
                let Some(held) = self.slides.get(&slide) else { return AfterEvent::default() };
                if annotations.rev <= held.rev {
                    return AfterEvent::default();
                }
                if let Some(w) = self.writes.get_mut(&slide)
                    && w.inflight.is_some()
                {
                    w.stale = true;
                    return AfterEvent::default();
                }
                self.reconcile(slide, annotations.clone());
                AfterEvent::default()
            }
        }
    }

    /// The deck was swapped: no more writes or loads; what waits is dropped (numbered in the old deck).
    pub fn stop(&mut self) {
        self.stopped = true;
        for w in self.writes.values_mut() {
            w.pending.clear();
        }
    }

    /// The viewer's focus moved (or the zoom changed): the slides to load — within ±ceil(LOAD_RADIUS / zoom) of the
    /// focused one, not held yet — and those farther than KEEP_RADIUS are dropped (unless they are being written).
    pub fn set_window(&mut self, focus: u32, zoom: f32, page_count: u32) -> Vec<u32> {
        let radius = MAX_LOAD_RADIUS.min((LOAD_RADIUS / zoom.max(0.1)).ceil() as u32);
        let far: Vec<u32> = self.slides.keys().copied().filter(|&s| s.abs_diff(focus) > KEEP_RADIUS && !self.busy(s)).collect();
        for s in far {
            self.slides.remove(&s);
        }
        if self.stopped {
            return Vec::new();
        }
        (focus.saturating_sub(radius).max(1)..=(focus + radius).min(page_count)).filter(|s| !self.slides.contains_key(s)).collect()
    }

    /// Undo the most recent edit of the lecture (wherever it is): the slide and item it touched.
    pub fn undo(&mut self, now: u64) -> Option<Step> {
        self.step(true, now)
    }

    pub fn redo(&mut self, now: u64) -> Option<Step> {
        self.step(false, now)
    }

    fn step(&mut self, undo: bool, now: u64) -> Option<Step> {
        loop {
            let entry = if undo { self.history.pop_undo()? } else { self.history.pop_redo()? };
            let ops = if undo { &entry.undo } else { &entry.redo };
            if self.slides.get(&entry.slide).is_some_and(|doc| apply_ops(&mut doc.clone(), ops)) {
                // A cap may still refuse it (the slide filled up meanwhile): the entry stays moved and nothing else is
                // undone in its place, as in the web client (which toasts the refusal).
                let refused = self.mutate(entry.slide, ops, false, now).err().filter(|r| *r != Refusal::Unchanged);
                return Some(Step { slide: entry.slide, item: entry_item_id(&entry).map(str::to_string), refused });
            }
            // Its items vanished (another device deleted them) or the slide is no longer held: drop the entry.
            if undo {
                self.history.redo.pop();
            } else {
                self.history.undo.pop();
            }
        }
    }
}

/// A slide document from the server or empty (the document a slide starts from before it is loaded).
pub fn empty(slide: u32) -> SlideAnnotations {
    empty_slide_annotations(slide)
}
