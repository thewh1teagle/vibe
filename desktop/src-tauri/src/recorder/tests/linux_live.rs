//! Linux system audio against a real sound server (#1125). Ignored by default: it needs a
//! PulseAudio or PipeWire (pipewire-pulse) server whose default sink is playing a 440 Hz tone.
//!
//! ```sh
//! pactl load-module module-null-sink sink_name=vibe_test && pactl set-default-sink vibe_test
//! paplay --device=vibe_test tone.wav &
//! cargo test -- --ignored recorder::tests::linux_live --nocapture
//! ```
//!
//! It goes through the app's own code: the device list the UI gets, the open path `start_record`
//! uses, the real stream, the real writer on the real filesystem.

use super::support::{EventLog, FakeMixer};
use crate::recorder::capture::{self, Msg};
use crate::recorder::engine::Engine;
use crate::recorder::io::{Clock, RealClock, RealFs};
use crate::recorder::manifest::Manifest;
use crate::recorder::wav::SampleFormat;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

#[test]
#[ignore = "needs a PulseAudio or PipeWire server playing a 440 Hz tone into the default sink"]
fn system_audio_is_recorded_through_the_default_sinks_monitor() {
    let host = cpal::default_host();
    assert_eq!(host.id(), cpal::HostId::PulseAudio, "the sound server was not found");

    let devices = crate::cmd::audio::get_audio_devices()
        .map_err(crate::error::Error::into_report)
        .unwrap();
    for device in &devices {
        println!("{device:?}");
    }
    assert!(
        devices.iter().all(|device| !device.id.ends_with(".monitor")),
        "monitor sources are not offered, neither as microphones nor as system audio"
    );
    let system = devices
        .iter()
        .find(|device| !device.is_input && device.is_default)
        .expect("the default sink is offered as system audio");
    // Default first.
    assert_eq!(
        devices.iter().find(|device| !device.is_input).map(|device| &device.id),
        Some(&system.id)
    );

    let clock = Arc::new(RealClock::new());
    let (tx, rx) = mpsc::channel();
    let sink = capture::Sink {
        source: 0,
        tx,
        clock: clock.clone(),
    };
    let opened = capture::open(&host, system, &sink).unwrap();
    drop(sink);
    println!("opened {:?}", opened.spec);
    assert_eq!(opened.spec.format.sample_format, SampleFormat::F32);
    assert_eq!(opened.spec.device_name, system.name);
    assert!(opened.spec.device_id.ends_with(".monitor"), "{}", opened.spec.device_id);

    let root = std::env::temp_dir().join(format!("vibe-linux-live-{}", crate::ffmpeg::random_string(12)));
    let fs = Arc::new(RealFs);
    let engine = Engine::new(
        fs.clone(),
        clock.clone(),
        Arc::new(FakeMixer::new(fs)),
        Arc::new(EventLog::default()),
        root.clone(),
        "linux-live".into(),
    );
    engine.reserve().unwrap();
    let (info, mut writer) = engine.begin(None, false, std::slice::from_ref(&opened.spec)).unwrap();
    let stream = opened.stream;
    stream.play().unwrap();
    // Opening can take a couple of seconds on PulseAudio; the three seconds count from here.
    let opened_ns = clock.now_ns();
    println!("stream opened after {} ms", opened_ns / 1_000_000);
    let mut chunks = 0;
    let wanted_s: u64 = std::env::var("VIBE_LIVE_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let stop_ns = opened_ns + wanted_s * 1_000_000_000;
    let trace = std::env::var_os("VIBE_LIVE_TRACE").is_some();
    // What the session's writer thread does: record until Stop, then wait for what the server
    // still holds and keep only what was captured before the stop.
    loop {
        let now_ns = clock.now_ns();
        if now_ns >= stop_ns && (!writer.awaits_tail(stop_ns) || now_ns >= stop_ns + 2_500_000_000) {
            break;
        }
        if let Ok(Msg::Chunk {
            source,
            at_ns,
            data,
            peak,
            ..
        }) = rx.recv_timeout(Duration::from_millis(20))
        {
            chunks += 1;
            if trace {
                println!(
                    "  +{:>5} ms: {:>5} frames",
                    at_ns.saturating_sub(opened_ns) / 1_000_000,
                    data.len() / 8
                );
            }
            if at_ns > stop_ns {
                writer.push_after_stop(source, stop_ns, at_ns, &data, peak);
            } else {
                writer.push(source, at_ns, &data, peak);
            }
        }
        writer.tick(clock.now_ns());
    }
    println!(
        "stopped {} ms after the stop was asked for",
        (clock.now_ns() - stop_ns) / 1_000_000
    );
    stream.stop();
    engine.park_live(writer, clock.now_ns());

    let dir = root.join(&info.id);
    let manifest = Manifest::load(&RealFs, &dir).unwrap();
    let source = &manifest.sources[0];
    println!("{chunks} chunks; {source:?}");
    let mut left = Vec::new();
    for name in &source.segments {
        let mut reader = hound::WavReader::open(dir.join(name)).unwrap();
        let channels = usize::from(reader.spec().channels);
        let samples: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
        left.extend(samples.chunks(channels).map(|frame| frame[0]));
    }
    let rate = source.sample_rate as f32;
    let seconds = left.len() as f32 / rate;
    let peak = left.iter().fold(0.0f32, |peak, value| peak.max(value.abs()));
    // Zero crossings of the part that holds sound: good enough for a pure tone.
    let first = left
        .iter()
        .position(|value| value.abs() > 1.0e-3)
        .expect("the capture is not silent");
    let sounding = &left[first..];
    let crossings = sounding.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count() as f32;
    let frequency = crossings / (sounding.len() as f32 / rate);
    // A pure tone never moves faster than its slope: any bigger step is a hole in the audio.
    let steepest = 2.0 * std::f32::consts::PI * 440.0 / rate * peak * 1.5;
    let jumps = sounding
        .windows(2)
        .filter(|pair| (pair[1] - pair[0]).abs() > steepest)
        .count();
    println!("{seconds:.2} s, peak {peak:.3}, about {frequency:.0} Hz, {jumps} discontinuities");
    let wanted = wanted_s as f32;
    assert!(
        seconds > wanted - 0.3 && seconds < wanted + 1.0,
        "{seconds} s for {wanted} s of wall clock"
    );
    assert!(jumps <= 1, "{jumps} holes in three seconds of a continuous tone");
    assert!(peak > 0.05, "peak {peak}");
    assert!((frequency - 440.0).abs() < 20.0, "{frequency} Hz");
    assert_eq!(source.peak.map(|peak| peak > 0.05), Some(true), "the meter saw it too");
    std::fs::remove_dir_all(&root).ok();
}
