//! The player on its silent output (es_audio::player::Output::Silent, what the UI tests play on): no device is
//! opened and nothing is heard, yet the playback moves in real time — the position follows the clock at the rate set,
//! a pause holds it, a seek moves it, and the end stops it.

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use es_audio::player::{Output, Player};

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

fn tone(rate: u32, seconds: f64) -> Vec<f32> {
    (0..(rate as f64 * seconds) as usize).map(|i| (0.3 * (2. * std::f64::consts::PI * 440. * i as f64 / rate as f64).sin()) as f32).collect()
}

/// How fast the position moves, in seconds per second of real time, over about `wait`. The real time is measured:
/// a busy CI machine sleeps longer than asked.
fn speed(player: &Player, wait: Duration) -> f64 {
    let (from, start) = (player.position(), Instant::now());
    sleep(wait);
    (player.position() - from) / start.elapsed().as_secs_f64()
}

#[test]
fn the_silent_output_plays_in_real_time_at_the_rate_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tone.wav");
    write_wav(&path, 16_000, &tone(16_000, 6.));
    let player = Player::open_with(&path, Output::Silent { rate: 48_000 }).unwrap();
    assert_eq!(player.device, "silent");
    assert!((player.duration().unwrap() - 6.).abs() < 0.01);
    assert!(!player.playing());
    assert_eq!(player.position(), 0.);

    // Paused: nothing moves.
    sleep(Duration::from_millis(200));
    assert_eq!(player.position(), 0.);

    // 1×: about as fast as the clock (the first samples wait for the renderer and the stretcher's latency).
    player.play();
    assert!(player.playing());
    sleep(Duration::from_millis(300));
    let speed_1 = speed(&player, Duration::from_millis(600));
    assert!((0.75..=1.25).contains(&speed_1), "1× moved {speed_1:.3} s a second");

    // 2×: twice as fast, once the ~150 ms rendered ahead at 1× has played.
    player.set_rate(2.);
    sleep(Duration::from_millis(300));
    let speed_2 = speed(&player, Duration::from_millis(600));
    assert!((1.58..=2.42).contains(&speed_2), "2× moved {speed_2:.3} s a second");

    // 0.5×: half as fast.
    player.set_rate(0.5);
    sleep(Duration::from_millis(300));
    let speed_half = speed(&player, Duration::from_millis(600));
    assert!((0.33..=0.67).contains(&speed_half), "0.5× moved {speed_half:.3} s a second");

    // A pause holds the position.
    player.pause();
    sleep(Duration::from_millis(50));
    let held = player.position();
    sleep(Duration::from_millis(250));
    assert_eq!(player.position(), held);
    assert!(!player.playing());

    // A seek moves it at once, and the playback goes on from there.
    player.set_rate(1.);
    player.seek(4.);
    assert_eq!(player.position(), 4.);
    let start = Instant::now();
    player.play();
    sleep(Duration::from_millis(500));
    let (at, after) = (player.position(), start.elapsed().as_secs_f64());
    assert!((4. + 0.4 * after..=4. + 1.2 * after).contains(&at), "{after:.3} s after a seek to 4 s: {at:.3}");

    // The end stops it.
    player.set_rate(3.);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !player.ended() && Instant::now() < deadline {
        sleep(Duration::from_millis(20));
    }
    assert!(player.ended(), "ended at {:.3}", player.position());
    sleep(Duration::from_millis(50));
    assert!(!player.playing());
    assert!(player.position() > 5.8, "ended at {:.3}", player.position());
    assert!(player.error().is_none());
}
