//! The live lecture recorder (DESIGN §22; web/src/lib/recording/recorder.ts): one per connection, so it survives
//! switching lectures and tabs. It owns:
//! - capture: the microphone (es_audio::capture) → 100 ms blocks of 16 kHz s16le → 1 s chunks → the spool
//!   (es_audio::spool, the recording's files), on a pump thread;
//! - upload: a LiveUploader (es_core::recording::uploader) on its own thread per recording, one request in flight,
//!   offsets, backoff, pause / resume / stop;
//! - the clock: frames captured / 16 000; the viewer's slide-view events are stamped with it;
//! - recovery: at launch an unfinished recording comes back paused, its unsent audio is uploaded at once, and the
//!   student continues it ("이어서 녹음") or ends it ("끝내기").
//!
//! The decisions (what the snapshot holds, what a failure means, what a recording found in the spool becomes) are
//! es_core::recording::recorder's; the threads only move bytes. The UI reads `snapshot` and `level` (a 10 Hz tick
//! updates them while anything runs) and gets RecorderEvent for its toasts and the 녹음 tab.
//!
//! The microphone is opened only by a recording the student starts or continues (macOS asks for the permission the
//! first time). Tests replace it with `ToneCapture`.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use es_api::Client;
use es_api::recordings::CreateRecordingError;
use es_audio::capture::{MicEvent, Microphone};
use es_audio::spool::{Spool, SpoolStore};
use es_core::recording::pcm::{BLOCK_FRAMES, CHUNK_BYTES, PcmChunker, bytes_to_seconds};
use es_core::recording::persister::{ChunkPersister, Persisted};
use es_core::recording::recorder::{
    FatalNotice, MicProblem, RecorderPhase, RecorderSnapshot, RecoverAction, SLIDE_DEBOUNCE_MS, StartRefusal, StoreFailure,
    backlog_warning, can_resume, clock_seconds, fatal_notice, interrupted_of, last_part_lost, next_level, recover_action, slide_event_on_resume,
    slide_event_t, start_refusal, store_error_action,
};
use es_core::recording::store::{LocalPatch, LocalRecordingInit, RecordingStore, StoreError};
use es_core::recording::timeline::Span;
use es_core::recording::uploader::{LiveUploader, UploaderAction, UploaderEnd, UploaderEvent, UploaderFatal, UploaderOptions};
use es_core::types::{CreateLiveRecordingRequest, RecordingInfo, SlideViewEvent};
use gpui_kit::*;

/// How often the UI side looks at the threads while anything runs (the level meter, the clock, upload news).
const TICK: Duration = Duration::from_millis(100);
/// How long a pause or stop waits for the microphone's last block.
const FLUSH_WAIT: Duration = Duration::from_millis(1500);
/// How long an uploader that is replaced may take to end its request in flight.
const RETIRE_WAIT: Duration = Duration::from_secs(3);
/// While a login is needed (remote mode), how often the uploader tries again.
const AUTH_RETRY: Duration = Duration::from_secs(3);

pub(crate) fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0., |d| d.as_millis() as f64)
}

/// Numbers in [0, 1) for the jitter of retries (xorshift64*, seeded by the clock and a counter).
pub fn jitter() -> Box<dyn FnMut() -> f64 + Send> {
    static SEEDS: AtomicU64 = AtomicU64::new(0);
    let mut seed = (now_ms() as u64 ^ 0x9e37_79b9_7f4a_7c15).wrapping_add(SEEDS.fetch_add(0x632b_e59b_d9b4_e019, Ordering::Relaxed)) | 1;
    Box::new(move || {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        (seed.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    })
}

/// A recording's files, shared by the pump (audio) and the uploader (acks, events): one at a time. Lock order: the
/// writer, then the store; the uploader, then the store. So nothing that holds the store pokes the uploader.
type Store = Arc<Mutex<SpoolStore>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The store, its write clock set.
fn store_of(store: &Store) -> MutexGuard<'_, SpoolStore> {
    let mut s = lock(store);
    s.now = now_ms();
    s
}

/// The spool folder of a server: this computer's, or one per other computer (its recordings belong to it).
pub fn spool_key(remote: Option<&str>) -> String {
    match remote {
        None => "local".into(),
        Some(origin) => {
            // FNV-1a: a stable folder name for the address.
            let hash = origin.trim_end_matches('/').bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
            format!("remote-{hash:016x}")
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Capture devices
// ---------------------------------------------------------------------------------------------------------------

/// What the recorder needs of a capture device (the microphone, or a test's tone).
pub trait CaptureDevice {
    /// Stops taking audio; the last block, then MicEvent::Flushed.
    fn pause(&self);
    fn resume(&self);
}

impl CaptureDevice for Microphone {
    fn pause(&self) {
        Microphone::pause(self)
    }
    fn resume(&self) {
        Microphone::resume(self)
    }
}

/// Opens a capture device, paused or not: the device and its blocks.
pub type CaptureOpener = Rc<dyn Fn(bool) -> Result<(Box<dyn CaptureDevice>, Receiver<MicEvent>), String>>;

/// The default input device.
pub fn microphone() -> CaptureOpener {
    Rc::new(|paused| Microphone::open(paused).map(|(m, rx)| (Box::new(m) as Box<dyn CaptureDevice>, rx)))
}

/// A 440 Hz tone in real time instead of the microphone (tests: they never open a device).
pub struct ToneCapture {
    on: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    tx: Sender<MicEvent>,
}

impl ToneCapture {
    pub fn opener() -> CaptureOpener {
        Rc::new(|paused| {
            let (tx, rx) = channel();
            let on = Arc::new(AtomicBool::new(!paused));
            let quit = Arc::new(AtomicBool::new(false));
            let (t_on, t_quit, t_tx) = (on.clone(), quit.clone(), tx.clone());
            thread::Builder::new()
                .name("es-tone".into())
                .spawn(move || {
                    let mut n = 0u64;
                    let block = BLOCK_FRAMES as u64;
                    while !t_quit.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(100));
                        if !t_on.load(Ordering::Relaxed) {
                            continue;
                        }
                        let bytes: Vec<u8> = (n..n + block)
                            .flat_map(|i| (((i as f64 * 440. * std::f64::consts::TAU / 16_000.).sin() * 9000.) as i16).to_le_bytes())
                            .collect();
                        n += block;
                        if t_tx.send(MicEvent::Block(bytes)).is_err() {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok((Box::new(ToneCapture { on, quit, tx }) as Box<dyn CaptureDevice>, rx))
        })
    }
}

impl CaptureDevice for ToneCapture {
    fn pause(&self) {
        self.on.store(false, Ordering::Relaxed);
        let _ = self.tx.send(MicEvent::Flushed);
    }
    fn resume(&self) {
        self.on.store(true, Ordering::Relaxed);
    }
}

impl Drop for ToneCapture {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The pump: blocks → chunks → the spool
// ---------------------------------------------------------------------------------------------------------------

/// The chunker and the persister of a recording (the pump writes; a pause or stop drains them).
struct Writer {
    chunker: PcmChunker,
    persister: ChunkPersister,
}

/// What a pump thread found that the UI side acts on.
enum PumpNews {
    StoreFailed { error: StoreError, unsaved: u64, first: bool },
    StoringAgain,
    MicLost(String),
}

/// One capture's pump: its clock, level and news.
#[derive(Default)]
struct Pump {
    /// Frames this capture delivered.
    frames: AtomicU64,
    /// The level meter (f64 bits).
    level: AtomicU64,
    /// Flushed markers seen.
    flushed: Mutex<u64>,
    flushed_cv: Condvar,
    news: Mutex<Vec<PumpNews>>,
}

impl Pump {
    fn level(&self) -> f64 {
        f64::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Waits until a Flushed past `seen` arrived (or `wait` passed).
    fn wait_flushed(&self, seen: u64, wait: Duration) {
        let deadline = Instant::now() + wait;
        let mut n = lock(&self.flushed);
        while *n <= seen {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            n = self.flushed_cv.wait_timeout(n, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
}

/// Writes a chunk (or what waits: None) to the store; news for the UI side.
fn persist(writer: &Mutex<Writer>, store: &Store, upload: &UploadCtl, news: &Mutex<Vec<PumpNews>>, chunk: Option<Vec<u8>>) {
    let result = {
        let mut w = lock(writer);
        let mut s = store_of(store);
        match chunk {
            Some(bytes) => w.persister.push(&mut *s, bytes),
            None => w.persister.flush(&mut *s),
        }
    };
    match result {
        Persisted::Nothing => {}
        Persisted::Saved { recovered } => {
            if recovered {
                lock(news).push(PumpNews::StoringAgain);
            }
            upload.poke(LiveUploader::notify);
        }
        Persisted::Failed { error, unsaved_bytes, first } => lock(news).push(PumpNews::StoreFailed { error, unsaved: unsaved_bytes, first }),
    }
}

fn spawn_pump(rx: Receiver<MicEvent>, pump: Arc<Pump>, writer: Arc<Mutex<Writer>>, store: Store, upload: Arc<UploadCtl>) {
    let _ = thread::Builder::new().name("es-recorder-pump".into()).spawn(move || {
        for event in rx {
            match event {
                MicEvent::Block(bytes) => {
                    if let Some(level) = next_level(pump.level(), &bytes) {
                        pump.level.store(level.to_bits(), Ordering::Relaxed);
                    }
                    pump.frames.fetch_add(bytes.len() as u64 / 2, Ordering::Relaxed);
                    let chunks = lock(&writer).chunker.push(&bytes).unwrap_or_default();
                    for chunk in chunks {
                        persist(&writer, &store, &upload, &pump.news, Some(chunk));
                    }
                }
                MicEvent::Flushed => {
                    *lock(&pump.flushed) += 1;
                    pump.flushed_cv.notify_all();
                }
                MicEvent::Error(e) => lock(&pump.news).push(PumpNews::MicLost(e)),
            }
        }
    });
}

/// Everything the chunker holds goes to the store (after the device's last block).
fn drain(writer: &Mutex<Writer>, store: &Store, upload: &UploadCtl, news: &Mutex<Vec<PumpNews>>) {
    let rest = lock(writer).chunker.flush();
    persist(writer, store, upload, news, rest);
}

// ---------------------------------------------------------------------------------------------------------------
// The uploader thread
// ---------------------------------------------------------------------------------------------------------------

enum UploadNews {
    Event(UploaderEvent),
    End(UploaderEnd),
}

/// A recording's LiveUploader, run by its thread; the UI side pokes it (notify, kick, flush, close).
struct UploadCtl {
    uploader: Mutex<LiveUploader>,
    woken: Mutex<bool>,
    wake: Condvar,
    news: Mutex<Vec<UploadNews>>,
}

impl UploadCtl {
    fn new(doc_id: &str, recording_id: &str) -> Arc<UploadCtl> {
        Arc::new(UploadCtl {
            uploader: Mutex::new(LiveUploader::new(UploaderOptions::new(doc_id, recording_id), jitter())),
            woken: Mutex::new(false),
            wake: Condvar::new(),
            news: Mutex::new(Vec::new()),
        })
    }

    /// Calls `f` on the uploader; wakes the thread when it says so.
    fn poke(&self, f: impl FnOnce(&mut LiveUploader) -> bool) {
        if f(&mut lock(&self.uploader)) {
            *lock(&self.woken) = true;
            self.wake.notify_all();
        }
    }

    /// Sleeps `wait`, or until poked.
    fn sleep(&self, wait: Duration) {
        let mut woken = lock(&self.woken);
        if !*woken {
            woken = self.wake.wait_timeout(woken, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
        *woken = false;
    }

    fn take_news(&self) -> Vec<UploadNews> {
        std::mem::take(&mut *lock(&self.news))
    }

    /// Runs `step` on the uploader and the store, and keeps its events for the UI side.
    fn step(&self, store: &Store, step: impl FnOnce(&mut LiveUploader, &mut SpoolStore) -> UploaderAction) -> UploaderAction {
        let mut u = lock(&self.uploader);
        let action = step(&mut u, &mut store_of(store));
        let events = u.take_events();
        lock(&self.news).extend(events.into_iter().map(UploadNews::Event));
        action
    }
}

fn spawn_upload(ctl: Arc<UploadCtl>, store: Store, client: Arc<Client>) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("es-recorder-upload".into())
        .spawn(move || {
            let mut action = ctl.step(&store, |u, s| u.next(s));
            loop {
                action = match action {
                    UploaderAction::Send(request) => {
                        let result = client.send_upload(&request);
                        ctl.step(&store, |u, s| u.answer(s, result))
                    }
                    UploaderAction::Wait { ms, .. } => {
                        ctl.sleep(Duration::from_millis(ms));
                        ctl.step(&store, |u, s| u.next(s))
                    }
                    UploaderAction::WaitForAuth => {
                        // Remote mode, the login ended: try again now and then (the request says when it works).
                        ctl.sleep(AUTH_RETRY);
                        ctl.step(&store, |u, s| u.authed(s))
                    }
                    UploaderAction::End(end) => {
                        lock(&ctl.news).push(UploadNews::End(end));
                        return;
                    }
                };
            }
        })
        .ok()
}

/// Closes an uploader and waits (off the UI thread, briefly) for its request in flight, so two never overlap.
fn retire(ctl: &UploadCtl, thread: Option<JoinHandle<()>>) -> impl std::future::Future<Output = ()> + Send + 'static {
    ctl.poke(LiveUploader::close);
    async move {
        let Some(t) = thread else { return };
        let deadline = Instant::now() + RETIRE_WAIT;
        while !t.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The recorder
// ---------------------------------------------------------------------------------------------------------------

/// What the recorder tells the app (toasts, the 녹음 tab).
#[derive(Clone, Debug, PartialEq)]
pub enum RecorderEvent {
    Notice(Notice),
    /// A lecture's recordings changed (started, paused, stopped, gone): its list is read again.
    Changed(String),
    /// The server's word on a recording (its feed shows it).
    Info(Box<RecordingInfo>),
}

/// The recorder's toasts (es_i18n recording.recorder.*).
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The stop was acknowledged: saved(title), or savedTranscribing(title) when it was not transcribed live.
    Saved { title: String, transcribing: bool },
    /// An interrupted recording, ended: its last audio is on the server (allUploaded).
    AllUploaded(String),
    /// The uploader gave up (gone / notLive / localMissing / cannotUpload).
    Fatal { title: String, notice: FatalNotice },
    /// The store refused audio (the first failure in a row).
    StoreFailed(StoreFailure),
    StoringAgain,
    /// This much audio waits for the server.
    Backlog(Span),
    /// At the stop, audio the store never took is lost.
    LastPartLost(Span),
}

/// Why a start (or "이어서 녹음") failed.
#[derive(Clone, Debug, PartialEq)]
pub enum StartError {
    Refused(StartRefusal),
    /// The microphone could not be opened (its message).
    Mic(String),
    /// Another live recording runs on the server (the server's message, and that recording).
    Busy(Box<RecordingInfo>),
    /// The server refused (its message): startFailed.
    Failed(String),
    /// Nothing can be kept on this computer (the message): cannotStore. The server's recording was deleted.
    CannotStore(String),
    /// The interrupted recording is gone: cannotContinue.
    CannotContinue,
}

/// A failed "계속" or stop.
#[derive(Clone, Debug, PartialEq)]
pub enum RecorderError {
    /// Too much audio still waits in memory: resumeStoreFailed.
    ResumeStoreFailed,
    Mic(String),
    /// The store could not be read at the stop: readFailed(message). The recording stays, paused.
    ReadFailed(String),
}

struct Session {
    doc_id: String,
    rid: String,
    title: String,
    live_transcribe: bool,
    store: Store,
    upload: Arc<UploadCtl>,
    upload_thread: Option<JoinHandle<()>>,
    writer: Arc<Mutex<Writer>>,
    /// The open device and its pump (None while paused: the microphone is released during a break).
    capture: Option<(Box<dyn CaptureDevice>, Arc<Pump>)>,
    /// Frames of the captures before this one (and of the audio stored before a restart).
    base_frames: u64,
    last_slide: Option<u32>,
    slide_task: Option<Task<()>>,
    backlog_warned: bool,
}

impl Session {
    fn clock(&self) -> f64 {
        let frames = self.capture.as_ref().map_or(0, |(_, p)| p.frames.load(Ordering::Relaxed));
        clock_seconds(self.base_frames, frames)
    }

    fn news(&self) -> Option<Arc<Pump>> {
        self.capture.as_ref().map(|(_, p)| p.clone())
    }
}

/// A recording uploading without its microphone: interrupted (paused, asking), or finishing after a stop.
struct Background {
    doc_id: String,
    title: String,
    store: Store,
    upload: Arc<UploadCtl>,
    thread: Option<JoinHandle<()>>,
    finishing: bool,
}

pub struct Recorder {
    client: Arc<Client>,
    spool: Spool,
    pub snapshot: RecorderSnapshot,
    /// The level meter, 0–1.
    pub level: f64,
    session: Option<Session>,
    background: HashMap<String, Background>,
    /// The lecture and slide the viewer shows.
    viewer: Option<(String, u32)>,
    opener: CaptureOpener,
    ticking: Option<Task<()>>,
}

impl EventEmitter<RecorderEvent> for Recorder {}

impl Recorder {
    /// The recorder of a connection; recordings left unfinished in its spool come back (paused, or finishing).
    pub fn new(client: Arc<Client>, spool_root: std::path::PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Recorder {
            client,
            spool: Spool::new(spool_root),
            snapshot: RecorderSnapshot::default(),
            level: 0.,
            session: None,
            background: HashMap::new(),
            viewer: None,
            // Tests and headless runs never open the real microphone.
            opener: if std::env::var_os("EASY_STUDY_FAKE_MIC").is_some() { ToneCapture::opener() } else { microphone() },
            ticking: None,
        };
        this.recover(cx);
        cx.on_app_quit(|this, _| {
            // What the chunker holds (under a second) goes to the store; the next launch continues from it.
            if let Some(s) = &this.session {
                let news = s.news();
                let sink = Mutex::new(Vec::new());
                drain(&s.writer, &s.store, &s.upload, news.as_ref().map_or(&sink, |p| &p.news));
            }
            async {}
        })
        .detach();
        this
    }

    /// Tests: a tone instead of the microphone.
    pub fn set_capture(&mut self, opener: CaptureOpener) {
        self.opener = opener;
    }

    /// The recording clock (seconds of audio; frozen while paused, 0 when idle): the slide-view events' clock and an
    /// annotation's `recordedAt` while recording.
    pub fn clock(&self) -> f64 {
        self.session.as_ref().map_or(0., Session::clock)
    }

    /// The recording `id` is recorded (or kept) here.
    pub fn recorded_here(&self, id: &str) -> bool {
        self.snapshot.recorded_here(id)
    }

    // ---- startup ----------------------------------------------------------------------------------------------

    fn recover(&mut self, cx: &mut Context<Self>) {
        for rec in self.spool.list() {
            let store: Store = Arc::new(Mutex::new(self.spool.open(&rec.id, now_ms())));
            match recover_action(&rec) {
                RecoverAction::Destroy => {
                    let _ = store_of(&store).destroy();
                }
                RecoverAction::FinishInBackground => self.run_background(&rec.doc_id, &rec.id, &rec.title, store, true, cx),
                RecoverAction::Interrupted => {
                    let _ = store_of(&store).update(&LocalPatch { want_paused: Some(true), ..Default::default() });
                    self.run_background(&rec.doc_id, &rec.id, &rec.title, store, false, cx);
                    self.snapshot.add_interrupted(interrupted_of(&rec));
                }
            }
        }
    }

    fn run_background(&mut self, doc_id: &str, rid: &str, title: &str, store: Store, finishing: bool, cx: &mut Context<Self>) {
        if let Some(old) = self.background.remove(rid) {
            old.upload.poke(LiveUploader::close);
        }
        let upload = UploadCtl::new(doc_id, rid);
        let thread = spawn_upload(upload.clone(), store.clone(), self.client.clone());
        self.background.insert(rid.to_string(), Background { doc_id: doc_id.into(), title: title.into(), store, upload, thread, finishing });
        self.snapshot.finishing = self.count_finishing();
        self.ensure_ticking(cx);
    }

    fn count_finishing(&self) -> u32 {
        self.background.values().filter(|b| b.finishing).count() as u32
    }

    /// "끝내기" for an interrupted recording: upload what is left, then stop it on the server.
    pub fn finish_interrupted(&mut self, id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.snapshot.drop_interrupted(id);
        cx.notify();
        let Some(mut entry) = self.background.remove(id) else { return Task::ready(()) };
        let wait = retire(&entry.upload, entry.thread.take());
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(wait).await;
            let _ = this.update(cx, |this, cx| {
                let loaded = store_of(&entry.store).load();
                let captured = match loaded {
                    Ok(Some(rec)) => rec.captured,
                    _ => return,
                };
                let _ = store_of(&entry.store).update(&LocalPatch { stop_bytes: Some(Some(captured)), ..Default::default() });
                this.run_background(&entry.doc_id, &id, &entry.title, entry.store, true, cx);
            });
        })
    }

    // ---- the viewer -----------------------------------------------------------------------------------------

    /// The viewer shows `slide` of `doc_id` (the slide in view changed, or another lecture was opened).
    pub fn slide_viewed(&mut self, doc_id: Option<&str>, slide: u32, cx: &mut Context<Self>) {
        self.viewer = doc_id.map(|d| (d.to_string(), slide));
        let Some(s) = self.session.as_mut() else { return };
        if doc_id != Some(s.doc_id.as_str()) || s.capture.is_none() {
            return;
        }
        let t = s.clock();
        let rid = s.rid.clone();
        s.slide_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(SLIDE_DEBOUNCE_MS)).await;
            let _ = this.update(cx, |this, _| {
                if let Some(s) = this.session.as_mut().filter(|s| s.rid == rid && s.last_slide != Some(slide)) {
                    add_slide_event(s, t, slide);
                }
            });
        }));
    }

    // ---- start / continue -------------------------------------------------------------------------------------

    /// Starts recording the lecture `doc_id` (the student's click). `slide`: the one in view, the fallback for the
    /// first slide-view event.
    pub fn start(&mut self, doc_id: &str, slide: Option<u32>, request: CreateLiveRecordingRequest, cx: &mut Context<Self>) -> Task<Result<(), StartError>> {
        if let Some(refusal) = start_refusal(self.snapshot.phase, false) {
            return Task::ready(Err(StartError::Refused(refusal)));
        }
        self.snapshot.phase = RecorderPhase::Starting;
        self.snapshot.doc_id = Some(doc_id.to_string());
        self.snapshot.mic_problem = None;
        cx.notify();
        // The device first, paused (it starts with the recording).
        let capture = match (self.opener)(true) {
            Ok(c) => c,
            Err(e) => {
                self.go_idle(cx);
                return Task::ready(Err(StartError::Mic(e)));
            }
        };
        let client = self.client.clone();
        let doc_id = doc_id.to_string();
        cx.spawn(async move |this, cx| {
            let doc = doc_id.clone();
            let created = cx.background_executor().spawn(async move { client.create_live_recording(&doc, &request) }).await;
            this.update(cx, |this, cx| {
                let info = match created {
                    Ok(info) => info,
                    Err(e) => {
                        drop(capture);
                        this.go_idle(cx);
                        return Err(match e {
                            CreateRecordingError::Busy(r) => StartError::Busy(r),
                            CreateRecordingError::Api(e) => StartError::Failed(e.to_string()),
                        });
                    }
                };
                let init = LocalRecordingInit::new(&info.id, &doc_id, &info.title, info.live_transcribe);
                let store = match this.spool.create(&init, now_ms()) {
                    Ok(store) => store,
                    Err(e) => {
                        // Nothing can be kept here: no live recording is left on the server (it would refuse the next).
                        drop(capture);
                        let (client, doc, rid) = (this.client.clone(), doc_id.clone(), info.id.clone());
                        cx.background_executor().spawn(async move { client.delete_recording(&doc, &rid) }).detach();
                        this.go_idle(cx);
                        return Err(StartError::CannotStore(store_error_text(&e)));
                    }
                };
                this.begin(&doc_id, &info.id, &info.title, info.live_transcribe, Arc::new(Mutex::new(store)), 0, capture, cx);
                // The slide in view now (the viewer may have moved while the request ran); the click's as fallback.
                let first = this.viewer.as_ref().filter(|(d, _)| *d == doc_id).map(|(_, s)| *s).or(slide);
                if let (Some(first), Some(s)) = (first, this.session.as_mut()) {
                    add_slide_event(s, 0., first);
                }
                cx.emit(RecorderEvent::Info(Box::new(info)));
                cx.emit(RecorderEvent::Changed(doc_id.clone()));
                Ok(())
            })
            .unwrap_or(Err(StartError::Failed(String::new())))
        })
    }

    /// "이어서 녹음": continues an interrupted recording.
    pub fn continue_interrupted(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<(), StartError>> {
        if let Some(refusal) = start_refusal(self.snapshot.phase, true) {
            return Task::ready(Err(StartError::Refused(refusal)));
        }
        let Some(mut entry) = self.background.remove(id) else {
            self.snapshot.drop_interrupted(id);
            cx.notify();
            return Task::ready(Err(StartError::CannotContinue));
        };
        let doc_id = entry.doc_id.clone();
        self.snapshot.phase = RecorderPhase::Starting;
        self.snapshot.doc_id = Some(doc_id.clone());
        self.snapshot.mic_problem = None;
        self.snapshot.drop_interrupted(id);
        cx.notify();
        let capture = match (self.opener)(true) {
            Ok(c) => c,
            Err(e) => {
                // It stays interrupted: its uploader goes on.
                self.background.insert(id.to_string(), entry);
                self.go_idle(cx);
                self.recover_interrupted_entry(id);
                cx.notify();
                return Task::ready(Err(StartError::Mic(e)));
            }
        };
        let wait = retire(&entry.upload, entry.thread.take());
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(wait).await;
            this.update(cx, |this, cx| {
                let loaded = store_of(&entry.store).load();
                let rec = match loaded {
                    Ok(Some(rec)) => rec,
                    _ => {
                        drop(capture);
                        this.go_idle(cx);
                        return Err(StartError::CannotContinue);
                    }
                };
                let _ = store_of(&entry.store).update(&LocalPatch { want_paused: Some(false), ..Default::default() });
                this.begin(&rec.doc_id, &id, &rec.title, rec.live_transcribe, entry.store, rec.captured, capture, cx);
                let at = this.clock();
                let slide = this.viewer.as_ref().filter(|(d, _)| *d == rec.doc_id).map(|(_, s)| *s);
                if let (Some(slide), Some(s)) = (slide, this.session.as_mut()) {
                    add_slide_event(s, at, slide);
                }
                cx.emit(RecorderEvent::Changed(rec.doc_id.clone()));
                Ok(())
            })
            .unwrap_or(Err(StartError::CannotContinue))
        })
    }

    /// An interrupted recording whose continuation failed before it started: listed again.
    fn recover_interrupted_entry(&mut self, id: &str) {
        let Some(b) = self.background.get(id) else { return };
        if let Ok(Some(rec)) = store_of(&b.store).load() {
            self.snapshot.add_interrupted(interrupted_of(&rec));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        doc_id: &str,
        rid: &str,
        title: &str,
        live_transcribe: bool,
        store: Store,
        base_bytes: u64,
        capture: (Box<dyn CaptureDevice>, Receiver<MicEvent>),
        cx: &mut Context<Self>,
    ) {
        let upload = UploadCtl::new(doc_id, rid);
        let upload_thread = spawn_upload(upload.clone(), store.clone(), self.client.clone());
        let writer = Arc::new(Mutex::new(Writer {
            chunker: PcmChunker::new(CHUNK_BYTES).expect("1 s chunks"),
            persister: ChunkPersister::new(base_bytes),
        }));
        let mut session = Session {
            doc_id: doc_id.into(),
            rid: rid.into(),
            title: title.into(),
            live_transcribe,
            store,
            upload,
            upload_thread,
            writer,
            capture: None,
            base_frames: base_bytes / 2,
            last_slide: None,
            slide_task: None,
            backlog_warned: false,
        };
        attach(&mut session, capture);
        self.session = Some(session);
        let snap = &mut self.snapshot;
        snap.phase = RecorderPhase::Recording;
        snap.doc_id = Some(doc_id.into());
        snap.recording_id = Some(rid.into());
        snap.title = title.into();
        snap.live_transcribe = live_transcribe;
        snap.seconds = bytes_to_seconds(base_bytes).floor();
        snap.unsent_seconds = 0.;
        snap.offline = false;
        snap.upload_error = None;
        snap.auth_required = false;
        snap.mic_problem = None;
        snap.paused_at = None;
        self.ensure_ticking(cx);
        cx.notify();
    }

    // ---- pause / resume / stop --------------------------------------------------------------------------------

    /// Pause: the audio so far goes to the store, then the microphone is released (the system's microphone
    /// indicator goes off during a break); "계속" opens it again.
    pub fn pause(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let Some(s) = self.session.as_ref() else { return Task::ready(()) };
        if self.snapshot.phase != RecorderPhase::Recording {
            return Task::ready(());
        }
        self.snapshot.phase = RecorderPhase::Paused;
        self.snapshot.paused_at = Some(now_ms());
        cx.notify();
        let rid = s.rid.clone();
        let flush = s.capture.as_ref().map(|(device, pump)| {
            let seen = *lock(&pump.flushed);
            device.pause();
            (pump.clone(), seen)
        });
        cx.spawn(async move |this, cx| {
            if let Some((pump, seen)) = flush {
                cx.background_executor().spawn(async move { pump.wait_flushed(seen, FLUSH_WAIT) }).await;
            }
            let _ = this.update(cx, |this, cx| this.after_pause(&rid, cx));
        })
    }

    fn after_pause(&mut self, rid: &str, cx: &mut Context<Self>) {
        let still_paused = self.snapshot.phase == RecorderPhase::Paused;
        let Some(s) = self.session.as_mut().filter(|s| s.rid == rid) else { return };
        let news = s.news();
        let sink = Mutex::new(Vec::new());
        drain(&s.writer, &s.store, &s.upload, news.as_ref().map_or(&sink, |p| &p.news));
        // Resumed or stopped meanwhile (a quick second click): that action owns the microphone and the state now.
        if !still_paused {
            return;
        }
        self.level = 0.;
        release_capture(s);
        if let Err(e) = store_of(&s.store).update(&LocalPatch { want_paused: Some(true), ..Default::default() }) {
            eprintln!("[easy-study] could not store the pause: {e:?}");
        }
        s.upload.poke(LiveUploader::flush);
        cx.emit(RecorderEvent::Changed(s.doc_id.clone()));
        cx.notify();
    }

    /// "계속": the microphone again (a new capture: it was released at the pause).
    pub fn resume(&mut self, cx: &mut Context<Self>) -> Result<(), RecorderError> {
        if self.snapshot.phase != RecorderPhase::Paused {
            return Ok(());
        }
        let opener = self.opener.clone();
        let Some(s) = self.session.as_mut() else { return Ok(()) };
        if !can_resume(lock(&s.writer).persister.unsaved_bytes) {
            let sink = Mutex::new(Vec::new());
            persist(&s.writer, &s.store, &s.upload, &sink, None);
            if !can_resume(lock(&s.writer).persister.unsaved_bytes) {
                return Err(RecorderError::ResumeStoreFailed);
            }
        }
        match &s.capture {
            Some((device, _)) => device.resume(),
            None => {
                let capture = opener(false).map_err(RecorderError::Mic)?;
                attach(s, capture);
            }
        }
        let _ = store_of(&s.store).update(&LocalPatch { want_paused: Some(false), ..Default::default() });
        s.upload.poke(LiveUploader::notify);
        self.snapshot.phase = RecorderPhase::Recording;
        self.snapshot.mic_problem = None;
        self.snapshot.paused_at = None;
        let viewer = self.viewer.as_ref().map(|(d, n)| (d.as_str(), *n));
        if let Some(slide) = slide_event_on_resume(viewer, &s.doc_id, s.last_slide) {
            let t = s.clock();
            add_slide_event(s, t, slide);
        }
        cx.emit(RecorderEvent::Changed(s.doc_id.clone()));
        self.ensure_ticking(cx);
        cx.notify();
        Ok(())
    }

    /// Stop: the rest of the audio is uploaded, then the server is told to finish (transcription, alignment).
    pub fn stop(&mut self, cx: &mut Context<Self>) -> Task<Result<(), RecorderError>> {
        if !matches!(self.snapshot.phase, RecorderPhase::Recording | RecorderPhase::Paused) {
            return Task::ready(Ok(()));
        }
        let Some(s) = self.session.as_mut() else { return Task::ready(Ok(())) };
        self.snapshot.phase = RecorderPhase::Stopping;
        cx.notify();
        s.slide_task = None;
        let rid = s.rid.clone();
        let flush = s.capture.as_ref().map(|(device, pump)| {
            let seen = *lock(&pump.flushed);
            device.pause();
            (pump.clone(), seen)
        });
        cx.spawn(async move |this, cx| {
            if let Some((pump, seen)) = flush {
                cx.background_executor().spawn(async move { pump.wait_flushed(seen, FLUSH_WAIT) }).await;
            }
            this.update(cx, |this, cx| this.after_stop(&rid, cx)).unwrap_or(Ok(()))
        })
    }

    fn after_stop(&mut self, rid: &str, cx: &mut Context<Self>) -> Result<(), RecorderError> {
        let Some(s) = self.session.as_mut().filter(|s| s.rid == rid) else { return Ok(()) };
        let news = s.news();
        let sink = Mutex::new(Vec::new());
        drain(&s.writer, &s.store, &s.upload, news.as_ref().map_or(&sink, |p| &p.news));
        let result = (|| {
            let captured = store_of(&s.store).load()?.map_or(0, |r| r.captured);
            store_of(&s.store).update(&LocalPatch { stop_bytes: Some(Some(captured)), ..Default::default() })?;
            Ok::<_, StoreError>(())
        })();
        // Whatever happened: the microphone is released.
        release_capture(s);
        self.level = 0.;
        match result {
            Ok(()) => {
                if let Some(lost) = last_part_lost(lock(&s.writer).persister.unsaved_bytes) {
                    cx.emit(RecorderEvent::Notice(Notice::LastPartLost(lost)));
                }
                s.upload.poke(LiveUploader::flush);
                cx.notify();
                Ok(())
            }
            Err(e) => {
                // The store failed: the recording stays, paused (try again, or continue it after a restart).
                self.snapshot.phase = RecorderPhase::Paused;
                self.snapshot.paused_at = Some(now_ms());
                cx.notify();
                Err(RecorderError::ReadFailed(store_error_text(&e)))
            }
        }
    }

    /// The recording is deleted from the list: stop capturing and forget the local audio (the server deletes its
    /// copy). The active recording or an interrupted one.
    pub fn discard(&mut self, rid: &str, cx: &mut Context<Self>) {
        if self.session.as_ref().is_some_and(|s| s.rid == rid) {
            let mut s = self.session.take().expect("the session");
            cx.background_executor().spawn(retire(&s.upload, s.upload_thread.take())).detach();
            release_capture(&mut s);
            let _ = store_of(&s.store).destroy();
            self.level = 0.;
            self.go_idle(cx);
            return;
        }
        if let Some(b) = self.background.remove(rid) {
            b.upload.poke(LiveUploader::close);
            let _ = store_of(&b.store).destroy();
            self.snapshot.drop_interrupted(rid);
            self.snapshot.finishing = self.count_finishing();
            cx.notify();
        }
    }

    /// The network came back, or the app came to the front: every uploader tries again now.
    pub fn kick_all(&self) {
        if let Some(s) = &self.session {
            s.upload.poke(LiveUploader::kick);
        }
        for b in self.background.values() {
            b.upload.poke(LiveUploader::kick);
        }
    }

    fn go_idle(&mut self, cx: &mut Context<Self>) {
        self.snapshot = self.snapshot.to_idle();
        cx.notify();
    }

    // ---- the tick: the threads' news --------------------------------------------------------------------------

    fn ensure_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking.is_some() {
            return;
        }
        self.ticking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let go_on = this.update(cx, |this, cx| this.tick(cx)).unwrap_or(false);
                if !go_on {
                    break;
                }
            }
        }));
    }

    /// Reads the threads' news; false once nothing runs any more (the tick stops).
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        let mut pause = false;
        let mut events = Vec::new();
        let mut ended: Option<UploaderEnd> = None;
        if let Some(s) = self.session.as_mut() {
            if let Some((_, pump)) = &s.capture {
                let seconds = s.clock().floor();
                if seconds != self.snapshot.seconds {
                    self.snapshot.seconds = seconds;
                    changed = true;
                }
                let level = if self.snapshot.phase == RecorderPhase::Recording { pump.level() } else { 0. };
                if (level - self.level).abs() >= 0.01 {
                    self.level = level;
                    changed = true;
                }
                for news in std::mem::take(&mut *lock(&pump.news)) {
                    match news {
                        PumpNews::StoreFailed { error, unsaved, first } => {
                            let failure = store_failure(&error);
                            eprintln!("[easy-study] could not store recorded audio: {error:?}");
                            let recording = self.snapshot.phase == RecorderPhase::Recording;
                            let action = store_error_action(failure.clone(), unsaved, first, recording);
                            if let Some(toast) = action.toast {
                                events.push(RecorderEvent::Notice(Notice::StoreFailed(toast)));
                            }
                            if action.pause {
                                self.snapshot.mic_problem = Some(MicProblem::PausedStoreFailed(failure));
                                pause = true;
                            }
                        }
                        PumpNews::StoringAgain => events.push(RecorderEvent::Notice(Notice::StoringAgain)),
                        PumpNews::MicLost(e) => {
                            eprintln!("[easy-study] the microphone failed: {e}");
                            self.snapshot.mic_problem = Some(MicProblem::Disconnected);
                            pause = true;
                            changed = true;
                        }
                    }
                }
            }
            for news in s.upload.take_news() {
                match news {
                    UploadNews::Event(UploaderEvent::Status(st)) => {
                        if let Some(backlog) = backlog_warning(&st, s.backlog_warned) {
                            s.backlog_warned = true;
                            events.push(RecorderEvent::Notice(Notice::Backlog(backlog)));
                        }
                        changed |= self.snapshot.upload_status(&st);
                    }
                    UploadNews::Event(UploaderEvent::Info(info)) => events.push(RecorderEvent::Info(info)),
                    UploadNews::Event(UploaderEvent::EventsRefused { count, detail }) => {
                        eprintln!("[easy-study] the server refused {count} slide-view event(s); they were dropped: {}", detail.text());
                    }
                    UploadNews::End(end) => ended = Some(end),
                }
            }
        }
        if let Some(end) = ended {
            self.session_ended(end, &mut events);
            changed = true;
        }
        changed |= self.tick_background(&mut events);
        for e in events {
            cx.emit(e);
        }
        if pause {
            self.pause(cx).detach();
        }
        if changed {
            cx.notify();
        }
        let alive = self.session.is_some() || !self.background.is_empty();
        if !alive {
            self.ticking = None;
        }
        alive
    }

    /// The session's uploader ended: done (everything is on the server), or it gave up.
    fn session_ended(&mut self, end: UploaderEnd, events: &mut Vec<RecorderEvent>) {
        let Some(mut s) = self.session.take() else { return };
        s.slide_task = None;
        release_capture(&mut s);
        self.level = 0.;
        self.snapshot = self.snapshot.to_idle();
        match end {
            UploaderEnd::Done(info) => {
                let _ = store_of(&s.store).destroy();
                if let Some(info) = info {
                    events.push(RecorderEvent::Info(info));
                }
                events.push(RecorderEvent::Changed(s.doc_id.clone()));
                events.push(RecorderEvent::Notice(Notice::Saved { title: s.title.clone(), transcribing: !s.live_transcribe }));
            }
            UploaderEnd::AlreadyDone => {
                let _ = store_of(&s.store).destroy();
                events.push(RecorderEvent::Changed(s.doc_id.clone()));
            }
            UploaderEnd::Fatal(reason) => fatal(&s.title, &s.doc_id, reason, &s.store, events),
            // Closed by discard (the session is already gone then).
            UploaderEnd::Closed => {}
        }
    }

    fn tick_background(&mut self, events: &mut Vec<RecorderEvent>) -> bool {
        let mut changed = false;
        let mut gone = Vec::new();
        for (rid, b) in &self.background {
            for news in b.upload.take_news() {
                match news {
                    UploadNews::Event(UploaderEvent::Status(st)) => changed |= self.snapshot.interrupted_status(rid, &st),
                    UploadNews::Event(UploaderEvent::Info(info)) => events.push(RecorderEvent::Info(info)),
                    UploadNews::Event(UploaderEvent::EventsRefused { count, detail }) => {
                        eprintln!("[easy-study] the server refused {count} slide-view event(s); they were dropped: {}", detail.text());
                    }
                    UploadNews::End(end) => gone.push((rid.clone(), end)),
                }
            }
        }
        for (rid, end) in gone {
            let Some(b) = self.background.remove(&rid) else { continue };
            self.snapshot.drop_interrupted(&rid);
            changed = true;
            match end {
                UploaderEnd::Done(info) => {
                    let _ = store_of(&b.store).destroy();
                    if let Some(info) = info {
                        events.push(RecorderEvent::Info(info));
                    }
                    events.push(RecorderEvent::Changed(b.doc_id.clone()));
                    if b.finishing {
                        events.push(RecorderEvent::Notice(Notice::AllUploaded(b.title.clone())));
                    }
                }
                UploaderEnd::AlreadyDone => {
                    let _ = store_of(&b.store).destroy();
                }
                UploaderEnd::Fatal(reason) => fatal(&b.title, &b.doc_id, reason, &b.store, events),
                // Retired (continued or ended): its new owner has it.
                UploaderEnd::Closed => {}
            }
        }
        self.snapshot.finishing = self.count_finishing();
        changed
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // The connection is gone: the uploaders end after their request in flight; the spool keeps the rest.
        if let Some(s) = &self.session {
            s.upload.poke(LiveUploader::close);
        }
        for b in self.background.values() {
            b.upload.poke(LiveUploader::close);
        }
    }
}

/// A capture for the session: its pump thread, and the device on.
fn attach(s: &mut Session, (device, rx): (Box<dyn CaptureDevice>, Receiver<MicEvent>)) {
    let pump = Arc::new(Pump::default());
    spawn_pump(rx, pump.clone(), s.writer.clone(), s.store.clone(), s.upload.clone());
    device.resume();
    s.capture = Some((device, pump));
}

/// Closes the session's device, keeping its clock (its frames move into base_frames).
fn release_capture(s: &mut Session) {
    if let Some((device, pump)) = s.capture.take() {
        s.base_frames += pump.frames.load(Ordering::Relaxed);
        drop(device);
    }
}

fn add_slide_event(s: &mut Session, t: f64, slide: u32) {
    s.last_slide = Some(slide);
    // The store is let go before the uploader is touched (its thread takes them the other way round).
    let added = store_of(&s.store).add_event(SlideViewEvent { t: slide_event_t(t), slide });
    match added {
        Ok(_) => s.upload.poke(LiveUploader::notify),
        Err(e) => eprintln!("[easy-study] could not store a slide-view event: {e:?}"),
    }
}

/// The uploader gave up: the toast, and the local copy deleted when the server no longer wants it.
fn fatal(title: &str, doc_id: &str, reason: UploaderFatal, store: &Store, events: &mut Vec<RecorderEvent>) {
    let notice = fatal_notice(reason);
    if notice.destroy_store {
        let _ = store_of(store).destroy();
    }
    events.push(RecorderEvent::Changed(doc_id.to_string()));
    events.push(RecorderEvent::Notice(Notice::Fatal { title: title.to_string(), notice }));
}

fn store_failure(e: &StoreError) -> StoreFailure {
    match e {
        StoreError::Full => StoreFailure::Full,
        other => StoreFailure::Other(store_error_text(other)),
    }
}

/// A store error's message (the reason shown).
pub fn store_error_text(e: &StoreError) -> String {
    match e {
        StoreError::Missing(id) => format!("missing {id}"),
        StoreError::NotFollowing { at, stored } => format!("audio at {at} does not follow {stored}"),
        StoreError::Full => "disk full".into(),
        StoreError::Io(message) => message.clone(),
    }
}
