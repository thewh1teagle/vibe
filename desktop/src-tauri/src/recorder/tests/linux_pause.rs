//! Pause against a real sound server. Ignored by default, like `linux_live`: it needs a
//! PulseAudio or PipeWire (pipewire-pulse) server whose default sink takes float samples, so that
//! they come back from its monitor exactly as they were played.
//!
//! ```sh
//! pactl load-module module-null-sink sink_name=vibe_test format=float32le rate=48000 channels=2
//! pactl set-default-sink vibe_test
//! cargo test -- --ignored recorder::tests::linux_pause --nocapture
//! ```
//!
//! What is played counts its own frames, so the file says which of them it holds. Twice this
//! program stops reading for a moment: then the server delivers late, or drops audio.

use super::support::{EventLog, FakeMixer};
use crate::recorder::capture::{self, Msg};
use crate::recorder::engine::Engine;
use crate::recorder::io::{Clock, RealClock, RealFs};
use crate::recorder::live::Chunk;
use crate::recorder::manifest::Manifest;
use crate::recorder::pause::RESUME_GUARD_NS;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::ThreadId;
use std::time::Duration;

const RATE: u32 = 48_000;
const PLAYED_S: u32 = 50;
/// A frame's number as a sample: every one below this is a float of its own.
const SCALE: f32 = 8_388_608.0;
/// In milliseconds from the first buffer.
const PRESSES: [(u64, u64); 7] = [
    (4_000, 6_000),
    (9_300, 9_600),
    (12_000, 12_040),
    (15_000, 18_000),
    (20_900, 23_000),
    (29_000, 32_000),
    (37_000, u64::MAX),
];
/// So soon after the last Pause that PulseAudio still holds what was played before it.
const STOP_MS: u64 = 37_300;
/// A new stream changes the server's own buffer, and the player skips once. Checked from here on.
const SETTLED_MS: u64 = 3_000;
/// When reading stops, and for how long: shortly before a pause, and across a Resume.
const STALLS: [(u64, u64); 2] = [(20_000, 700), (31_800, 600)];

/// Real time, but the stream's own thread can be made to oversleep when it asks for it.
struct SleepyClock {
    real: RealClock,
    awake: ThreadId,
    sleep_ms: AtomicU64,
}

impl Clock for SleepyClock {
    fn now_ns(&self) -> u64 {
        if std::thread::current().id() != self.awake {
            std::thread::sleep(Duration::from_millis(self.sleep_ms.swap(0, Ordering::SeqCst)));
        }
        self.real.now_ns()
    }

    fn wall(&self) -> chrono::DateTime<chrono::FixedOffset> {
        self.real.wall()
    }
}

fn write_counter(path: &Path) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for frame in 0..PLAYED_S * RATE {
        for _ in 0..2 {
            writer.write_sample(frame as f32 / SCALE).unwrap();
        }
    }
    writer.finalize().unwrap();
}

/// The numbers of the frames that came through as they were: blended ones and silence are `None`.
fn counted(samples: &[f32]) -> Vec<Option<u32>> {
    let number = |sample: f32| (sample > 0.0).then(|| f64::from(sample) * f64::from(SCALE));
    let follows = |a: f32, b: f32| number(a).zip(number(b)).is_some_and(|(a, b)| (b - a - 1.0).abs() < 0.01);
    (0..samples.len())
        .map(|index| {
            let before = index > 0 && follows(samples[index - 1], samples[index]);
            let after = index + 1 < samples.len() && follows(samples[index], samples[index + 1]);
            (before || after).then(|| number(samples[index]).unwrap().round() as u32)
        })
        .collect()
}

#[test]
#[ignore = "needs a PulseAudio or PipeWire server whose default sink takes float samples"]
fn a_pause_on_a_real_server_leaks_nothing_and_loses_nothing() {
    let root = std::env::temp_dir().join(format!("vibe-linux-pause-{}", crate::ffmpeg::random_string(12)));
    std::fs::create_dir_all(&root).unwrap();
    let wav = root.join("counter.wav");
    write_counter(&wav);

    let host = cpal::default_host();
    assert_eq!(host.id(), cpal::HostId::PulseAudio, "the sound server was not found");
    let devices = crate::cmd::audio::get_audio_devices()
        .map_err(crate::error::Error::into_report)
        .unwrap();
    let system = devices.iter().find(|device| !device.is_input && device.is_default).unwrap();
    let clock = Arc::new(SleepyClock {
        real: RealClock::new(),
        awake: std::thread::current().id(),
        sleep_ms: AtomicU64::new(0),
    });
    let (tx, rx) = mpsc::channel();
    let sink = capture::Sink {
        source: 0,
        tx,
        clock: clock.clone(),
    };
    let opened = capture::open(&host, system, &sink).unwrap();
    drop(sink);
    assert_eq!((opened.spec.format.sample_rate, opened.spec.format.channels), (RATE, 2));
    let fs = Arc::new(RealFs);
    let engine = Engine::new(
        fs.clone(),
        clock.clone(),
        Arc::new(FakeMixer::new(fs)),
        Arc::new(EventLog::default()),
        root.join("sessions"),
        "linux-pause".into(),
    );
    let mut player = std::process::Command::new("paplay").arg(&wav).spawn().unwrap();
    std::thread::sleep(Duration::from_secs(3));
    engine.reserve().unwrap();
    let (info, mut writer) = engine.begin(None, false, std::slice::from_ref(&opened.spec)).unwrap();
    opened.stream.play().unwrap();

    // What the session's writer thread does, with the presses in between.
    let mut raw: Vec<(u64, Vec<f32>)> = Vec::new();
    let mut began_ns = None;
    let mut presses: Vec<(u64, u64)> = Vec::new();
    let mut due: Vec<(u64, bool)> = PRESSES.iter().flat_map(|(from, to)| [(*from, true), (*to, false)]).collect();
    due.retain(|(at, _)| *at < STOP_MS);
    due.reverse();
    let mut stalls: Vec<(u64, u64)> = STALLS.iter().rev().copied().collect();
    let mut stop_ns = None;
    loop {
        if let Ok(Msg::Chunk {
            source,
            at_ns,
            latency_ns,
            data,
            peak,
        }) = rx.recv_timeout(Duration::from_millis(5))
        {
            began_ns.get_or_insert(at_ns);
            let left = data.chunks_exact(8).map(|f| f32::from_le_bytes(f[..4].try_into().unwrap()));
            raw.push((at_ns, left.collect()));
            let chunk = Chunk {
                at_ns,
                latency_ns,
                data: &data,
                peak,
            };
            match stop_ns.filter(|stop_ns| at_ns > *stop_ns) {
                Some(stop_ns) => writer.push_chunk_after_stop(source, stop_ns, chunk),
                None => writer.push_chunk(source, chunk),
            };
        }
        let now_ns = clock.now_ns();
        if let Some(stop_ns) = stop_ns {
            writer.settle(now_ns);
            if !writer.awaits_tail(stop_ns) || now_ns > stop_ns + 10_000_000_000 {
                println!("Stop while paused took {} ms", (now_ns - stop_ns) / 1_000_000);
                assert!(now_ns < stop_ns + 2_500_000_000, "Stop waited for what could not come");
                break;
            }
            continue;
        }
        writer.tick(now_ns);
        let Some(began_ns) = began_ns else {
            assert!(now_ns < 20_000_000_000, "nothing was delivered");
            continue;
        };
        let now_ms = (now_ns - began_ns) / 1_000_000;
        if let Some((_, paused)) = due.pop_if(|(at, _)| *at <= now_ms) {
            let pressed_ns = clock.now_ns();
            assert!(engine.set_paused(paused));
            if paused {
                presses.push((pressed_ns, u64::MAX / 2));
            } else {
                presses.last_mut().unwrap().1 = pressed_ns;
            }
        }
        if let Some((_, length_ms)) = stalls.pop_if(|(at, _)| *at <= now_ms) {
            clock.sleep_ms.store(length_ms, Ordering::SeqCst);
        }
        if now_ms >= STOP_MS {
            stop_ns = Some(now_ns);
        }
    }
    let (began_ns, stop_ns) = (began_ns.unwrap(), stop_ns.unwrap());
    opened.stream.stop();
    engine.park_live(writer, clock.now_ns());
    player.kill().ok();
    player.wait().ok();

    // From then on the player went on through everything: one number places every frame in time.
    let settled_ns = began_ns + SETTLED_MS * 1_000_000;
    let ns_of = |number: u32| i64::from(number) * 1_000_000_000 / i64::from(RATE);
    let mut heard = std::collections::HashSet::new();
    let mut origin = i64::MAX;
    let mut largest_gap_ms = 0;
    let mut previous = None;
    for (at_ns, samples) in &raw {
        for number in counted(samples).into_iter().flatten() {
            heard.insert(number);
            if *at_ns > settled_ns {
                origin = origin.min(*at_ns as i64 - ns_of(number + 1));
            }
            if let Some(previous) = previous.replace(number) {
                largest_gap_ms = largest_gap_ms.max((i64::from(number) - i64::from(previous)) * 1000 / i64::from(RATE));
            }
        }
    }
    let skipped = largest_gap_ms > 1;
    let sizes: std::collections::BTreeSet<usize> = raw.iter().map(|(_, samples)| samples.len()).collect();
    println!(
        "{} buffers of {sizes:?} frames; the server skipped {largest_gap_ms} ms at most",
        raw.len()
    );

    let dir = root.join("sessions").join(&info.id);
    let manifest = Manifest::load(&RealFs, &dir).unwrap();
    let source = &manifest.sources[0];
    let mut left = Vec::new();
    for name in &source.segments {
        let mut reader = hound::WavReader::open(dir.join(name)).unwrap();
        left.extend(reader.samples::<f32>().step_by(2).map(Result::unwrap));
    }
    let held: std::collections::HashSet<u32> = counted(&left).into_iter().flatten().collect();
    assert!(!heard.is_empty() && !held.is_empty(), "the counter came through");
    let captured = |number: u32| (origin + ns_of(number)) as u64;
    let count = |set: &std::collections::HashSet<u32>, from_ns: u64, to_ns: u64| {
        let inside = set.iter().filter(|number| (from_ns..to_ns).contains(&captured(**number)));
        inside.count() as u64 * 1000 / u64::from(RATE)
    };
    const EDGE_NS: u64 = 30_000_000;
    let mut recorded_from = settled_ns;
    for (index, (from, to)) in presses.iter().enumerate() {
        let (had, kept) = (count(&heard, recorded_from, *from), count(&held, recorded_from, *from));
        let leaked = count(&held, from + EDGE_NS, *to);
        println!("{index}: of {had} ms before the pause {kept} ms are there; of the pause, {leaked} ms");
        assert_eq!(leaked, 0, "pause {index} is in the file");
        // After a stall nothing tells for a while which of two times is right; then it is silence.
        let doubt_ms = if [5, 6].contains(&index) { 750 } else { 0 };
        assert!(
            kept + 60 + doubt_ms >= had,
            "before pause {index}, {} ms are missing",
            had - kept
        );
        recorded_from = to.saturating_add(RESUME_GUARD_NS);
    }
    let length_ms = left.len() as u64 * 1000 / u64::from(RATE);
    let paused_ns: u64 = presses
        .iter()
        .map(|(from, to)| (to + RESUME_GUARD_NS).min(stop_ns) - from)
        .sum();
    let wanted_ms = (stop_ns - began_ns - paused_ns) / 1_000_000;
    println!("the file is {length_ms} ms long, the timer said about {wanted_ms} ms; skipped: {skipped}");
    // The first buffer holds up to two seconds from before it arrived.
    assert!(length_ms + 200 + largest_gap_ms.max(0) as u64 >= wanted_ms && length_ms < wanted_ms + 2200);
    std::fs::remove_dir_all(&root).ok();
}
