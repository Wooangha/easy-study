//! The 녹음 tab's player (DESIGN §22): the <audio> part of web/src/components/recording/RecordingsPanel.tsx
//! (RecordingDetail) and its speed control, web/src/components/recording/PlaybackRate.tsx. The recording's audio is
//! downloaded into the cache folder the tab gives (one file per load: `<recording id>-<epoch>.<ext>`, deleted when
//! replaced and when the player goes) and played by es_audio's Player (the default device; the silent output when
//! EASY_STUDY_FAKE_AUDIO_OUT is set, as in the UI tests).
//!
//! A live recording's audio has the length it had when it was downloaded: the player loads it again when the
//! recording ends (keeping its place and whether it plays), when "최신" is pressed, and before a seek or a play past
//! the loaded end (es_core panel::seek_to; the seek is applied once the new file is there). Until a file is there, a
//! seek or a play waits for it.
//!
//! The speed button ("1.25×") opens a bubble above it with the 0.5×–3× slider (its dragged thumb is drawn onto the
//! tick marks near it; arrow keys in 0.05 steps, PageUp / PageDown to the next mark, Home / End, double-click → 1×),
//! a box to type any rate and a reset to 1×. The rules are es_core recording::rate.
//!
//! The tab owns the entity: it remembers the rate (AudioPlayerEvent::RateChanged), follows the time and whether it
//! plays (Time, Playing), and puts its own toggles into the player row (render_controls' `extra`).

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use es_api::Client;
use es_audio::player::{Output, Player, Source};
use es_core::recording::labels::is_live;
use es_core::recording::panel::{AudioError, Seek, player_preparing, seek_to, total_seconds};
use es_core::recording::rate::{
    LABELLED_RATES, MAX_RATE, MIN_RATE, RATE_BOX_MAX_CHARS, RateDir, RateDrag, RateGrip, RateKey, Rail, SNAP_RATES, TypedRate,
    box_step, clamp_rate, commit_typed_rate, format_rate, is_playback_rate, rate_after_key, rate_fraction,
};
use es_core::recording::timeline::format_clock;
use es_core::types::{RecordingInfo, RecordingPlayback};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// How often the time is read while playing (the web's timeupdate is ~4 Hz; the transcript highlight and the slide
/// follower read it).
const TICK: Duration = Duration::from_millis(100);
/// ← / → on the seek bar.
const SEEK_KEY_STEP: f64 = 5.;
/// The seek bar's step (the web's range input: 0.5 s); a drag seeks again once the pointer moved this far.
const SEEK_STEP: f64 = 0.5;

/// Each downloaded file's epoch, unique in the process (two players of one recording never share a file).
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

pub enum AudioPlayerEvent {
    /// Where the playback is (seconds): about 10 times a second while playing, and after a seek.
    Time(f64),
    /// It started or stopped playing (paused, ended, failed).
    Playing(bool),
    /// The rate changed (set_rate, the bubble; a drag of the slider: once it ends): the tab remembers it.
    RateChanged(f64),
    /// play_from on a recording without audio yet: the tab says recording.detail.no_playable_file.
    NoPlayableFile,
}

/// A seek (and a play) waiting for the audio to be (re)loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pending {
    t: f64,
    play: bool,
}

/// The audio being played and its file.
struct Loaded {
    player: Player,
    path: PathBuf,
    /// Seconds (NaN when the file does not say).
    duration: f64,
}

/// A download on its way: a newer one (or the player going) cancels it.
struct Loading {
    epoch: u64,
    cancel: Arc<AtomicBool>,
}

/// Why the player cannot play, and what went wrong (its tooltip).
struct Failure {
    kind: AudioError,
    detail: String,
}

pub struct AudioPlayer {
    client: Arc<Client>,
    cache_dir: PathBuf,
    /// The device, or the silent output (EASY_STUDY_FAKE_AUDIO_OUT).
    output: Output,
    info: RecordingInfo,
    rate: f64,
    /// Where the playback is (or will be, once a pending seek is applied).
    time: f64,
    playing: bool,
    error: Option<Failure>,
    loaded: Option<Loaded>,
    loading: Option<Loading>,
    pending: Option<Pending>,
    ticking: bool,
    // ---- the seek bar ----
    seek_focus: FocusHandle,
    seek_rail: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The time last sought while the seek bar is dragged.
    seek_drag: Option<f64>,
    // ---- the speed bubble ----
    rate_open: bool,
    slider_focus: FocusHandle,
    rate_rail: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The pointer holding the slider's thumb and where the thumb is drawn.
    rate_drag: Option<(RateGrip, RateDrag)>,
    /// The rate changed during the drag (RateChanged is sent once it ends).
    rate_dragged: bool,
    /// The typed rate's box (made when the bubble first opens) and the text it was given (anything else is typed).
    rate_box: Option<Entity<InputState>>,
    box_shows: SharedString,
    _box_events: Option<Subscription>,
    /// ↑ / ↓ / Escape in the box, taken before the box's own key bindings (while the bubble is open).
    box_keys: Option<Subscription>,
}

impl EventEmitter<AudioPlayerEvent> for AudioPlayer {}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        if let Some(l) = self.loading.take() {
            l.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(l) = self.loaded.take() {
            let path = l.path.clone();
            drop(l);
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The cached file's extension, from the audio's type (a hint for the decoder, which looks at the bytes anyway).
fn extension(playback: &RecordingPlayback) -> &'static str {
    let mime = playback.mime.to_ascii_lowercase();
    if mime.contains("wav") {
        "wav"
    } else if mime.contains("mp4") || mime.contains("m4a") || mime.contains("aac") {
        "m4a"
    } else {
        "audio"
    }
}

/// Downloads the audio into `path` and checks that it decodes (on a background thread).
fn fetch(client: &Client, dir: &Path, doc_id: &str, rid: &str, path: &Path, cancel: &AtomicBool) -> Result<(), Failure> {
    let load = |detail: String| Failure { kind: AudioError::Load, detail };
    std::fs::create_dir_all(dir).map_err(|e| load(e.to_string()))?;
    client.download_recording_audio(doc_id, rid, path, &mut |_, _| !cancel.load(Ordering::Relaxed)).map_err(|e| load(e.to_string()))?;
    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(path);
        return Err(load("cancelled".into()));
    }
    Source::open(path).map_err(|detail| Failure { kind: AudioError::Format, detail })?;
    Ok(())
}

fn audio_error_text(e: AudioError) -> &'static str {
    let m = &es_i18n::msg().recording.detail.audio_errors;
    match e {
        AudioError::Format => m.format,
        AudioError::Play => m.play,
        AudioError::PressPlay => m.press_play,
        AudioError::Load => m.load,
    }
}

fn rail_of(bounds: &Rc<Cell<Option<Bounds<Pixels>>>>) -> Option<Rail> {
    bounds.get().map(|b| Rail { left: f32::from(b.origin.x) as f64, width: f32::from(b.size.width) as f64 })
}

/// An element over a rail that records where it was drawn (pointer positions are turned into values with it).
fn measure(cell: &Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    let cell = cell.clone();
    canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

impl AudioPlayer {
    /// The player of `info` (its audio is downloaded into `cache_dir` right away when there is some), at `rate` (the
    /// remembered one; 1× when it is not a playback rate).
    pub fn new(client: Arc<Client>, cache_dir: PathBuf, info: &RecordingInfo, rate: f64, cx: &mut Context<Self>) -> Self {
        let mut this = AudioPlayer {
            client,
            cache_dir,
            output: Output::from_env(),
            info: info.clone(),
            rate: if is_playback_rate(rate) { rate } else { 1. },
            time: 0.,
            playing: false,
            error: None,
            loaded: None,
            loading: None,
            pending: None,
            ticking: false,
            seek_focus: cx.focus_handle(),
            seek_rail: Rc::default(),
            seek_drag: None,
            rate_open: false,
            slider_focus: cx.focus_handle(),
            rate_rail: Rc::default(),
            rate_drag: None,
            rate_dragged: false,
            rate_box: None,
            box_shows: SharedString::default(),
            _box_events: None,
            box_keys: None,
        };
        this.load(None, cx);
        this
    }

    pub fn recording_id(&self) -> &str {
        &self.info.id
    }

    /// Where the playback is (seconds).
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The player's length: what it loaded or what the server says, whichever is longer.
    pub fn total(&self) -> f64 {
        total_seconds(self.loaded.as_ref().map_or(f64::NAN, |l| l.duration), &self.info)
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// The audio is being downloaded.
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn error(&self) -> Option<AudioError> {
        self.error.as_ref().map(|e| e.kind)
    }

    fn live(&self) -> bool {
        is_live(self.info.status)
    }

    // ---- loading ------------------------------------------------------------------------------------------------

    /// Downloads the audio (again). `target`: where to go once it is there (the audio playing now stops meanwhile);
    /// None keeps a waiting seek, else the place the audio playing then is at and whether it plays.
    fn load(&mut self, target: Option<Pending>, cx: &mut Context<Self>) {
        let Some(playback) = self.info.playback.clone() else { return };
        if let Some(l) = self.loading.take() {
            l.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(target) = target {
            self.retarget(target, cx);
        }
        let epoch = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
        // The id names a file in the cache folder: only its plain characters (an id is the server's word).
        let name: String = self.info.id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let path = self.cache_dir.join(format!("{name}-{epoch}.{}", extension(&playback)));
        let cancel = Arc::new(AtomicBool::new(false));
        self.loading = Some(Loading { epoch, cancel: cancel.clone() });
        let (client, dir, file) = (self.client.clone(), self.cache_dir.clone(), path.clone());
        let (doc_id, rid) = (self.info.doc_id.clone(), self.info.id.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { fetch(&client, &dir, &doc_id, &rid, &file, &cancel) }).await;
            let kept = this.update(cx, |this, cx| this.loaded_file(epoch, &path, result, cx)).unwrap_or(false);
            if !kept {
                let _ = std::fs::remove_file(&path);
            }
        })
        .detach();
        cx.notify();
    }

    /// A seek (and play) for the audio being loaded: the audio playing now stops until it is there.
    fn retarget(&mut self, target: Pending, cx: &mut Context<Self>) {
        if let Some(l) = &self.loaded {
            l.player.pause();
        }
        self.pending = Some(target);
        self.set_playing(false, cx);
    }

    /// A download ended; true: its file is played now (else the caller deletes it).
    fn loaded_file(&mut self, epoch: u64, path: &Path, result: Result<(), Failure>, cx: &mut Context<Self>) -> bool {
        if self.loading.as_ref().map(|l| l.epoch) != Some(epoch) {
            return false;
        }
        self.loading = None;
        cx.notify();
        if let Err(failure) = result {
            self.fail(failure, cx);
            return false;
        }
        let player = match Player::open_with(path, self.output) {
            Ok(p) => p,
            Err(detail) => {
                let kind = if self.pending.is_some_and(|p| p.play) { AudioError::PressPlay } else { AudioError::Play };
                self.fail(Failure { kind, detail }, cx);
                return false;
            }
        };
        player.set_rate(self.rate);
        let duration = player.duration().unwrap_or(f64::NAN);
        let (t, play) = match self.pending.take() {
            Some(p) if duration.is_finite() => (p.t.min(duration), p.play),
            Some(p) => (p.t, p.play),
            // A reload keeps the place of the audio it replaces, and whether it played.
            None => self.loaded.as_ref().map_or((0., false), |l| (l.player.position(), l.player.playing())),
        };
        self.drop_loaded();
        if t > 0. {
            player.seek(t);
        }
        if play {
            player.play();
        }
        self.loaded = Some(Loaded { player, path: path.to_path_buf(), duration });
        self.error = None;
        self.time = t;
        cx.emit(AudioPlayerEvent::Time(t));
        self.set_playing(play, cx);
        true
    }

    /// A (re)load failed: audio already there stays where it is (a seek waiting for the new audio is dropped);
    /// without any, a seek waits for the next try, without playing.
    fn fail(&mut self, failure: Failure, cx: &mut Context<Self>) {
        self.error = Some(failure);
        match &self.loaded {
            Some(l) => {
                if self.pending.take().is_some() {
                    self.time = l.player.position();
                    cx.emit(AudioPlayerEvent::Time(self.time));
                }
                let playing = l.player.playing();
                self.set_playing(playing, cx);
            }
            None => {
                if let Some(p) = &mut self.pending {
                    p.play = false;
                }
                self.set_playing(false, cx);
            }
        }
    }

    /// Stops the audio and deletes its file.
    fn drop_loaded(&mut self) {
        if let Some(l) = self.loaded.take() {
            let path = l.path.clone();
            drop(l);
            let _ = std::fs::remove_file(path);
        }
    }

    fn cancel_loading(&mut self) {
        if let Some(l) = self.loading.take() {
            l.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The recording changed (the feed, the list): a live recording that ended is loaded again where it is, and so is
    /// audio that changed or appeared; audio that went away (converting) is dropped, its place kept for when it is back.
    pub fn set_info(&mut self, info: &RecordingInfo, cx: &mut Context<Self>) {
        if *info == self.info {
            return;
        }
        if info.id != self.info.id {
            self.cancel_loading();
            self.drop_loaded();
            self.info = info.clone();
            self.pending = None;
            self.error = None;
            self.time = 0.;
            cx.emit(AudioPlayerEvent::Time(0.));
            self.set_playing(false, cx);
            self.load(None, cx);
            cx.notify();
            return;
        }
        let was_live = self.live();
        let before = std::mem::replace(&mut self.info, info.clone());
        match (&before.playback, &info.playback) {
            (_, None) => {
                if let Some(l) = &self.loaded {
                    self.pending = Some(Pending { t: l.player.position(), play: false });
                }
                self.cancel_loading();
                self.drop_loaded();
                self.set_playing(false, cx);
            }
            (None, Some(_)) => self.load(None, cx),
            (Some(a), Some(b)) => {
                if a != b || was_live && !self.live() {
                    self.load(None, cx);
                }
            }
        }
        cx.notify();
    }

    /// "최신": a live recording's audio up to now (the place kept).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(None, cx);
    }

    // ---- playing ------------------------------------------------------------------------------------------------

    fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        if playing != self.playing {
            self.playing = playing;
            cx.emit(AudioPlayerEvent::Playing(playing));
        }
        if playing {
            self.start_ticking(cx);
        }
        cx.notify();
    }

    fn start_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let more = this.update(cx, |this, cx| this.tick(cx)).unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    /// While playing: the time, the end, a device that failed. False: the ticking stops.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(l) = &self.loaded else {
            self.ticking = false;
            self.set_playing(false, cx);
            return false;
        };
        if let Some(detail) = l.player.error() {
            self.device_failed(detail, cx);
            self.ticking = false;
            return false;
        }
        let (t, playing) = (l.player.position(), l.player.playing());
        if t != self.time {
            self.time = t;
            cx.emit(AudioPlayerEvent::Time(t));
        }
        self.set_playing(playing, cx);
        self.ticking = playing;
        playing
    }

    /// The output device failed (unplugged): a new player on the same file, paused where it was (nothing starts on
    /// the speakers by itself).
    fn device_failed(&mut self, detail: String, cx: &mut Context<Self>) {
        let Some(l) = self.loaded.take() else { return };
        let (t, path, duration) = (l.player.position(), l.path.clone(), l.duration);
        drop(l);
        match Player::open_with(&path, self.output) {
            Ok(player) => {
                player.set_rate(self.rate);
                player.seek(t);
                self.loaded = Some(Loaded { player, path, duration });
            }
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                self.pending = Some(Pending { t, play: false });
            }
        }
        self.error = Some(Failure { kind: AudioError::Play, detail });
        self.set_playing(false, cx);
    }

    /// Plays from `t` (a transcript line, a memo's recording chip): a live recording not loaded that far is loaded
    /// again first; audio still downloading plays from there once it is in.
    pub fn play_from(&mut self, t: f64, cx: &mut Context<Self>) {
        if self.info.playback.is_none() {
            cx.emit(AudioPlayerEvent::NoPlayableFile);
            return;
        }
        let t = t.max(0.);
        self.time = t;
        cx.emit(AudioPlayerEvent::Time(t));
        let live = self.live();
        match &self.loaded {
            None => {
                self.pending = Some(Pending { t, play: true });
                if self.loading.is_none() {
                    self.load(None, cx);
                }
            }
            Some(l) => match seek_to(live, l.duration, t) {
                Seek::At(t) => {
                    l.player.seek(t);
                    l.player.play();
                    self.error = None;
                    self.set_playing(true, cx);
                }
                Seek::Reload(t) => self.reload_to(Pending { t, play: true }, cx),
            },
        }
        cx.notify();
    }

    /// Past the loaded end of a live recording: loaded again, then `target` (a reload already on its way takes it).
    fn reload_to(&mut self, target: Pending, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            self.retarget(target, cx);
        } else {
            self.load(Some(target), cx);
        }
    }

    /// A seek waits for audio being (re)loaded, or for a download to be tried again.
    fn waiting(&self) -> bool {
        self.pending.is_some() && (self.loading.is_some() || self.loaded.is_none())
    }

    /// The play button: play or pause. Audio still downloading plays once it is in (pressed again: it will not); a
    /// failed download is tried again.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.info.playback.is_none() {
            return;
        }
        if self.waiting() || self.loaded.is_none() {
            let play = !self.pending.is_some_and(|p| p.play);
            self.pending = Some(Pending { t: self.pending.map_or(self.time, |p| p.t), play });
            if self.loading.is_none() {
                self.error = None;
                self.load(None, cx);
            }
            cx.notify();
            return;
        }
        if let Some(l) = &self.loaded {
            if l.player.playing() {
                self.pause(cx);
            } else {
                l.player.play();
                self.error = None;
                self.set_playing(true, cx);
            }
        }
    }

    pub fn play(&mut self, cx: &mut Context<Self>) {
        let on = if self.waiting() || self.loaded.is_none() {
            self.pending.is_some_and(|p| p.play)
        } else {
            self.loaded.as_ref().is_some_and(|l| l.player.playing())
        };
        if !on {
            self.toggle(cx);
        }
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if let Some(l) = &self.loaded {
            l.player.pause();
        }
        if let Some(p) = &mut self.pending {
            p.play = false;
        }
        self.set_playing(false, cx);
    }

    /// Moves the playback to `t` (playing on if it played): a live recording not loaded that far is loaded again first.
    pub fn seek(&mut self, t: f64, cx: &mut Context<Self>) {
        let t = t.max(0.);
        self.time = t;
        cx.emit(AudioPlayerEvent::Time(t));
        let live = self.live();
        match &self.loaded {
            None => {
                let play = self.pending.is_some_and(|p| p.play);
                self.pending = Some(Pending { t, play });
                if self.loading.is_none() && self.error.is_none() {
                    self.load(None, cx);
                }
            }
            Some(l) => match seek_to(live, l.duration, t) {
                Seek::At(t) => l.player.seek(t),
                Seek::Reload(t) => {
                    let play = self.pending.map_or(l.player.playing(), |p| p.play);
                    self.reload_to(Pending { t, play }, cx);
                }
            },
        }
        cx.notify();
    }

    /// The playback rate (clamped into 0.5–3; NaN is ignored). RateChanged when it changed.
    pub fn set_rate(&mut self, rate: f64, cx: &mut Context<Self>) {
        if self.change_rate(rate, cx) {
            cx.emit(AudioPlayerEvent::RateChanged(self.rate));
        }
    }

    fn change_rate(&mut self, rate: f64, cx: &mut Context<Self>) -> bool {
        let rate = clamp_rate(rate);
        if rate.is_nan() || rate == self.rate {
            return false;
        }
        self.rate = rate;
        if let Some(l) = &self.loaded {
            l.player.set_rate(rate);
        }
        cx.notify();
        true
    }

    /// A rate set in the bubble: the box shows it too.
    fn apply_rate(&mut self, rate: f64, window: &mut Window, cx: &mut Context<Self>) {
        if self.rate_drag.is_some() {
            self.rate_dragged |= self.change_rate(rate, cx);
        } else {
            self.set_rate(rate, cx);
        }
        self.show_rate_in_box(false, window, cx);
    }

    // ---- the seek bar -------------------------------------------------------------------------------------------

    fn time_at(&self, x: Pixels) -> f64 {
        let Some(rail) = rail_of(&self.seek_rail).filter(|r| r.width > 0.) else { return self.time };
        let fraction = ((f32::from(x) as f64 - rail.left) / rail.width).clamp(0., 1.);
        (fraction * self.total().max(1.) / SEEK_STEP).round() * SEEK_STEP
    }

    fn seek_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.seek_focus.focus(window, cx);
        let t = self.time_at(e.position.x);
        self.seek_drag = Some(t);
        self.seek(t, cx);
    }

    fn seek_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            return;
        }
        let t = match k.key.as_str() {
            "left" | "down" => self.time - SEEK_KEY_STEP,
            "right" | "up" => self.time + SEEK_KEY_STEP,
            "home" => 0.,
            "end" => self.total(),
            _ => return,
        };
        cx.stop_propagation();
        self.seek(t.clamp(0., self.total().max(1.)), cx);
    }

    // ---- the speed slider ---------------------------------------------------------------------------------------

    fn rate_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.slider_focus.focus(window, cx);
        if e.click_count >= 2 {
            self.rate_drag = None;
            self.apply_rate(1., window, cx);
            return;
        }
        let (grip, step) = RateGrip::press(f32::from(e.position.x) as f64, rail_of(&self.rate_rail), self.rate, true);
        self.rate_drag = Some((grip, step.drag));
        self.rate_dragged = false;
        if let Some(rate) = step.set_rate {
            self.apply_rate(rate, window, cx);
        }
        cx.notify();
    }

    fn rate_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
            return;
        }
        let key = match k.key.as_str() {
            "right" | "up" => RateKey::Up,
            "left" | "down" => RateKey::Down,
            "pageup" => RateKey::PageUp,
            "pagedown" => RateKey::PageDown,
            "home" => RateKey::Home,
            "end" => RateKey::End,
            _ => return,
        };
        cx.stop_propagation();
        let next = rate_after_key(self.rate, key);
        if next != self.rate {
            self.apply_rate(next, window, cx);
        }
    }

    // ---- drags (the pointer anywhere in the window) ---------------------------------------------------------------

    fn drag_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            self.drag_end(window, cx);
            return;
        }
        if let Some((mut grip, drag)) = self.rate_drag {
            let step = grip.moved(f32::from(e.position.x) as f64, rail_of(&self.rate_rail), self.rate);
            self.rate_drag = Some((grip, step.map_or(drag, |s| s.drag)));
            if let Some(rate) = step.and_then(|s| s.set_rate) {
                self.apply_rate(rate, window, cx);
            }
            cx.notify();
        }
        if let Some(last) = self.seek_drag {
            let t = self.time_at(e.position.x);
            if (t - last).abs() >= SEEK_STEP {
                self.seek_drag = Some(t);
                self.seek(t, cx);
            }
        }
    }

    fn drag_end(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.rate_drag.take().is_some() && std::mem::take(&mut self.rate_dragged) {
            cx.emit(AudioPlayerEvent::RateChanged(self.rate));
        }
        self.seek_drag = None;
        cx.notify();
    }

    /// While a slider is dragged, the pointer's moves and its release anywhere in the window are its.
    fn drag_listeners(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.rate_drag.is_none() && self.seek_drag.is_none() {
            return None;
        }
        let player = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = player.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            let _ = moved.update(cx, |p, cx| p.drag_move(e, window, cx));
                        }
                    });
                    let released = player.clone();
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                            let _ = released.update(cx, |p, cx| p.drag_end(window, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }

    // ---- the typed rate -------------------------------------------------------------------------------------------

    /// The bubble opened (made the box the first time, put the rate in it) or closed (a typed rate is applied). The
    /// popover follows `rate_open`: closed here, it closes on the next frame.
    fn rate_opened(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.rate_open = open;
        if !open {
            self.commit_box(window, cx);
            self.box_keys = None;
            self.drag_end(window, cx);
            return;
        }
        if self.rate_box.is_none() {
            let state = cx.new(|cx| InputState::new(window, cx).validate(|text, _| text.chars().count() <= RATE_BOX_MAX_CHARS));
            self._box_events = Some(cx.subscribe_in(&state, window, |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_box(window, cx),
                // Focusing the box selects its text, so typing replaces the rate.
                InputEvent::Focus => state.update(cx, |s, cx| s.select_all(window, cx)),
                InputEvent::Change => {}
            }));
            self.rate_box = Some(state);
        }
        self.show_rate_in_box(true, window, cx);
        let player = cx.entity().downgrade();
        self.box_keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let handled = player.update(cx, |p, cx| p.box_key(&event.keystroke, window, cx)).unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        }));
        cx.notify();
    }

    /// What is typed in the box, when it is not what the box was given.
    fn typed(&self, cx: &App) -> Option<String> {
        let value = self.rate_box.as_ref()?.read(cx).value();
        (value != self.box_shows).then(|| value.to_string())
    }

    /// The rate into the box (unless something is typed there, or `force`). Setting an input's text focuses it: the
    /// focus goes back where it was.
    fn show_rate_in_box(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.rate_box.clone() else { return };
        if !force && self.typed(cx).is_some() {
            return;
        }
        let text = SharedString::from(format_rate(self.rate));
        if state.read(cx).value() != text {
            let focused = window.focused(cx);
            state.update(cx, |s, cx| s.set_value(text.clone(), window, cx));
            match focused {
                Some(f) => f.focus(window, cx),
                None => window.blur(cx),
            }
        }
        self.box_shows = text;
    }

    /// The typed rate (Enter, the box losing focus, the bubble closing): as typed, clamped into the range; not a
    /// number or nothing typed → the rate stays.
    fn commit_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.typed(cx) else { return };
        let m = &es_i18n::msg().recording.rate;
        match commit_typed_rate(&text, self.rate) {
            TypedRate::Empty => {}
            TypedRate::NotANumber => window.push_notification(Notification::info(m.not_a_number), cx),
            TypedRate::Rate { rate, clamped, changed } => {
                if clamped {
                    let text = (m.clamped)(&format_rate(MIN_RATE), &format_rate(MAX_RATE), &format_rate(rate));
                    window.push_notification(Notification::info(text), cx);
                }
                if changed {
                    self.set_rate(rate, cx);
                }
            }
        }
        self.show_rate_in_box(true, window, cx);
    }

    /// A key in the box: ↑ / ↓ step from what is typed (or the rate); Escape drops what was typed, with nothing typed
    /// it closes the bubble (the input's own Escape does not reach the bubble). True: the key was the box's.
    fn box_key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.rate_box.clone() else { return false };
        if !state.read(cx).focus_handle(cx).is_focused(window) || state.read(cx).is_composing() {
            return false;
        }
        let m = &key.modifiers;
        if m.alt || m.control || m.platform || m.shift {
            return false;
        }
        match key.key.as_str() {
            "escape" if self.typed(cx).is_some() => self.show_rate_in_box(true, window, cx),
            "escape" => self.rate_opened(false, window, cx),
            "up" | "down" => {
                let dir = if key.key == "up" { RateDir::Up } else { RateDir::Down };
                let next = box_step(&state.read(cx).value(), self.rate, dir);
                self.set_rate(next, cx);
                self.show_rate_in_box(true, window, cx);
            }
            _ => return false,
        }
        true
    }

    // ---- the row ------------------------------------------------------------------------------------------------

    /// The player row: play / pause, the time, the seek bar, the speed, `extra` (the tab's toggles), "최신" for a live
    /// recording, the error. Without audio: the line saying why (being prepared, or none).
    pub fn render_controls(&mut self, extra: impl IntoIterator<Item = AnyElement>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let m = &es_i18n::msg().recording.detail;
        let theme = cx.theme().clone();
        if self.info.playback.is_none() {
            let text = if player_preparing(&self.info) { m.preparing } else { m.no_playable_file };
            return div().text_sm().text_color(theme.muted_foreground).child(text).into_any_element();
        }
        let waiting = self.pending.is_some_and(|p| p.play);
        let shows_pause = self.playing || waiting;
        let total = self.total();
        let error = self.error.as_ref().map(|e| (audio_error_text(e.kind), e.detail.clone()));
        let t = crate::palette::tokens(cx);
        let accent_strong = t.accent_strong;
        h_flex()
            .id("rec-player")
            .w_full()
            .flex_wrap()
            .gap_x(px(8.))
            .gap_y(px(6.))
            .items_center()
            .child(
                // `.rec-play`: a round accent button.
                h_flex()
                    .id("rec-play")
                    .debug_selector(|| "rec-play".into())
                    .flex_none()
                    .size(px(34.))
                    .justify_center()
                    .rounded_full()
                    .bg(t.accent)
                    .text_color(t.accent_contrast)
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent_strong))
                    .child(crate::assets::media_icon(if shows_pause { IconName::Pause } else { IconName::Play }).size(px(16.)))
                    .tooltip(move |window, cx| Tooltip::new(if shows_pause { m.pause } else { m.play }).build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(t.text_2)
                    .whitespace_nowrap()
                    .child(format!("{} / {}", format_clock(self.time), format_clock(total))),
            )
            .child(self.render_seek_bar(total, window, cx))
            .child(self.render_rate(window, cx))
            .children(extra)
            .when(self.live(), |row| {
                row.child(
                    Button::new("rec-latest")
                        .xsmall()
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .label(m.latest)
                        .tooltip(m.latest_title)
                        .loading(self.loading.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                )
            })
            .when(waiting && self.loading.is_some(), |row| {
                row.child(div().text_xs().text_color(theme.muted_foreground).child(es_i18n::msg().main.loading))
            })
            .when_some(error, |row, (text, detail)| {
                row.child(
                    div()
                        .id("rec-player-error")
                        .text_xs()
                        .text_color(theme.danger)
                        .child(text)
                        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx)),
                )
            })
            .children(self.drag_listeners(cx))
            .into_any_element()
    }

    fn render_seek_bar(&self, total: f64, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = crate::palette::tokens(cx);
        let end = total.max(1.);
        let fraction = (self.time.min(end) / end).clamp(0., 1.) as f32;
        let focused = self.seek_focus.is_focused(window);
        div()
            .id("rec-seek")
            .debug_selector(|| "rec-seek".into())
            .track_focus(&self.seek_focus)
            .flex_1()
            .min_w(px(80.))
            .h(px(20.))
            .flex()
            .items_center()
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| this.seek_press(e, window, cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.seek_key(e, cx)))
            .child(
                // The range input with accent-color: an accent track up to the thumb, a filled accent thumb.
                div()
                    .relative()
                    .w_full()
                    .h(px(6.))
                    .rounded_full()
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.surface_2)
                    .child(measure(&self.seek_rail))
                    .child(div().absolute().top_0().left_0().h_full().w(relative(fraction)).rounded_full().bg(t.accent))
                    .child(
                        div()
                            .absolute()
                            .top(px(-6.))
                            .left(relative(fraction))
                            .ml(px(-8.))
                            .size(px(16.))
                            .rounded_full()
                            .bg(t.accent)
                            .when(focused, |thumb| {
                                thumb.shadow(vec![BoxShadow {
                                    color: t.accent.opacity(0.3),
                                    offset: point(px(0.), px(0.)),
                                    blur_radius: px(0.),
                                    spread_radius: px(3.),
                                    inset: false,
                                }])
                            }),
                    ),
            )
    }

    /// The speed button and its bubble.
    fn render_rate(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording.rate;
        let label = format_rate(self.rate);
        let player = cx.entity().downgrade();
        Popover::new("rec-rate")
            .open(self.rate_open)
            .anchor(Anchor::BottomCenter)
            .arrow(true)
            .track_focus(&self.slider_focus)
            .trigger(
                Button::new("rec-rate-btn")
                    .debug_selector(|| "rec-rate-btn".into())
                    .xsmall()
                    .outline()
                    .w(px(52.))
                    .h(px(26.))
                    .rounded(px(6.))
                    .label(format!("{label}×"))
                    .accessibility_label((m.button)(&label))
                    .tooltip(m.title),
            )
            .on_open_change(move |open, window, cx| {
                let _ = player.update(cx, |p, cx| p.rate_opened(*open, window, cx));
            })
            .when(self.rate_open, |popover| popover.child(self.render_bubble(window, cx)))
    }

    fn render_bubble(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording.rate;
        let theme = cx.theme().clone();
        let typed = match &self.rate_box {
            Some(state) => Input::new(state).xsmall().w(px(56.)).into_any_element(),
            None => div().text_sm().child(format_rate(self.rate)).into_any_element(),
        };
        v_flex()
            .w(px(272.))
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().text_sm().font_weight(FontWeight::SEMIBOLD).child(m.title))
                    .child(
                        h_flex()
                            .id("rec-rate-box")
                            .debug_selector(|| "rec-rate-box".into())
                            .gap_1()
                            .items_center()
                            .text_sm()
                            .child(typed)
                            .child("×")
                            .tooltip(move |window, cx| Tooltip::new(m.box_title).build(window, cx)),
                    )
                    .child(
                        Button::new("rec-rate-reset")
                            .xsmall()
                            .ghost()
                            .icon(IconName::RotateCcw)
                            .label("1×")
                            .accessibility_label(m.reset)
                            .tooltip(m.reset_title)
                            .disabled(self.rate == 1.)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apply_rate(1., window, cx);
                                this.slider_focus.focus(window, cx);
                            })),
                    ),
            )
            .child(self.render_slider(&theme, window, cx))
    }

    /// The 0.5×–3× slider: the filled track, the tick marks (numbered under LABELLED_RATES), the thumb (a little
    /// bigger while held on a mark).
    fn render_slider(&self, theme: &gpui_kit::component::theme::Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &es_i18n::msg().recording.rate;
        let drag = self.rate_drag.map(|(_, d)| d);
        let shown = drag.map_or(self.rate, |d| d.pos);
        let caught = drag.is_some_and(|d| d.caught());
        let at = |rate: f64| relative(rate_fraction(rate) as f32);
        let focused = self.slider_focus.is_focused(window);
        let thumb = if caught { 18. } else { 16. };
        let ticks = SNAP_RATES.iter().map(|&mark| {
            let major = LABELLED_RATES.contains(&mark);
            let on = mark == shown;
            div()
                .absolute()
                .left(at(mark))
                .ml(px(-1.))
                .top(px(if major { -4. } else { -2. }))
                .w(px(2.))
                .h(px(if major { 12. } else { 8. }))
                .rounded_full()
                .bg(if on { theme.primary } else { theme.border })
        });
        let labels = LABELLED_RATES.iter().map(|&mark| {
            div()
                .absolute()
                .left(at(mark))
                .ml(px(-16.))
                .top(px(12.))
                .w(px(32.))
                .flex()
                .justify_center()
                .text_xs()
                .text_color(if mark == shown { theme.foreground } else { theme.muted_foreground })
                .child(format_rate(mark))
        });
        div()
            .id("rec-rate-slider")
            .debug_selector(|| "rec-rate-slider".into())
            .track_focus(&self.slider_focus)
            .w_full()
            .h(px(40.))
            .px(px(10.))
            .pt(px(10.))
            .cursor(CursorStyle::PointingHand)
            .tooltip(move |window, cx| Tooltip::new(m.slider_title).build(window, cx))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| this.rate_press(e, window, cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.rate_key(e, window, cx)))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(theme.muted)
                    .child(measure(&self.rate_rail))
                    .child(div().absolute().top_0().left_0().h_full().w(at(shown)).rounded_full().bg(theme.primary))
                    .children(ticks)
                    .children(labels)
                    .child(
                        div()
                            .absolute()
                            .left(at(shown))
                            .ml(px(-thumb / 2.))
                            .top(px(2. - thumb / 2.))
                            .size(px(thumb))
                            .rounded_full()
                            .bg(theme.background)
                            .border_2()
                            .border_color(if focused || caught { theme.ring } else { theme.primary })
                            .shadow_sm(),
                    ),
            )
    }
}

/// The player against a small local server that serves a WAV, on the silent output (nothing is heard): the waits,
/// the reloads of a live recording and their files; the speed bubble with the mouse and the keys; the seek bar.
#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;
    // Rust's #[test], not GPUI's (the glob of gpui_kit brings that one).
    use core::prelude::v1::test;

    type Events = Rc<RefCell<Vec<String>>>;

    /// A 16-bit mono WAV of a quiet 440 Hz tone at 16 kHz.
    fn wav(seconds: f64) -> Vec<u8> {
        let rate = 16_000u32;
        let data: Vec<u8> = (0..(rate as f64 * seconds) as usize)
            .flat_map(|i| (((2. * std::f64::consts::PI * 440. * i as f64 / rate as f64).sin() * 3000.) as i16).to_le_bytes())
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    /// A server on a free local port that answers every request with `body` (a WAV); counts the requests.
    fn serve(body: Vec<u8>) -> (Arc<Client>, Arc<AtomicU64>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let count = Arc::new(AtomicU64::new(0));
        let counted = count.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
                    head.push(b[0]);
                }
                counted.fetch_add(1, Ordering::SeqCst);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        (Arc::new(Client::new(origin, es_api::Auth::None, "test")), count)
    }

    /// A recording of 2 s (the server says), with or without audio.
    fn info(status: &str, playback: bool) -> RecordingInfo {
        let playback = if playback { serde_json::json!({ "url": "/x/audio", "mime": "audio/wav" }) } else { serde_json::Value::Null };
        serde_json::from_value(serde_json::json!({
            "id": "rec-1", "docId": "doc-1", "title": "t", "source": "live", "status": status, "language": "ko", "model": "m",
            "liveTranscribe": true, "createdAt": "2026-01-01T00:00:00Z", "durationSec": 2.0, "transcriptStatus": "none",
            "transcribedSec": 0.0, "alignment": "none", "hasManualMarkers": false, "playback": playback,
        }))
        .unwrap()
    }

    /// A player on the silent output (it opens its output once the file is in), and its cache folder.
    fn player(cx: &mut TestAppContext, name: &str, client: Arc<Client>, info: &RecordingInfo, rate: f64) -> (Entity<AudioPlayer>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("es-audio-player-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = dir.clone();
        let player = cx.new(|cx| {
            let mut player = AudioPlayer::new(client, cache, info, rate, cx);
            player.output = Output::Silent { rate: Output::SILENT_RATE };
            player
        });
        (player, dir)
    }

    fn record(cx: &mut TestAppContext, player: &Entity<AudioPlayer>) -> Events {
        let events = Events::default();
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(player, move |_, e: &AudioPlayerEvent, _| {
                seen.borrow_mut().push(match e {
                    AudioPlayerEvent::Time(t) => format!("time {t:.2}"),
                    AudioPlayerEvent::Playing(p) => format!("playing {p}"),
                    AudioPlayerEvent::RateChanged(r) => format!("rate {r}"),
                    AudioPlayerEvent::NoPlayableFile => "none".into(),
                })
            })
            .detach()
        });
        events
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = match std::fs::read_dir(dir) {
            Ok(d) => d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    /// Runs the app until `done` (the downloads run on threads of their own).
    fn settle(cx: &mut TestAppContext, player: &Entity<AudioPlayer>, done: impl Fn(&AudioPlayer) -> bool) {
        for _ in 0..1000 {
            cx.run_until_parked();
            if player.read_with(cx, |p, _| done(p)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("not settled");
    }

    /// The time after a tick.
    fn ticked(cx: &mut TestAppContext, player: &Entity<AudioPlayer>) -> f64 {
        cx.executor().advance_clock(TICK);
        cx.run_until_parked();
        player.read_with(cx, |p, _| p.time())
    }

    #[gpui_kit::test]
    fn plays_reloads_and_cleans_up(cx: &mut TestAppContext) {
        let (client, requests) = serve(wav(3.));
        let (player, dir) = player(cx, "plays", client, &info("recording", true), 1.25);
        let events = record(cx, &player);
        // A play before the file is in waits for it.
        player.update(cx, |p, cx| p.play_from(1., cx));
        settle(cx, &player, |p| p.loaded.is_some());
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        let first = files(&dir);
        assert_eq!(first.len(), 1, "{first:?}");
        assert!(first[0].starts_with("rec-1-") && first[0].ends_with(".wav"), "{first:?}");
        player.read_with(cx, |p, _| {
            assert!(p.playing());
            assert!((p.total() - 3.).abs() < 0.01, "{}", p.total());
            assert_eq!(p.rate(), 1.25);
        });
        let t0 = ticked(cx, &player);
        assert!((1.0..1.5).contains(&t0), "{t0}");
        std::thread::sleep(Duration::from_millis(400));
        let t = ticked(cx, &player);
        assert!((0.35..0.65).contains(&(t - t0)), "0.4 s at 1.25×: {t0} → {t}");
        assert!(events.borrow().iter().any(|e| e == "playing true"), "{:?}", events.borrow());

        // Pause, seek, rate.
        player.update(cx, |p, cx| {
            p.pause(cx);
            p.seek(0.5, cx);
            p.set_rate(9., cx);
        });
        player.read_with(cx, |p, _| {
            assert!(!p.playing());
            assert_eq!(p.time(), 0.5);
            assert_eq!(p.rate(), 3.);
        });
        assert!(events.borrow().iter().any(|e| e == "rate 3"));

        // Past the loaded end of a live recording: loaded again, then played from there (the end of the new file).
        player.update(cx, |p, cx| p.play_from(10., cx));
        assert!(player.read_with(cx, |p, _| p.loading()));
        settle(cx, &player, |p| !p.loading());
        assert_eq!(requests.load(Ordering::SeqCst), 2);
        let second = files(&dir);
        assert_eq!(second.len(), 1, "the old file is gone: {second:?}");
        assert_ne!(second, first);
        player.read_with(cx, |p, _| assert!((p.time() - 3.).abs() < 0.01, "{}", p.time()));

        // The recording ends: loaded again where it is.
        player.update(cx, |p, cx| p.seek(1., cx));
        player.update(cx, |p, cx| p.set_info(&info("ready", true), cx));
        settle(cx, &player, |p| !p.loading());
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        player.read_with(cx, |p, _| assert!((p.time() - 1.).abs() < 0.01, "{}", p.time()));
        assert_eq!(files(&dir).len(), 1);

        // Without audio: the tab is told; the place is kept for when the audio is back.
        player.update(cx, |p, cx| p.set_info(&info("converting", false), cx));
        player.update(cx, |p, cx| p.play_from(0., cx));
        assert_eq!(events.borrow().last().map(String::as_str), Some("none"));
        assert_eq!(files(&dir).len(), 0);
        player.update(cx, |p, cx| p.set_info(&info("ready", true), cx));
        settle(cx, &player, |p| !p.loading());
        player.read_with(cx, |p, _| assert!((p.time() - 1.).abs() < 0.01, "the place is kept: {}", p.time()));
        assert_eq!(files(&dir).len(), 1);

        // Gone: its file too.
        cx.update(|_| drop(player));
        cx.run_until_parked();
        assert_eq!(files(&dir).len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct Harness {
        player: Entity<AudioPlayer>,
    }

    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let row = self.player.update(cx, |p, cx| p.render_controls(Vec::new(), window, cx));
            div().size_full().flex().flex_col().justify_end().p_4().child(row)
        }
    }

    // It finds the controls by their debug selectors, which gpui keeps only with debug assertions: `cargo test` runs it,
    // CI's tests (the ci-test profile, no debug assertions) skip it.
    #[gpui_kit::test]
    #[cfg_attr(not(debug_assertions), ignore = "debug selectors are off in release builds")]
    fn the_speed_bubble_and_the_seek_bar(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (client, _) = serve(wav(1.));
        let (player, dir) = player(cx, "bubble", client, &info("ready", true), 1.);
        settle(cx, &player, |p| p.loaded.is_some());
        let events = record(cx, &player);
        let rates = |events: &Events| events.borrow().iter().filter(|e| e.starts_with("rate")).cloned().collect::<Vec<_>>();
        let shown = player.clone();
        let window = cx.add_window(move |window, cx| {
            let view = cx.new(|_| Harness { player: shown });
            gpui_kit::base::Root::new(view, window, cx)
        });
        let vcx = &mut VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();
        let rate = |vcx: &mut VisualTestContext| player.read_with(vcx, |p, _| p.rate());
        let open = |vcx: &mut VisualTestContext| player.read_with(vcx, |p, _| p.rate_open);
        let none = Modifiers::default();
        let button = vcx.debug_bounds("rec-rate-btn").expect("the speed button");
        vcx.simulate_click(button.center(), none);
        vcx.run_until_parked();
        assert!(open(vcx));
        let slider = vcx.debug_bounds("rec-rate-slider").expect("the slider");
        assert!(slider.bottom() < button.top(), "the bubble is above the button: {slider:?} {button:?}");

        // The keys: the slider has the keyboard once the bubble opens.
        vcx.simulate_keystrokes("right");
        assert_eq!(rate(vcx), 1.05);
        vcx.simulate_keystrokes("pageup");
        assert_eq!(rate(vcx), 1.25);
        vcx.simulate_keystrokes("end");
        assert_eq!(rate(vcx), 3.);
        vcx.simulate_keystrokes("home");
        assert_eq!(rate(vcx), 0.5);

        // A drag along the track, held on the 2× mark near it; the tab hears of the rate once the drag ends.
        let rail = player.read_with(vcx, |p, _| p.rate_rail.get()).expect("the rail drawn");
        let at = |r: f64| point(rail.origin.x + rail.size.width * rate_fraction(r) as f32, rail.center().y);
        events.borrow_mut().clear();
        vcx.simulate_mouse_down(at(1.), MouseButton::Left, none);
        assert_eq!(rate(vcx), 1.);
        vcx.simulate_mouse_move(at(1.6), Some(MouseButton::Left), none);
        vcx.simulate_mouse_move(at(1.98), Some(MouseButton::Left), none);
        assert_eq!(rate(vcx), 2.);
        assert!(rates(&events).is_empty(), "{:?}", events.borrow());
        vcx.simulate_mouse_up(at(1.98), MouseButton::Left, none);
        vcx.run_until_parked();
        assert_eq!(rates(&events), ["rate 2"]);

        // A double-click: 1×.
        let (position, button_left) = (slider.center(), MouseButton::Left);
        vcx.simulate_event(MouseDownEvent { button: button_left, position, modifiers: none, click_count: 2, first_mouse: false });
        vcx.simulate_event(MouseUpEvent { button: button_left, position, modifiers: none, click_count: 2 });
        assert_eq!(rate(vcx), 1.);

        // The box: a typed rate on Enter, ↑ a step, Escape drops what was typed, out of range → the end.
        let boxed = vcx.debug_bounds("rec-rate-box").expect("the box");
        vcx.simulate_click(point(boxed.origin.x + px(10.), boxed.center().y), none);
        vcx.run_until_parked();
        vcx.simulate_keystrokes("cmd-a");
        vcx.simulate_input("1.75");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(rate(vcx), 1.75);
        vcx.simulate_keystrokes("up");
        assert_eq!(rate(vcx), 1.8);
        vcx.simulate_keystrokes("cmd-a");
        vcx.simulate_input("2.4");
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert_eq!(rate(vcx), 1.8);
        assert!(open(vcx), "Escape with something typed only drops it");
        assert_eq!(player.read_with(vcx, |p, cx| p.rate_box.as_ref().unwrap().read(cx).value()), "1.8");
        vcx.simulate_keystrokes("cmd-a");
        vcx.simulate_input("9");
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(rate(vcx), 3.);

        // Closing: Escape (from the box, from the slider), the button, a press outside.
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!open(vcx));
        assert!(vcx.debug_bounds("rec-rate-slider").is_none());
        vcx.simulate_click(button.center(), none);
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("rec-rate-slider").is_some());
        vcx.simulate_keystrokes("left");
        assert_eq!(rate(vcx), 2.95);
        vcx.simulate_keystrokes("escape");
        vcx.run_until_parked();
        assert!(!open(vcx));
        assert!(vcx.debug_bounds("rec-rate-slider").is_none());
        vcx.simulate_click(button.center(), none);
        vcx.run_until_parked();
        assert!(open(vcx));
        vcx.simulate_click(button.center(), none);
        vcx.run_until_parked();
        assert!(!open(vcx), "the button closes it");
        vcx.simulate_click(button.center(), none);
        vcx.run_until_parked();
        assert!(open(vcx));
        vcx.simulate_click(point(px(5.), px(5.)), none);
        vcx.run_until_parked();
        assert!(!open(vcx));
        assert!(vcx.debug_bounds("rec-rate-slider").is_none());

        // The seek bar (2 s: the server's length) and the play button.
        let seek = vcx.debug_bounds("rec-seek").expect("the seek bar");
        let along = |f: f32| point(seek.origin.x + seek.size.width * f, seek.center().y);
        vcx.simulate_click(along(0.5), none);
        let t = player.read_with(vcx, |p, _| p.time());
        assert!((t - 1.).abs() < 0.1, "{t}");
        vcx.simulate_mouse_down(along(0.2), MouseButton::Left, none);
        vcx.simulate_mouse_move(along(0.8), Some(MouseButton::Left), none);
        vcx.simulate_mouse_up(along(0.8), MouseButton::Left, none);
        let t = player.read_with(vcx, |p, _| p.time());
        assert!((t - 1.5).abs() < 0.1, "dragged to 80 %: {t}");
        let play = vcx.debug_bounds("rec-play").expect("the play button");
        vcx.simulate_click(play.center(), none);
        assert!(player.read_with(vcx, |p, _| p.playing()));
        vcx.simulate_click(play.center(), none);
        assert!(!player.read_with(vcx, |p, _| p.playing()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
