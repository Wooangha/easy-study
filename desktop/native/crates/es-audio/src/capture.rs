//! The microphone as the live recording takes it (the web client's AudioWorklet tap; DESIGN §22): mono, 16 kHz,
//! s16le, in blocks of 100 ms (es_core::recording::pcm::BLOCK_FRAMES). `To16k` turns whatever the device gives
//! (any rate, any channel count, f32) into those blocks — pure, so it is tested without a device; `Microphone` opens
//! the input device with cpal and feeds it, off the audio thread.
//!
//! Opening the microphone asks the system for permission the first time (macOS shows its prompt): only a recording
//! the student starts opens it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use es_core::recording::pcm::BLOCK_FRAMES;
use es_core::types::LIVE_SAMPLE_RATE;

use crate::resample::Resample;

/// Device audio (interleaved f32 at `rate_in`, `channels` wide) → 16 kHz mono s16le blocks of BLOCK_FRAMES.
pub struct To16k {
    channels: usize,
    resample: Resample,
    /// 16 kHz samples waiting for a whole block.
    out: Vec<f32>,
}

impl To16k {
    pub fn new(rate_in: u32, channels: u16) -> Self {
        To16k { channels: channels.max(1) as usize, resample: Resample::new(rate_in, LIVE_SAMPLE_RATE), out: Vec::new() }
    }

    /// Adds interleaved device samples; returns the whole blocks they complete.
    pub fn push(&mut self, interleaved: &[f32]) -> Vec<Vec<u8>> {
        let mono: Vec<f32> = interleaved.chunks(self.channels).map(|frame| frame.iter().sum::<f32>() / frame.len() as f32).collect();
        self.resample.push(&mono, &mut self.out);
        let block = BLOCK_FRAMES as usize;
        let mut done = Vec::new();
        while self.out.len() >= block {
            done.push(self.take(block));
        }
        done
    }

    /// Everything held back (a pause, the stop), as one last block with exactly the samples the input made since
    /// the last flush (it may be longer than 100 ms: what the resampler held). The next push starts afresh.
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        self.resample.flush(&mut self.out);
        let n = self.out.len();
        (n > 0).then(|| self.take(n))
    }

    /// The first `n` waiting samples as s16le bytes.
    fn take(&mut self, n: usize) -> Vec<u8> {
        self.out.drain(..n).flat_map(|v| to_i16(v).to_le_bytes()).collect()
    }
}

/// A float sample as s16 (×32768, clamped), as the worklet did.
fn to_i16(v: f32) -> i16 {
    (v * 32768.).round().clamp(-32768., 32767.) as i16
}

/// What the microphone sends the app.
#[derive(Debug)]
pub enum MicEvent {
    /// 100 ms of 16 kHz mono s16le (the last of a pause or the stop may be shorter).
    Block(Vec<u8>),
    /// Sent by `pause` after its last block: everything taken so far was sent.
    Flushed,
    /// The device failed or went away (unplugged): the recording pauses.
    Error(String),
}

/// An open input device. Capture runs until dropped; `pause` stops taking audio (the recording clock stops) and hands
/// what was held back as a last block, then `Flushed`.
pub struct Microphone {
    _stream: cpal::Stream,
    on: Arc<AtomicBool>,
    convert: Arc<Mutex<To16k>>,
    tx: Sender<MicEvent>,
    pub name: String,
    pub rate: u32,
    pub channels: u16,
}

impl Microphone {
    /// Opens the default input device (asks for the permission the first time on macOS), paused or not.
    pub fn open(paused: bool) -> Result<(Microphone, Receiver<MicEvent>), String> {
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or("no input device")?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_default();
        let config = device.default_input_config().map_err(|e| e.to_string())?;
        let (rate, channels) = (config.sample_rate(), config.channels());
        let convert = Arc::new(Mutex::new(To16k::new(rate, channels)));
        let on = Arc::new(AtomicBool::new(!paused));
        let (tx, rx) = channel();
        let sink = Sink { on: on.clone(), convert: convert.clone(), tx: tx.clone() };
        let stream_config = config.config();
        let stream = match config.sample_format() {
            SampleFormat::F32 => input_stream::<f32>(&device, &stream_config, sink),
            SampleFormat::I16 => input_stream::<i16>(&device, &stream_config, sink),
            SampleFormat::U16 => input_stream::<u16>(&device, &stream_config, sink),
            SampleFormat::I32 => input_stream::<i32>(&device, &stream_config, sink),
            SampleFormat::F64 => input_stream::<f64>(&device, &stream_config, sink),
            other => return Err(format!("unsupported input format {other:?}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((Microphone { _stream: stream, on, convert, tx, name, rate, channels }, rx))
    }

    pub fn paused(&self) -> bool {
        !self.on.load(Ordering::Relaxed)
    }

    /// Stops taking audio; what was held back goes out as a last block.
    pub fn pause(&self) {
        self.on.store(false, Ordering::Relaxed);
        if let Some(b) = self.convert.lock().ok().and_then(|mut c| c.flush()) {
            let _ = self.tx.send(MicEvent::Block(b));
        }
        let _ = self.tx.send(MicEvent::Flushed);
    }

    pub fn resume(&self) {
        self.on.store(true, Ordering::Relaxed);
    }
}

/// Where the device's audio goes: through the converter to the app, while on.
struct Sink {
    on: Arc<AtomicBool>,
    convert: Arc<Mutex<To16k>>,
    tx: Sender<MicEvent>,
}

fn input_stream<T>(device: &cpal::Device, config: &cpal::StreamConfig, sink: Sink) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let errors = sink.tx.clone();
    let mut floats: Vec<f32> = Vec::new();
    device
        .build_input_stream(
            *config,
            move |data: &[T], _| {
                if !sink.on.load(Ordering::Relaxed) {
                    return;
                }
                floats.clear();
                floats.extend(data.iter().map(|s| s.to_sample::<f32>()));
                let blocks = sink.convert.lock().map(|mut c| c.push(&floats)).unwrap_or_default();
                for b in blocks {
                    let _ = sink.tx.send(MicEvent::Block(b));
                }
            },
            move |e| {
                let _ = errors.send(MicEvent::Error(e.to_string()));
            },
            None,
        )
        .map_err(|e| e.to_string())
}
