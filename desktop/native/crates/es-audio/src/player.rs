//! The 녹음 tab's player (DESIGN §22; the web client's <audio> element): a recording's audio file (the server's m4a
//! of an upload, or the WAV of a live recording's PCM) decoded packet by packet (symphonia), resampled to the output
//! device's rate (rubato), played at 0.5–3× with the pitch kept (signalsmith-stretch) and sent to the device (cpal).
//!
//! `Renderer` is the pure part, tested without a device: blocks of output with the recording time they play, the
//! stretcher's latency accounted for. `Player` runs one on a thread, keeps ~150 ms ahead of the device and says
//! where the playback is (the time of the sample the device took last). Its output is the default device, or a
//! silent one (`Output::Silent`: the tests, with EASY_STUDY_FAKE_AUDIO_OUT set) that takes the samples in real time
//! and drops them, so nothing is heard.

use std::collections::VecDeque;
use std::fs::File;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use signalsmith_stretch::Stretch;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

use crate::resample::Resample;

/// Output frames per rendered block (about 10 ms).
pub const BLOCK_FRAMES: usize = 512;
/// How far the player keeps ahead of the device: a seek or a new rate is heard within about this.
pub const AHEAD_SECONDS: f64 = 0.15;

fn seconds(time: Time) -> f64 {
    time.as_nanos() as f64 / 1e9
}

/// A file's audio as mono f32 at its own rate, packet by packet.
pub struct Source {
    path: std::path::PathBuf,
    /// The reader got to the end (an mp4 reader cannot seek from there: it is opened again).
    at_end: bool,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    rate: u32,
    channels: usize,
    time_base: Option<TimeBase>,
    duration: Option<f64>,
    buf: Vec<f32>,
    /// Frames to drop from the next decoded audio: a seek lands on a packet that starts before the time asked.
    drop: u64,
}

impl Source {
    pub fn open(path: &Path) -> Result<Source, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let format = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).map_err(|e| e.to_string())?;
        let track = format.default_track(TrackType::Audio).ok_or("no audio track")?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("no audio parameters")?.clone();
        let rate = params.sample_rate.ok_or("no sample rate")?;
        let channels = params.channels.as_ref().map_or(1, |c| c.count()).max(1);
        let time_base = track.time_base;
        let duration = match (time_base, track.duration) {
            (Some(tb), Some(d)) => tb.calc_time(Timestamp::new(d.get() as i64)).map(seconds),
            _ => track.num_frames.map(|n| n as f64 / rate as f64),
        };
        let id = track.id;
        let decoder = symphonia::default::get_codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).map_err(|e| e.to_string())?;
        Ok(Source { path: path.to_path_buf(), at_end: false, format, decoder, track: id, rate, channels, time_base, duration, buf: Vec::new(), drop: 0 })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Seconds, when the file says.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    /// The next decoded audio, mono; None at the end. A packet that does not decode is skipped.
    pub fn next_audio(&mut self) -> Option<Vec<f32>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) | Err(_) => {
                    self.at_end = true;
                    return None;
                }
            };
            if packet.track_id != self.track {
                continue;
            }
            let Ok(audio) = self.decoder.decode(&packet) else { continue };
            self.buf.resize(audio.samples_interleaved(), 0.);
            audio.copy_to_slice_interleaved(&mut self.buf);
            let c = self.channels;
            let mut mono: Vec<f32> = self.buf.chunks(c).map(|f| f.iter().sum::<f32>() / c as f32).collect();
            if self.drop > 0 {
                let n = (self.drop as usize).min(mono.len());
                mono.drain(..n);
                self.drop -= n as u64;
            }
            if !mono.is_empty() {
                return Some(mono);
            }
        }
    }

    /// Moves to `t` seconds: the next audio starts there (as near as the file allows); false when it cannot.
    pub fn seek(&mut self, t: f64) -> bool {
        let Some(time) = Time::try_from_secs_f64(t.max(0.)) else { return false };
        if self.at_end {
            match Source::open(&self.path) {
                Ok(fresh) => *self = fresh,
                Err(_) => return false,
            }
        }
        let Ok(to) = self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) }) else { return false };
        self.decoder.reset();
        self.drop = match self.time_base {
            Some(tb) => {
                let (req, got) = (tb.calc_time(to.required_ts), tb.calc_time(to.actual_ts));
                match (req, got) {
                    (Some(r), Some(a)) => ((seconds(r) - seconds(a)).max(0.) * self.rate as f64).round() as u64,
                    _ => 0,
                }
            }
            None => 0,
        };
        true
    }
}

/// Output audio and the recording time it plays: from `t0` (its first sample) to `t1` (just after its last).
#[derive(Clone, Debug, PartialEq)]
pub struct Rendered {
    pub samples: Vec<f32>,
    pub t0: f64,
    pub t1: f64,
}

/// A source played at a rate, at the device's sample rate.
pub struct Renderer {
    source: Source,
    resample: Resample,
    stretch: Stretch,
    out_rate: u32,
    rate: f64,
    /// Resampled audio waiting for the stretcher, and the recording time of its first sample.
    feed: Vec<f32>,
    feed_t: f64,
    /// Where the playback started (a seek): no block plays earlier than that.
    floor: f64,
    /// The fraction of an input frame carried to the next block (so any rate is exact over time).
    carry: f64,
    eof: bool,
    done: bool,
}

impl Renderer {
    pub fn new(source: Source, out_rate: u32) -> Self {
        let resample = Resample::new(source.rate(), out_rate);
        Renderer {
            source,
            resample,
            stretch: Stretch::preset_default(1, out_rate),
            out_rate,
            rate: 1.,
            feed: Vec::new(),
            feed_t: 0.,
            floor: 0.,
            carry: 0.,
            eof: false,
            done: false,
        }
    }

    pub fn duration(&self) -> Option<f64> {
        self.source.duration()
    }

    /// The playback rate from the next block on (0.5–3).
    pub fn set_rate(&mut self, rate: f64) {
        if rate.is_finite() && rate > 0. {
            self.rate = rate.clamp(0.25, 4.);
        }
    }

    /// Plays from `t` seconds next (a time past the end ends the playback).
    pub fn seek(&mut self, t: f64) {
        let t = t.max(0.);
        let ok = self.source.seek(t);
        self.resample.reset();
        self.stretch.reset();
        self.feed.clear();
        self.feed_t = t;
        self.floor = t;
        self.carry = 0.;
        self.eof = !ok;
        self.done = !ok;
    }

    /// The stretcher's delay from input to output, in recording seconds.
    fn latency(&self) -> f64 {
        (self.stretch.input_latency() as f64 + self.stretch.output_latency() as f64 * self.rate) / self.out_rate as f64
    }

    fn decode_more(&mut self) {
        match self.source.next_audio() {
            Some(mono) => self.resample.push(&mono, &mut self.feed),
            None => {
                self.resample.flush(&mut self.feed);
                self.eof = true;
            }
        }
    }

    /// The next block (BLOCK_FRAMES long, the last one longer: the stretcher's tail); None after the end.
    pub fn render(&mut self) -> Option<Rendered> {
        if self.done {
            return None;
        }
        let want = BLOCK_FRAMES as f64 * self.rate + self.carry;
        let n_in = want.floor() as usize;
        while self.feed.len() < n_in && !self.eof {
            self.decode_more();
        }
        let lat = self.latency();
        let step = |frames: usize, out_rate: u32| frames as f64 / out_rate as f64;
        if self.feed.len() >= n_in {
            self.carry = want - n_in as f64;
            let input: Vec<f32> = self.feed.drain(..n_in).collect();
            let mut out = vec![0f32; BLOCK_FRAMES];
            self.stretch.process(&input, &mut out);
            let t0 = self.feed_t - lat;
            self.feed_t += step(n_in, self.out_rate);
            let t1 = self.feed_t - lat;
            return Some(Rendered { samples: out, t0: t0.max(self.floor), t1: t1.max(self.floor) });
        }
        // The end: the rest, the stretcher's input latency in silence, then what it still holds.
        self.done = true;
        let mut input: Vec<f32> = std::mem::take(&mut self.feed);
        let rest = input.len();
        input.resize(rest + self.stretch.input_latency(), 0.);
        let n_out = (input.len() as f64 / self.rate).round() as usize;
        let tail = self.stretch.output_latency();
        let mut out = vec![0f32; n_out + tail];
        self.stretch.process(&input, &mut out[..n_out]);
        self.stretch.flush(&mut out[n_out..]);
        let t0 = (self.feed_t - lat).max(self.floor);
        let end = self.feed_t + step(rest, self.out_rate);
        Some(Rendered { samples: out, t0, t1: end.max(t0) })
    }
}

/// A run of samples waiting for the device and the time they play.
struct Mark {
    len: usize,
    left: usize,
    t0: f64,
    t1: f64,
}

struct State {
    playing: bool,
    rate: f64,
    /// A seek the worker has not done yet; `generation` counts seeks (a block rendered before one is dropped).
    seek: Option<f64>,
    generation: u64,
    quit: bool,
    ring: VecDeque<f32>,
    marks: VecDeque<Mark>,
    position: f64,
    ended: bool,
    error: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    /// The device's callback: the next samples (silence while paused or waiting).
    fn fill(&self, out: &mut [f32]) {
        let Ok(mut s) = self.state.lock() else {
            out.fill(0.);
            return;
        };
        for v in out.iter_mut() {
            *v = 0.;
            if !s.playing {
                continue;
            }
            let Some(sample) = s.ring.pop_front() else {
                if s.ended && s.seek.is_none() {
                    s.playing = false;
                }
                continue;
            };
            *v = sample;
            if let Some(m) = s.marks.front_mut() {
                m.left -= 1;
                let done = m.len - m.left;
                let t = m.t0 + (m.t1 - m.t0) * done as f64 / m.len as f64;
                if m.left == 0 {
                    s.marks.pop_front();
                }
                s.position = t;
            }
        }
        drop(s);
        self.wake.notify_one();
    }

    fn quitting(&self) -> bool {
        self.state.lock().map_or(true, |s| s.quit)
    }
}

/// The environment variable that makes `Output::from_env` silent (set by the UI tests).
pub const FAKE_OUTPUT_ENV: &str = "EASY_STUDY_FAKE_AUDIO_OUT";

/// Where a player's audio goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The default output device.
    Device,
    /// No device: a thread takes `rate` samples a second, in real time, and drops them. The playback moves as it
    /// would on a device (position, rate, end) and nothing is heard.
    Silent { rate: u32 },
}

impl Output {
    /// The sample rate of the silent output.
    pub const SILENT_RATE: u32 = 48_000;

    /// Silent when EASY_STUDY_FAKE_AUDIO_OUT is set (to anything), else the device.
    pub fn from_env() -> Output {
        match std::env::var_os(FAKE_OUTPUT_ENV) {
            Some(_) => Output::Silent { rate: Output::SILENT_RATE },
            None => Output::Device,
        }
    }
}

/// What takes the samples: the device's stream, or the silent output's thread.
enum Sink {
    Device { _stream: cpal::Stream },
    Silent(Option<JoinHandle<()>>),
}

/// The silent output: every 10 ms, as many samples as the time since the start asks for.
fn silent_sink(shared: Arc<Shared>, rate: u32) -> Result<JoinHandle<()>, String> {
    thread::Builder::new()
        .name("es-player-silent".into())
        .spawn(move || {
            let start = Instant::now();
            let mut taken = 0u64;
            let mut buf = Vec::new();
            while !shared.quitting() {
                thread::sleep(Duration::from_millis(10));
                let due = (start.elapsed().as_secs_f64() * rate as f64) as u64;
                // At most 100 ms at once (a thread that was not scheduled for long does not rush through the audio).
                let n = (due - taken).min(rate as u64 / 10) as usize;
                taken = due;
                buf.resize(n, 0.);
                shared.fill(&mut buf);
            }
        })
        .map_err(|e| e.to_string())
}

/// A recording playing on an output (`Player::open`: the default device, silent with EASY_STUDY_FAKE_AUDIO_OUT). It
/// starts paused at 0; dropping it stops it.
pub struct Player {
    shared: Arc<Shared>,
    sink: Sink,
    worker: Option<JoinHandle<()>>,
    duration: Option<f64>,
    pub device: String,
}

impl Player {
    /// On `Output::from_env()`: the default device, or the silent output in the tests.
    pub fn open(path: &Path) -> Result<Player, String> {
        Player::open_with(path, Output::from_env())
    }

    pub fn open_with(path: &Path, output: Output) -> Result<Player, String> {
        let source = Source::open(path)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                playing: false,
                rate: 1.,
                seek: None,
                generation: 0,
                quit: false,
                ring: VecDeque::new(),
                marks: VecDeque::new(),
                position: 0.,
                ended: false,
                error: None,
            }),
            wake: Condvar::new(),
        });
        let (sink, out_rate, name) = match output {
            Output::Device => {
                let (stream, out_rate, name) = device_stream(shared.clone())?;
                (Sink::Device { _stream: stream }, out_rate, name)
            }
            Output::Silent { rate } => {
                let rate = rate.max(8_000);
                (Sink::Silent(Some(silent_sink(shared.clone(), rate)?)), rate, "silent".to_string())
            }
        };
        let mut renderer = Renderer::new(source, out_rate);
        let duration = renderer.duration();
        let ahead = (AHEAD_SECONDS * out_rate as f64) as usize;
        let worker_shared = shared.clone();
        let worker = thread::Builder::new()
            .name("es-player".into())
            .spawn(move || work(&worker_shared, &mut renderer, ahead))
            .map_err(|e| e.to_string());
        let worker = match worker {
            Ok(w) => w,
            Err(e) => {
                // The silent output's thread ends with the player that never was.
                if let Ok(mut s) = shared.state.lock() {
                    s.quit = true;
                }
                return Err(e);
            }
        };
        Ok(Player { shared, sink, worker: Some(worker), duration, device: name })
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut s = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let r = f(&mut s);
        drop(s);
        self.shared.wake.notify_all();
        r
    }

    /// Seconds, when the file says.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    /// Plays (from the start again after the end).
    pub fn play(&self) {
        let ended = self.with(|s| s.ended && s.ring.is_empty() && s.seek.is_none());
        if ended {
            self.seek(0.);
        }
        self.with(|s| s.playing = true);
    }

    pub fn pause(&self) {
        self.with(|s| s.playing = false);
    }

    pub fn playing(&self) -> bool {
        self.with(|s| s.playing)
    }

    /// Plays from `t` seconds (what was buffered is dropped, so it is heard at once).
    pub fn seek(&self, t: f64) {
        let t = match self.duration {
            Some(d) => t.clamp(0., d),
            None => t.max(0.),
        };
        self.with(|s| {
            s.seek = Some(t);
            s.generation += 1;
            s.ring.clear();
            s.marks.clear();
            s.position = t;
            s.ended = false;
        });
    }

    pub fn set_rate(&self, rate: f64) {
        self.with(|s| s.rate = rate);
    }

    /// Where the playback is, in recording seconds.
    pub fn position(&self) -> f64 {
        self.with(|s| s.position)
    }

    /// Played to the end (and stopped there).
    pub fn ended(&self) -> bool {
        self.with(|s| s.ended && s.ring.is_empty() && s.seek.is_none())
    }

    /// The device failed (unplugged): the app opens a new player.
    pub fn error(&self) -> Option<String> {
        self.with(|s| s.error.clone())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.with(|s| s.quit = true);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        if let Sink::Silent(thread) = &mut self.sink
            && let Some(t) = thread.take()
        {
            let _ = t.join();
        }
    }
}

/// The default output device's stream (playing), its sample rate and the device's name.
fn device_stream(shared: Arc<Shared>) -> Result<(cpal::Stream, u32, String), String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no output device")?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_default();
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let out_rate = config.sample_rate();
    let stream_config = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => output_stream::<f32>(&device, &stream_config, shared),
        SampleFormat::I16 => output_stream::<i16>(&device, &stream_config, shared),
        SampleFormat::U16 => output_stream::<u16>(&device, &stream_config, shared),
        SampleFormat::I32 => output_stream::<i32>(&device, &stream_config, shared),
        SampleFormat::F64 => output_stream::<f64>(&device, &stream_config, shared),
        other => return Err(format!("unsupported output format {other:?}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, out_rate, name))
}

fn output_stream<T>(device: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = (config.channels as usize).max(1);
    let errors = shared.clone();
    let mut mono: Vec<f32> = Vec::new();
    device
        .build_output_stream(
            *config,
            move |data: &mut [T], _| {
                mono.resize(data.len() / channels, 0.);
                shared.fill(&mut mono);
                for (frame, v) in data.chunks_mut(channels).zip(&mono) {
                    frame.fill(T::from_sample(*v));
                }
            },
            move |e| {
                if let Ok(mut s) = errors.state.lock() {
                    s.error = Some(e.to_string());
                    s.playing = false;
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// The player's thread: renders ahead of the device, does the seeks.
fn work(shared: &Shared, renderer: &mut Renderer, ahead: usize) {
    loop {
        let (generation, seek, rate) = {
            let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if s.quit {
                    return;
                }
                if s.seek.is_some() || !s.ended && s.ring.len() < ahead {
                    break;
                }
                s = shared.wake.wait_timeout(s, Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
            }
            (s.generation, s.seek.take(), s.rate)
        };
        if let Some(t) = seek {
            renderer.seek(t);
        }
        renderer.set_rate(rate);
        let block = renderer.render();
        let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.generation != generation || s.seek.is_some() {
            continue;
        }
        match block {
            Some(b) if !b.samples.is_empty() => {
                let len = b.samples.len();
                s.ring.extend(b.samples);
                s.marks.push_back(Mark { len, left: len, t0: b.t0, t1: b.t1 });
            }
            Some(_) => {}
            None => s.ended = true,
        }
    }
}
