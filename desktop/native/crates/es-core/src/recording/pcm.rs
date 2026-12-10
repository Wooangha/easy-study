//! Live-recording audio (web/src/lib/recording/pcm.ts): PCM s16le, mono, 16 kHz. Captured blocks (100 ms in the web
//! client's AudioWorklet) are collected into ~1 s chunks that go to the local store, from where the uploader sends them
//! with `?offset=` (the byte offset in the recording's single append-only stream).

use crate::ink::js_round;
use crate::types::LIVE_SAMPLE_RATE;

/// Bytes per second of live audio (s16le mono): 32 000.
pub const BYTES_PER_SECOND: u64 = LIVE_SAMPLE_RATE as u64 * 2;
/// Frames in one captured block (100 ms; the web client's WORKLET_BLOCK_FRAMES).
pub const BLOCK_FRAMES: u32 = LIVE_SAMPLE_RATE / 10;
/// Size of the chunks written to the local store (1 s; the protocol spike's verified unit).
pub const CHUNK_BYTES: usize = BYTES_PER_SECOND as usize;

/// The recording clock: seconds of audio in `bytes` of s16le mono 16 kHz (bytesToSeconds).
pub fn bytes_to_seconds(bytes: u64) -> f64 {
    bytes as f64 / BYTES_PER_SECOND as f64
}

/// Whole samples (an even byte count) of `seconds` of audio (secondsToBytes): Math.round of the samples, never below 0.
pub fn seconds_to_bytes(seconds: f64) -> u64 {
    let samples = js_round(seconds * f64::from(LIVE_SAMPLE_RATE)).max(0.);
    if samples.is_finite() { samples as u64 * 2 } else { 0 }
}

/// Why a PcmChunker refused (pcm.ts throws).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmError {
    /// The chunk size is not a positive even number.
    ChunkSize(usize),
    /// A block of an odd byte count (half a sample).
    HalfSample,
}

/// Collects captured blocks into chunks of exactly `chunk_bytes` (the last one, from flush, may be shorter); blocks are
/// copied (PcmChunker).
#[derive(Clone, Debug)]
pub struct PcmChunker {
    chunk_bytes: usize,
    buf: Vec<u8>,
}

impl PcmChunker {
    pub fn new(chunk_bytes: usize) -> Result<Self, PcmError> {
        if chunk_bytes == 0 || !chunk_bytes.is_multiple_of(2) {
            return Err(PcmError::ChunkSize(chunk_bytes));
        }
        Ok(PcmChunker { chunk_bytes, buf: Vec::with_capacity(chunk_bytes) })
    }

    pub fn chunk_bytes(&self) -> usize {
        self.chunk_bytes
    }

    /// Bytes held back until the next full chunk or flush.
    pub fn pending_bytes(&self) -> usize {
        self.buf.len()
    }

    /// Adds a block; the chunks it completed (usually none or one).
    pub fn push(&mut self, block: &[u8]) -> Result<Vec<Vec<u8>>, PcmError> {
        if !block.len().is_multiple_of(2) {
            return Err(PcmError::HalfSample);
        }
        let mut out = Vec::new();
        let mut rest = block;
        while !rest.is_empty() {
            let n = (self.chunk_bytes - self.buf.len()).min(rest.len());
            self.buf.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            if self.buf.len() == self.chunk_bytes {
                out.push(std::mem::replace(&mut self.buf, Vec::with_capacity(self.chunk_bytes)));
            }
        }
        Ok(out)
    }

    /// The partial chunk (pause, stop, the app going away), or None when nothing is held.
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        (!self.buf.is_empty()).then(|| std::mem::take(&mut self.buf))
    }

    /// Drops what is held (a crash would lose it too).
    pub fn reset(&mut self) {
        self.buf.clear();
    }
}

impl Default for PcmChunker {
    /// Chunks of CHUNK_BYTES.
    fn default() -> Self {
        PcmChunker { chunk_bytes: CHUNK_BYTES, buf: Vec::with_capacity(CHUNK_BYTES) }
    }
}

/// Joins byte blocks (stored blocks → one request body; concatBytes).
pub fn concat_bytes<T: AsRef<[u8]>>(parts: &[T]) -> Vec<u8> {
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.as_ref().len()).sum());
    for p in parts {
        out.extend_from_slice(p.as_ref());
    }
    out
}

/// The signal level of a block (levelOf): RMS and peak in dBFS, −100 for silence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub rms_db: f64,
    pub peak_db: f64,
}

/// Level of a block of samples. (log10 is the platform's: the last bit may differ from V8's.)
pub fn level_of(samples: &[i16]) -> Level {
    if samples.is_empty() {
        return Level { rms_db: -100., peak_db: -100. };
    }
    let (mut sum, mut peak) = (0f64, 0f64);
    for &s in samples {
        let v = f64::from(s) / 32768.;
        sum += v * v;
        peak = peak.max(v.abs());
    }
    let to_db = |x: f64| if x > 0. { (20. * x.log10()).max(-100.) } else { -100. };
    Level { rms_db: to_db((sum / samples.len() as f64).sqrt()), peak_db: to_db(peak) }
}

/// The meter's position 0..1 for a level in dBFS: −60 dB (and below) → 0, 0 dB → 1 (meterFraction).
pub fn meter_fraction(db: f64) -> f64 {
    if !db.is_finite() {
        return 0.;
    }
    ((db + 60.) / 60.).clamp(0., 1.)
}

/// The samples of an s16le byte block (samplesOf; a trailing odd byte is left out).
pub fn samples_of(block: &[u8]) -> Vec<i16> {
    block.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b)).collect()
}
