// G4 (audio), the parts that need no microphone: decode the server's playback formats (playback.m4a: AAC mono; the
// live asr.wav: 16 kHz s16), play them at 0.5–3x with the pitch kept (signalsmith-stretch), resample capture-rate audio
// to the 16 kHz the recorder uploads (rubato), and open the default output device playing silence for half a second.
// Capture itself (cpal input) is left out: starting it asks for microphone permission.
use std::fs::File;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

fn decode(path: &str) -> (Vec<f32>, u32) {
    let file = File::open(path).unwrap();
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
        .unwrap();
    let track = format.default_track(TrackType::Audio).unwrap();
    let params = track.codec_params.as_ref().unwrap().audio().unwrap().clone();
    let rate = params.sample_rate.unwrap();
    let channels = params.channels.as_ref().map(|c| c.count()).unwrap_or(1);
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).unwrap();
    let mut mono = Vec::new();
    let mut buf: Vec<f32> = Vec::new();
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        if let Ok(audio) = decoder.decode(&packet) {
            buf.resize(audio.samples_interleaved(), 0.);
            audio.copy_to_slice_interleaved(&mut buf);
            mono.extend(buf.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32));
        }
    }
    (mono, rate)
}

fn main() {
    let dir = std::env::var("AUDIO_DIR").expect("AUDIO_DIR");
    for name in ["playback.m4a", "asr.wav"] {
        let t = Instant::now();
        let (samples, rate) = decode(&format!("{dir}/{name}"));
        let secs = samples.len() as f64 / rate as f64;
        let took = t.elapsed().as_secs_f64();
        println!("decode {name}: {secs:.1} s of audio at {rate} Hz in {:.1} ms ({:.0}x realtime)", took * 1000., secs / took);
        if name != "playback.m4a" {
            continue;
        }
        // Playback speed with the pitch kept, in the 1024-sample blocks an output callback would ask for.
        for speed in [0.5f64, 1.0, 1.5, 2.0, 3.0] {
            let mut stretch = signalsmith_stretch::Stretch::preset_default(1, rate);
            let block_out = 1024usize;
            let block_in = (block_out as f64 * speed).round() as usize;
            let mut out = vec![0f32; block_out];
            let t = Instant::now();
            let mut produced = 0usize;
            for chunk in samples.chunks(block_in) {
                let n = ((chunk.len() as f64) / speed).round() as usize;
                stretch.process(chunk, &mut out[..n.min(block_out)]);
                produced += n;
            }
            let took = t.elapsed().as_secs_f64();
            let played = produced as f64 / rate as f64;
            println!(
                "stretch {speed}x: {secs:.1} s of lecture → {played:.1} s played, processed in {:.0} ms ({:.0}x faster than playback)",
                took * 1000.,
                played / took
            );
        }
    }
    // Pitch check: a 440 Hz tone played at 2x and 0.5x should still be 440 Hz (zero crossings / 2 per second).
    for speed in [2.0f64, 0.5] {
        let rate = 22_050u32;
        let tone: Vec<f32> = (0..rate as usize * 10).map(|i| (i as f32 * 440. * std::f32::consts::TAU / rate as f32).sin() * 0.5).collect();
        let mut stretch = signalsmith_stretch::Stretch::preset_default(1, rate);
        let mut played = Vec::new();
        for chunk in tone.chunks((1024. * speed) as usize) {
            let mut out = vec![0f32; (chunk.len() as f64 / speed).round() as usize];
            stretch.process(chunk, &mut out);
            played.extend(out);
        }
        let steady = &played[rate as usize..played.len() - rate as usize / 2];
        let crossings = steady.windows(2).filter(|w| (w[0] < 0.) != (w[1] < 0.)).count();
        println!("pitch at {speed}x: {:.1} Hz (440 expected)", crossings as f64 / 2. / (steady.len() as f64 / rate as f64));
    }
    // 48 kHz capture → 16 kHz upload chunks of 1 s, like the recorder.
    let rate_in = 48_000usize;
    let input: Vec<f32> = (0..rate_in * 60).map(|i| (i as f32 * 440. * std::f32::consts::TAU / rate_in as f32).sin() * 0.3).collect();
    let mut resampler = Fft::<f32>::new(rate_in, 16_000, rate_in, 1, FixedSync::Input).unwrap();
    let t = Instant::now();
    let mut out_frames = 0;
    for second in input.chunks(rate_in) {
        let adapter = InterleavedSlice::new(second, 1, second.len()).unwrap();
        let out = resampler.process(&adapter, None).unwrap();
        out_frames += out.take_data().len();
    }
    let took = t.elapsed().as_secs_f64();
    println!("resample 60 s 48 kHz → 16 kHz in 1 s chunks: {out_frames} frames in {:.1} ms ({:.0}x realtime)", took * 1000., 60. / took);
    // Output device: half a second of silence, so nothing is heard.
    let host = cpal::default_host();
    let device = host.default_output_device().expect("no output device");
    let config = device.default_output_config().unwrap();
    println!("output device: {} ({} Hz, {} ch, {:?})", device.description().map(|d| d.name().to_string()).unwrap_or_default(), config.sample_rate(), config.channels(), config.sample_format());
    let mut callbacks = 0usize;
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = counter.clone();
    let stream = device
        .build_output_stream(
            config.config(),
            move |data: &mut [f32], _| {
                data.fill(0.);
                c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            },
            |e| eprintln!("output error: {e}"),
            None,
        )
        .unwrap();
    stream.play().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    drop(stream);
    callbacks += counter.load(std::sync::atomic::Ordering::Relaxed);
    println!("output stream: {callbacks} callbacks in 0.5 s");
}
