//! Mono f32 audio from one rate to another (rubato), as a stream: the resampler's delay is skipped, so the first
//! output sample is the first input sample's, and a flush gives exactly the samples the input made (input × ratio,
//! rounded). The same rate passes through untouched.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

pub struct Resample {
    resampler: Option<Fft<f32>>,
    /// Input waiting for the resampler's next chunk.
    input: Vec<f32>,
    /// Output frames still to skip: the resampler's delay.
    skip: usize,
    /// Input frames taken in and output samples given out since the last flush.
    frames_in: u64,
    samples_out: u64,
    rate_in: u32,
    rate_out: u32,
}

impl Resample {
    pub fn new(rate_in: u32, rate_out: u32) -> Self {
        let (rate_in, rate_out) = (rate_in.max(1), rate_out.max(1));
        let resampler = (rate_in != rate_out).then(|| {
            // 100 ms of input per chunk (any rate: rubato rounds to what it needs).
            Fft::<f32>::new(rate_in as usize, rate_out as usize, (rate_in / 10).max(1) as usize, 1, FixedSync::Input).expect("a resampler for positive rates")
        });
        let skip = resampler.as_ref().map_or(0, |r| r.output_delay());
        Resample { resampler, input: Vec::new(), skip, frames_in: 0, samples_out: 0, rate_in, rate_out }
    }

    pub fn rate_out(&self) -> u32 {
        self.rate_out
    }

    /// Adds input; appends the output it completes to `out`.
    pub fn push(&mut self, mono: &[f32], out: &mut Vec<f32>) {
        self.frames_in += mono.len() as u64;
        if self.resampler.is_none() {
            self.samples_out += mono.len() as u64;
            out.extend_from_slice(mono);
            return;
        }
        self.input.extend_from_slice(mono);
        while self.resampler.as_ref().is_some_and(|r| self.input.len() >= r.input_frames_next()) {
            self.step(out);
        }
    }

    /// The rest of the input and what the resampler holds, cut to the samples owed; the next push starts afresh.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        if self.resampler.is_some() {
            let owed = (self.frames_in as f64 * self.rate_out as f64 / self.rate_in as f64).round() as u64;
            let start = out.len();
            while self.samples_out < owed {
                let need = self.resampler.as_ref().map_or(0, |r| r.input_frames_next());
                if self.input.len() < need {
                    self.input.resize(need, 0.);
                }
                if !self.step(out) {
                    break;
                }
            }
            let over = self.samples_out.saturating_sub(owed) as usize;
            out.truncate(out.len().saturating_sub(over).max(start));
        }
        self.reset();
    }

    /// Forgets everything held (a seek).
    pub fn reset(&mut self) {
        if let Some(r) = &mut self.resampler {
            r.reset();
            self.skip = r.output_delay();
        }
        self.input.clear();
        self.frames_in = 0;
        self.samples_out = 0;
    }

    /// One chunk through the resampler, its delay skipped; false when it failed.
    fn step(&mut self, out: &mut Vec<f32>) -> bool {
        let Some(r) = &mut self.resampler else { return false };
        let need = r.input_frames_next();
        let chunk: Vec<f32> = self.input.drain(..need).collect();
        let Ok(adapter) = InterleavedSlice::new(&chunk, 1, need) else { return false };
        let Ok(res) = r.process(&adapter, None) else { return false };
        let data = res.take_data();
        let from = self.skip.min(data.len());
        self.skip -= from;
        self.samples_out += (data.len() - from) as u64;
        out.extend_from_slice(&data[from..]);
        true
    }
}
