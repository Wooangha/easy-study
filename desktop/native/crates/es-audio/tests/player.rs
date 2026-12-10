//! The player's renderer (es_audio::player::Renderer): a recording's file played at 0.5–3× at the device's rate —
//! every block says which recording time it plays, and that time is where the audio really is (a click in the file
//! is heard when the block's time says), the pitch is kept, seeks start where asked, the end is the file's end.

use std::path::{Path, PathBuf};
use std::process::Command;

use es_audio::player::{Renderer, Source};

/// A 16-bit mono WAV of `samples` at `rate`.
fn write_wav(path: &Path, rate: u32, samples: &[f32]) {
    let data: Vec<u8> = samples.iter().flat_map(|v| ((v * 32767.).round().clamp(-32768., 32767.) as i16).to_le_bytes()).collect();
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
    std::fs::write(path, out).unwrap();
}

/// Quiet noise with a loud 5 ms click at each of `clicks` (seconds).
fn clicks(rate: u32, seconds: f64, clicks: &[f64]) -> Vec<f32> {
    let n = (rate as f64 * seconds) as usize;
    let mut seed = 12345u32;
    let mut v: Vec<f32> = (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((seed >> 16) as f32 / 65536. - 0.5) * 0.01
        })
        .collect();
    for &c in clicks {
        let at = (c * rate as f64) as usize;
        let len = rate as usize / 200;
        for (i, s) in v[at..at + len].iter_mut().enumerate() {
            *s = 0.9 * (i as f32 * 0.9).sin();
        }
    }
    v
}

fn tone(rate: u32, seconds: f64, hz: f64) -> Vec<f32> {
    (0..(rate as f64 * seconds) as usize).map(|i| (0.5 * (2. * std::f64::consts::PI * hz * i as f64 / rate as f64).sin()) as f32).collect()
}

/// Every sample with the recording time it plays.
fn play_all(r: &mut Renderer) -> (Vec<f32>, Vec<f64>) {
    let (mut samples, mut times) = (Vec::new(), Vec::new());
    while let Some(b) = r.render() {
        let n = b.samples.len();
        assert!(b.t1 >= b.t0, "time goes forward within a block");
        if let Some(&last) = times.last() {
            assert!(b.t0 >= last - 1e-9, "and from block to block: {} after {last}", b.t0);
        }
        for i in 0..n {
            times.push(b.t0 + (b.t1 - b.t0) * i as f64 / n as f64);
        }
        samples.extend(b.samples);
    }
    (samples, times)
}

/// The times the clicks are heard at: where the output is loud, one per run of loud samples.
fn heard(samples: &[f32], times: &[f64], out_rate: u32) -> Vec<f64> {
    let mut found = Vec::new();
    let mut quiet_until = 0;
    for (i, v) in samples.iter().enumerate() {
        if v.abs() > 0.3 && i >= quiet_until {
            found.push(times[i]);
            quiet_until = i + out_rate as usize / 4;
        }
    }
    found
}

fn scratch(name: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    (dir, path)
}

#[test]
fn clicks_are_heard_at_their_time_at_every_rate_and_the_end_is_the_files_end() {
    let (_dir, path) = scratch("c.wav");
    write_wav(&path, 48_000, &clicks(48_000, 4., &[1., 2., 3.]));
    for rate in [0.5, 1., 1.5, 2., 3.] {
        let mut r = Renderer::new(Source::open(&path).unwrap(), 48_000);
        assert_eq!(r.duration(), Some(4.));
        r.set_rate(rate);
        let (samples, times) = play_all(&mut r);
        let at = heard(&samples, &times, 48_000);
        assert_eq!(at.len(), 3, "{rate}×: {at:?}");
        for (got, want) in at.iter().zip([1., 2., 3.]) {
            assert!((got - want).abs() < 0.02, "{rate}×: a click at {want} s heard at {got} s");
        }
        assert!((times.last().unwrap() - 4.).abs() < 0.01, "{rate}×: ends at {}", times.last().unwrap());
        let played = samples.len() as f64 / 48_000.;
        assert!((played - 4. / rate).abs() < 0.2, "{rate}×: {played} s of output for 4 s at {rate}×");
    }
}

#[test]
fn a_16_khz_live_recording_plays_at_the_devices_rate() {
    let (_dir, path) = scratch("asr.wav");
    write_wav(&path, 16_000, &clicks(16_000, 3., &[0.5, 2.]));
    for out_rate in [44_100, 48_000] {
        let mut r = Renderer::new(Source::open(&path).unwrap(), out_rate);
        let (samples, times) = play_all(&mut r);
        let at = heard(&samples, &times, out_rate);
        assert_eq!(at.len(), 2, "{out_rate}: {at:?}");
        assert!((at[0] - 0.5).abs() < 0.02 && (at[1] - 2.).abs() < 0.02, "{out_rate}: {at:?}");
        assert!((samples.len() as f64 / out_rate as f64 - 3.).abs() < 0.2);
    }
}

#[test]
fn a_seek_starts_where_asked_and_past_the_end_there_is_nothing() {
    let (_dir, path) = scratch("c.wav");
    write_wav(&path, 48_000, &clicks(48_000, 4., &[1., 3.]));
    let mut r = Renderer::new(Source::open(&path).unwrap(), 48_000);
    r.set_rate(2.);
    let first = r.render().unwrap();
    assert_eq!(first.t0, 0.);
    r.seek(2.5);
    let (samples, times) = play_all(&mut r);
    assert!(times[0] >= 2.5 && times[0] < 2.51, "{}", times[0]);
    let at = heard(&samples, &times, 48_000);
    assert_eq!(at.len(), 1, "only the click after 2.5 s: {at:?}");
    assert!((at[0] - 3.).abs() < 0.02, "{at:?}");
    r.seek(10.);
    assert!(r.render().is_none_or(|b| b.t1 <= 4.0001), "nothing past the end");
    r.seek(0.);
    let (samples, times) = play_all(&mut r);
    assert_eq!(heard(&samples, &times, 48_000).len(), 2, "back to the start");
}

#[test]
fn the_pitch_is_kept() {
    let (_dir, path) = scratch("t.wav");
    write_wav(&path, 48_000, &tone(48_000, 4., 440.));
    for rate in [0.5, 2., 3.] {
        let mut r = Renderer::new(Source::open(&path).unwrap(), 48_000);
        r.set_rate(rate);
        let (samples, _) = play_all(&mut r);
        let body = &samples[samples.len() / 4..samples.len() / 2];
        let crossings = body.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count();
        let hz = crossings as f64 * 48_000. / body.len() as f64;
        assert!((hz - 440.).abs() < 5., "{rate}×: {hz} Hz");
    }
}

#[test]
fn a_rate_change_while_playing_keeps_the_times_right() {
    let (_dir, path) = scratch("c.wav");
    write_wav(&path, 48_000, &clicks(48_000, 4., &[1., 3.]));
    let mut r = Renderer::new(Source::open(&path).unwrap(), 48_000);
    let (mut samples, mut times) = (Vec::new(), Vec::new());
    while let Some(b) = r.render() {
        if b.t0 > 2. {
            r.set_rate(2.5);
        }
        let n = b.samples.len();
        times.extend((0..n).map(|i| b.t0 + (b.t1 - b.t0) * i as f64 / n as f64));
        samples.extend(b.samples);
    }
    let at = heard(&samples, &times, 48_000);
    assert_eq!(at.len(), 2, "{at:?}");
    assert!((at[0] - 1.).abs() < 0.02 && (at[1] - 3.).abs() < 0.03, "{at:?}");
}

#[test]
fn an_m4a_upload_decodes_and_seeks() {
    let Ok(out) = Command::new("ffmpeg").arg("-version").output() else { return };
    if !out.status.success() {
        return;
    }
    let (dir, path) = scratch("playback.m4a");
    let wav = dir.path().join("src.wav");
    write_wav(&wav, 44_100, &clicks(44_100, 5., &[1., 4.]));
    let ok = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-i"])
        .arg(&wav)
        .args(["-c:a", "aac", "-b:a", "96k"])
        .arg(&path)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg made the m4a");
    let mut r = Renderer::new(Source::open(&path).unwrap(), 48_000);
    let d = r.duration().unwrap();
    assert!((d - 5.).abs() < 0.1, "{d}");
    let (samples, times) = play_all(&mut r);
    let at = heard(&samples, &times, 48_000);
    assert_eq!(at.len(), 2, "{at:?}");
    assert!((at[0] - 1.).abs() < 0.06 && (at[1] - 4.).abs() < 0.06, "{at:?}");
    r.seek(3.);
    let (samples, times) = play_all(&mut r);
    let at = heard(&samples, &times, 48_000);
    assert_eq!(at.len(), 1, "{at:?}");
    assert!((at[0] - 4.).abs() < 0.06, "after the seek: {at:?}");
}
