//! To16k (es_audio::capture): device audio of any rate and channel count → 16 kHz mono s16le blocks of 100 ms, with
//! the clock exact (the flush gives the samples the input made) and the signal kept (a tone stays at its frequency).

use es_audio::capture::To16k;

fn samples(blocks: &[Vec<u8>]) -> Vec<i16> {
    blocks.iter().flat_map(|b| b.chunks(2).map(|s| i16::from_le_bytes([s[0], s[1]]))).collect()
}

/// A sine of `hz` at `rate`, `seconds` long, in `channels` identical channels.
fn tone(hz: f64, rate: u32, seconds: f64, channels: usize) -> Vec<f32> {
    let n = (rate as f64 * seconds) as usize;
    (0..n).flat_map(|i| std::iter::repeat_n((0.5 * (2. * std::f64::consts::PI * hz * i as f64 / rate as f64).sin()) as f32, channels)).collect()
}

/// The frequency of a tone by its zero crossings (rising).
fn frequency(s: &[i16], rate: f64) -> f64 {
    let crossings = s.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    crossings as f64 * rate / s.len() as f64
}

fn convert(rate: u32, channels: u16, input: &[f32], piece: usize) -> (Vec<Vec<u8>>, Option<Vec<u8>>) {
    let mut c = To16k::new(rate, channels);
    let mut blocks = Vec::new();
    for part in input.chunks(piece * channels as usize) {
        blocks.extend(c.push(part));
    }
    (blocks, c.flush())
}

#[test]
fn sixteen_khz_mono_passes_through_in_100_ms_blocks() {
    let input = tone(440., 16_000, 1.05, 1);
    let (blocks, last) = convert(16_000, 1, &input, 333);
    assert_eq!(blocks.len(), 10);
    assert!(blocks.iter().all(|b| b.len() == 3200));
    assert_eq!(last.map(|b| b.len()), Some(1600), "the 50 ms left");
}

#[test]
fn any_rate_and_channels_give_the_samples_the_input_made() {
    for (rate, channels) in [(48_000, 2), (44_100, 1), (96_000, 2), (22_050, 1), (8_000, 1)] {
        let input = tone(440., rate, 2.37, channels as usize);
        let (blocks, last) = convert(rate, channels, &input, 512);
        assert!(blocks.iter().all(|b| b.len() == 3200), "{rate}");
        let total: usize = blocks.iter().map(Vec::len).sum::<usize>() + last.as_ref().map_or(0, Vec::len);
        assert_eq!(total / 2, (2.37 * 16_000f64).round() as usize, "{rate} Hz × {channels}: the clock follows the input");
    }
}

#[test]
fn a_tone_keeps_its_frequency_and_level() {
    for rate in [48_000, 44_100] {
        let input = tone(440., rate, 3., 2);
        let (blocks, last) = convert(rate, 2, &input, 480);
        let mut all = blocks;
        all.extend(last);
        let s = samples(&all);
        // Past the start (the resampler's settling), the tone at 440 Hz and about half scale.
        let body = &s[1600..s.len() - 1600];
        let hz = frequency(body, 16_000.);
        assert!((hz - 440.).abs() < 2., "{rate}: {hz} Hz");
        let peak = body.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((15_500..=17_300).contains(&peak), "{rate}: peak {peak}");
    }
}

#[test]
fn the_first_block_starts_with_the_first_input() {
    // Silence, then a click at 50 ms: it lands near sample 800 (the resampler's delay is skipped).
    let rate = 48_000;
    let mut input = vec![0f32; rate as usize / 2];
    for v in &mut input[2400..2410] {
        *v = 0.9;
    }
    let (blocks, last) = convert(rate, 1, &input, 1000);
    let mut all = blocks;
    all.extend(last);
    let s = samples(&all);
    let at = s.iter().position(|v| v.unsigned_abs() > 3000).unwrap();
    assert!((795..=806).contains(&at), "the click at {at}");
}

#[test]
fn a_flush_with_nothing_held_gives_nothing_and_capture_goes_on() {
    let mut c = To16k::new(48_000, 1);
    assert_eq!(c.flush(), None);
    let blocks = c.push(&tone(440., 48_000, 0.25, 1));
    assert!(!blocks.is_empty() && blocks.iter().all(|b| b.len() == 3200));
    let held = c.flush().map_or(0, |b| b.len());
    assert_eq!(blocks.len() * 3200 + held, 8000, "250 ms in all");
    let more = c.push(&tone(440., 48_000, 0.1, 1));
    let total = more.iter().map(Vec::len).sum::<usize>() + c.flush().map_or(0, |b| b.len());
    assert_eq!(total, 3200, "100 ms more after a pause");
}
