//! The live views of recordings (web/src/lib/recording/feeds.ts; DESIGN §22): es_core's Feeds, with their effects
//! run here — the transcript loaded on a background thread, one SSE stream per shown recording on a thread of its own
//! (es_core's EventsClient decides when to open, close and reopen it), and the timers as tasks. The live strip and
//! the 녹음 tab watch a recording while they show it, and re-render on FeedsChanged.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use es_api::Client;
use es_core::recording::events::{EventsClient, EventsEffect, EventsOptions, EventsTimer, parse_recording_event, segment_id_of};
use es_core::recording::feeds::{FeedEffect, FeedSnapshot, FeedTimer, Feeds};
use es_core::types::{RecordingEvent, RecordingInfo, RecordingTranscript};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::*;

type Key = (String, String);

/// A recording's feed changed (its lecture, its id).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedsChanged(pub String, pub String);

/// What a stream thread reports.
enum StreamMsg {
    Opened(u64),
    /// A frame of stream `conn`, its event when it is one the app knows.
    Frame(u64, Option<RecordingEvent>),
    /// The stream ended (the server closed it, refused it, or the network failed).
    Ended(u64),
}

/// One recording's subscription: the client's decisions, its open streams and its timers.
struct Stream {
    events: EventsClient,
    /// Each open stream's "still wanted" flag (its thread stops at the next frame once it is false).
    conns: HashMap<u64, Arc<AtomicBool>>,
    timers: HashMap<EventsTimer, Task<()>>,
}

pub struct RecordingFeeds {
    client: Arc<Client>,
    feeds: Feeds,
    streams: HashMap<Key, Stream>,
    timers: HashMap<(Key, FeedTimer), Task<()>>,
    tx: mpsc::UnboundedSender<(Key, StreamMsg)>,
}

impl EventEmitter<FeedsChanged> for RecordingFeeds {}

impl RecordingFeeds {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = mpsc::unbounded::<(Key, StreamMsg)>();
        cx.spawn(async move |this, cx| {
            while let Some((key, msg)) = rx.next().await {
                if this.update(cx, |this, cx| this.on_stream(key, msg, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        RecordingFeeds { client, feeds: Feeds::default(), streams: HashMap::new(), timers: HashMap::new(), tx }
    }

    pub fn snapshot(&self, doc_id: &str, rid: &str) -> Option<&FeedSnapshot> {
        self.feeds.peek(doc_id, rid).map(|f| f.snapshot())
    }

    /// A view shows the recording: its transcript is loaded and kept up to date.
    pub fn watch(&mut self, doc_id: &str, rid: &str, info: Option<&RecordingInfo>, cx: &mut Context<Self>) {
        self.feeds.feed(doc_id, rid, info, false).watch();
        self.run(&(doc_id.into(), rid.into()), cx);
    }

    /// A view no longer shows it (the feed lingers a moment, then goes).
    pub fn unwatch(&mut self, doc_id: &str, rid: &str, cx: &mut Context<Self>) {
        if let Some(feed) = self.feeds.peek_mut(doc_id, rid) {
            feed.unwatch();
            self.run(&(doc_id.into(), rid.into()), cx);
        }
    }

    /// The server's word on a recording (a list, the recorder, a rename).
    pub fn update_info(&mut self, info: &RecordingInfo, cx: &mut Context<Self>) {
        let key = (info.doc_id.clone(), info.id.clone());
        if self.feeds.peek(&key.0, &key.1).is_none() {
            return;
        }
        self.feeds.update_info(info);
        self.run(&key, cx);
        self.changed(&key, cx);
    }

    /// A transcript the server answered (after the markers changed).
    pub fn set_transcript(&mut self, doc_id: &str, rid: &str, transcript: &RecordingTranscript, cx: &mut Context<Self>) {
        if let Some(feed) = self.feeds.peek_mut(doc_id, rid) {
            feed.set_transcript(transcript);
            let key = (doc_id.to_string(), rid.to_string());
            self.run(&key, cx);
            self.changed(&key, cx);
        }
    }

    /// An "AI 정밀 정렬" was started.
    pub fn start_aligning(&mut self, doc_id: &str, rid: &str, cx: &mut Context<Self>) {
        if let Some(feed) = self.feeds.peek_mut(doc_id, rid) {
            feed.start_aligning();
            let key = (doc_id.to_string(), rid.to_string());
            self.run(&key, cx);
            self.changed(&key, cx);
        }
    }

    /// A lecture's deck was swapped: its recordings' slides were renumbered.
    pub fn reload_doc(&mut self, doc_id: &str, cx: &mut Context<Self>) {
        self.feeds.reload_doc(doc_id);
        let keys: Vec<Key> = self.feeds.iter_mut().filter(|f| f.doc_id == doc_id).map(|f| (f.doc_id.clone(), f.rid.clone())).collect();
        for key in keys {
            self.run(&key, cx);
        }
    }

    /// The app came back (to the front, online): the streams waiting to reconnect do it now.
    pub fn reconnect_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<Key> = self.streams.keys().cloned().collect();
        for key in keys {
            if let Some(s) = self.streams.get_mut(&key) {
                s.events.reconnect_now();
            }
            self.run_stream(&key, cx);
        }
    }

    fn changed(&self, key: &Key, cx: &mut Context<Self>) {
        cx.emit(FeedsChanged(key.0.clone(), key.1.clone()));
        cx.notify();
    }

    // ---- the feed's effects -----------------------------------------------------------------------------------

    fn run(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(feed) = self.feeds.peek_mut(&key.0, &key.1) else { return };
        for effect in feed.take_effects() {
            match effect {
                FeedEffect::Load => self.load(key.clone(), cx),
                FeedEffect::StartStream { since } => {
                    let options = EventsOptions { since, ..EventsOptions::default() };
                    let mut events = EventsClient::new(options, crate::recorder::jitter());
                    events.start();
                    if let Some(old) = self.streams.insert(key.clone(), Stream { events, conns: HashMap::new(), timers: HashMap::new() }) {
                        close_all(old);
                    }
                    self.run_stream(key, cx);
                }
                FeedEffect::StopStream => {
                    if let Some(mut s) = self.streams.remove(key) {
                        s.events.stop();
                        close_all(s);
                    }
                }
                FeedEffect::SetTimer { timer, ms } => {
                    let k = key.clone();
                    let task = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(ms)).await;
                        let _ = this.update(cx, |this, cx| {
                            this.timers.remove(&(k.clone(), timer));
                            if let Some(feed) = this.feeds.peek_mut(&k.0, &k.1) {
                                feed.timer_fired(timer);
                            }
                            this.run(&k, cx);
                            this.changed(&k, cx);
                        });
                    });
                    self.timers.insert((key.clone(), timer), task);
                }
                FeedEffect::CancelTimer(timer) => {
                    self.timers.remove(&(key.clone(), timer));
                }
                FeedEffect::Dispose => {
                    self.feeds.remove(&key.0, &key.1);
                    self.timers.retain(|(k, _), _| k != key);
                    if let Some(s) = self.streams.remove(key) {
                        close_all(s);
                    }
                    return;
                }
            }
        }
    }

    fn load(&mut self, key: Key, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let (doc, rid) = key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { client.transcript(&doc, &rid) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(feed) = this.feeds.peek_mut(&key.0, &key.1) else { return };
                match result {
                    Ok(t) => feed.loaded(&t),
                    Err(e) => feed.load_failed(e.to_string()),
                }
                this.run(&key, cx);
                this.changed(&key, cx);
            });
        })
        .detach();
    }

    // ---- the stream's effects ---------------------------------------------------------------------------------

    fn run_stream(&mut self, key: &Key, cx: &mut Context<Self>) {
        let Some(s) = self.streams.get_mut(key) else { return };
        let mut state = None;
        for effect in s.events.take_effects() {
            match effect {
                EventsEffect::Open { conn, since } => {
                    let live = Arc::new(AtomicBool::new(true));
                    s.conns.insert(conn, live.clone());
                    open_stream(self.client.clone(), key.clone(), conn, since, live, self.tx.clone());
                }
                EventsEffect::Close { conn } => {
                    if let Some(live) = s.conns.remove(&conn) {
                        live.store(false, Ordering::Relaxed);
                    }
                }
                EventsEffect::SetTimer { timer, id, ms } => {
                    let k = key.clone();
                    let task = cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(ms)).await;
                        let _ = this.update(cx, |this, cx| {
                            if let Some(s) = this.streams.get_mut(&k) {
                                s.timers.remove(&timer);
                                s.events.timer_fired(timer, id);
                            }
                            this.run_stream(&k, cx);
                        });
                    });
                    s.timers.insert(timer, task);
                }
                EventsEffect::CancelTimer { timer } => {
                    s.timers.remove(&timer);
                }
                EventsEffect::State(st) => state = Some(st),
                // The login may have ended (remote mode): the next request says so where it matters.
                EventsEffect::ClosedByServer => {}
            }
        }
        if let Some(st) = state
            && let Some(feed) = self.feeds.peek_mut(&key.0, &key.1)
        {
            feed.set_connection(st);
            self.changed(key, cx);
        }
    }

    fn on_stream(&mut self, key: Key, msg: StreamMsg, cx: &mut Context<Self>) {
        let Some(s) = self.streams.get_mut(&key) else { return };
        match msg {
            StreamMsg::Opened(conn) => s.events.opened(conn),
            StreamMsg::Frame(conn, event) => {
                let deliver = s.events.frame(conn, event.as_ref().and_then(segment_id_of));
                if deliver
                    && let Some(event) = event
                    && let Some(feed) = self.feeds.peek_mut(&key.0, &key.1)
                    && feed.event(&event)
                {
                    self.run(&key, cx);
                    self.changed(&key, cx);
                }
            }
            StreamMsg::Ended(conn) => {
                s.conns.remove(&conn);
                s.events.error(conn, true);
            }
        }
        self.run_stream(&key, cx);
    }
}

fn close_all(s: Stream) {
    for live in s.conns.values() {
        live.store(false, Ordering::Relaxed);
    }
}

/// Stream `conn` on a thread of its own; its frames go to the entity until it is no longer wanted.
fn open_stream(client: Arc<Client>, key: Key, conn: u64, since: Option<u64>, live: Arc<AtomicBool>, tx: mpsc::UnboundedSender<(Key, StreamMsg)>) {
    let _ = std::thread::Builder::new().name("recording-events".into()).spawn(move || {
        let (doc, rid) = key.clone();
        let opened = || {
            let _ = tx.unbounded_send((key.clone(), StreamMsg::Opened(conn)));
        };
        let _ = client.recording_events(&doc, &rid, since, opened, |event| {
            if !live.load(Ordering::Relaxed) {
                return false;
            }
            let parsed = parse_recording_event(&event.event, &event.data);
            tx.unbounded_send((key.clone(), StreamMsg::Frame(conn, parsed))).is_ok()
        });
        if live.load(Ordering::Relaxed) {
            let _ = tx.unbounded_send((key, StreamMsg::Ended(conn)));
        }
    });
}
