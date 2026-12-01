//! Simulated sources on a fake clock. Each schedule is modelled on something a real device
//! does; none needs audio hardware. Asserted every time: nothing a source delivered is lost or
//! duplicated, the only thing added is silence under the fill rule, and offset + length of every
//! source tracks the wall clock.

use super::support::*;
use crate::recorder::engine::SourceSpec;
use crate::recorder::live::SourceFailure;
use crate::recorder::manifest::{Manifest, ManifestSource, Role, SessionState};
use crate::recorder::status::{Event, FinishPayload, WarningKind};
use crate::recorder::wav::{self, SampleFormat};
use std::path::PathBuf;

/// One delivery: `frames` frames arriving at `at_ns`.
type Schedule = Vec<(u64, u64)>;

/// Regular callbacks: a chunk every `chunk_ms`, from `from_ns` to `to_ns`. `stretch_ppm` slows
/// (positive) or speeds up (negative) the device clock against the wall clock.
fn steady(rate: u32, chunk_ms: u64, from_ns: u64, to_ns: u64, stretch_ppm: i64) -> Schedule {
    let frames = u64::from(rate) * chunk_ms / 1000;
    let period = (chunk_ms * MS) as i64;
    let period = (period + period * stretch_ppm / 1_000_000) as u64;
    let mut schedule = Vec::new();
    let mut at = from_ns + period;
    while at <= to_ns {
        schedule.push((at, frames));
        at += period;
    }
    schedule
}

struct Sim {
    world: World,
    specs: Vec<SourceSpec>,
    schedules: Vec<Schedule>,
    /// `(at_ns, source)`: the device goes away.
    lost: Vec<(u64, usize)>,
    /// `[from_ns, to_ns)`: the whole process is frozen, so no tick runs either.
    frozen: Option<(u64, u64)>,
    end_ns: u64,
}

struct Outcome {
    world: World,
    manifest: Manifest,
    dir: PathBuf,
    delivered: Vec<u64>,
    events: Vec<Event>,
}

impl Sim {
    fn new(specs: Vec<SourceSpec>, schedules: Vec<Schedule>, end_ns: u64) -> Self {
        Self {
            world: World::new(),
            specs,
            schedules,
            lost: Vec::new(),
            frozen: None,
            end_ns,
        }
    }

    fn run(self) -> Outcome {
        const TICK: u64 = 50 * MS;
        let Sim {
            world,
            specs,
            schedules,
            lost,
            frozen,
            end_ns,
        } = self;
        world.engine.reserve().unwrap();
        let (info, mut writer) = world.engine.begin(None, false, &specs).unwrap();
        let dir = root().join(&info.id);
        let buffers: Vec<Vec<u8>> = specs
            .iter()
            .zip(&schedules)
            .map(|(spec, schedule)| tone(&spec.format, schedule.iter().map(|(_, frames)| *frames).max().unwrap_or(0)))
            .collect();
        let mut delivered = vec![0u64; specs.len()];
        let mut next = vec![0usize; specs.len()];
        let mut events = Vec::new();
        let mut warn = |warnings: Vec<crate::recorder::status::Warning>| {
            events.extend(warnings.into_iter().map(|warning| Event::Warning {
                session_id: info.id.clone(),
                warning,
            }));
        };
        let mut tick = TICK;
        while tick <= end_ns {
            // Everything that arrived up to this tick, in time order across sources.
            loop {
                let due = (0..specs.len())
                    .filter(|&source| next[source] < schedules[source].len())
                    .min_by_key(|&source| schedules[source][next[source]].0)
                    .filter(|&source| schedules[source][next[source]].0 <= tick);
                let Some(source) = due else { break };
                let (at_ns, frames) = schedules[source][next[source]];
                next[source] += 1;
                let bytes = (frames * specs[source].format.bytes_per_frame()) as usize;
                delivered[source] += frames;
                warn(writer.push(source, at_ns, &buffers[source][..bytes], 0.25));
            }
            for (lost_at, source) in &lost {
                if *lost_at <= tick && *lost_at > tick - TICK {
                    warn(writer.source_error(*source, SourceFailure::DeviceLost, "the device was disconnected"));
                }
            }
            if !frozen.is_some_and(|(from, to)| tick >= from && tick < to) {
                world.clock.set(tick);
                warn(writer.tick(tick));
            }
            tick += TICK;
        }
        world.clock.set(end_ns);
        assert!(world.engine.request_stop());
        world.engine.finish_live(writer, end_ns);
        events.extend(world.log.take());
        let manifest = Manifest::load(&world.fs, &dir).unwrap();
        Outcome {
            world,
            manifest,
            dir,
            delivered,
            events,
        }
    }
}

impl Outcome {
    fn source(&self, index: usize) -> &ManifestSource {
        &self.manifest.sources[index]
    }

    fn frames(&self, index: usize) -> u64 {
        self.source(index).frames.unwrap()
    }

    fn filled(&self, index: usize) -> u64 {
        self.source(index).filled_frames.unwrap()
    }

    /// Where the source's audio ends on the session clock.
    fn end_ms(&self, index: usize) -> u64 {
        let source = self.source(index);
        source.first_sample_offset_ms.unwrap_or(0) + source.format().ms_of(self.frames(index))
    }

    fn finish(&self) -> &FinishPayload {
        let found = finishes(&self.events);
        assert_eq!(found.len(), 1, "exactly one record_finish: {:?}", self.events);
        found[0]
    }

    fn warnings(&self) -> Vec<(Option<Role>, WarningKind)> {
        self.events
            .iter()
            .filter_map(|event| match event {
                Event::Warning { warning, .. } => Some((warning.role, warning.kind)),
                _ => None,
            })
            .collect()
    }

    /// The universal checks: valid files, nothing lost, nothing but silence added.
    fn check(&self) {
        assert_eq!(self.manifest.state, SessionState::Mixed);
        for (index, source) in self.manifest.sources.iter().enumerate() {
            let format = source.format();
            let mut on_disk = 0;
            for name in &source.segments {
                let path = self.dir.join(name);
                let info = wav::inspect(&self.world.fs, &path).unwrap();
                assert_eq!(info.sample_rate, format.sample_rate);
                // The header says exactly what the file holds.
                let len = crate::recorder::io::Fs::len(&self.world.fs, &path).unwrap();
                assert_eq!(wav::HEADER_LEN + info.frames * format.bytes_per_frame(), len, "{name}");
                on_disk += info.frames;
            }
            assert_eq!(
                on_disk,
                self.frames(index),
                "source {index}: the manifest and the files agree"
            );
            assert_eq!(
                self.frames(index) - self.filled(index),
                self.delivered[index],
                "source {index}: every delivered frame is on disk exactly once"
            );
        }
    }

    /// The frame at which non-silent audio first appears at or after `from_frame`.
    fn first_sound_from(&self, index: usize, from_frame: u64) -> u64 {
        let source = self.source(index);
        let format = source.format();
        let frame = format.bytes_per_frame() as usize;
        let mut base = 0u64;
        for name in &source.segments {
            let bytes = self.world.fs.bytes(&self.dir.join(name));
            let data = &bytes[wav::HEADER_LEN as usize..];
            for (position, chunk) in data.chunks_exact(frame).enumerate() {
                let at = base + position as u64;
                if at >= from_frame && chunk.iter().any(|byte| *byte != 0) {
                    return at;
                }
            }
            base += (data.len() / frame) as u64;
        }
        panic!("no sound after frame {from_frame}");
    }
}

fn near(actual: u64, expected: u64, tolerance: u64, what: &str) {
    assert!(
        actual.abs_diff(expected) <= tolerance,
        "{what}: {actual} vs {expected} (±{tolerance})"
    );
}

#[test]
fn a_steady_minute_is_written_as_delivered() {
    let end = 60 * SEC;
    let out = Sim::new(
        vec![mic(), system()],
        vec![steady(48_000, 10, 0, end, 0), steady(48_000, 10, 20 * MS, end, 0)],
        end,
    )
    .run();
    out.check();
    assert_eq!((out.filled(0), out.filled(1)), (0, 0));
    assert_eq!(out.frames(0), 60 * 48_000);
    near(out.end_ms(0), 60_000, 15, "mic end");
    near(out.end_ms(1), 60_000, 15, "system end");
    assert_eq!(out.source(1).first_sample_offset_ms, Some(20));
    assert!(out
        .source(0)
        .first_sample_at
        .as_deref()
        .unwrap()
        .starts_with("2026-12-01T14:32:00"));
    assert!(out.warnings().is_empty());
    let finish = out.finish();
    near(finish.duration_ms, 60_000, 20, "mixed length");
    assert!(finish.sources.iter().all(|source| source.had_signal));
    assert_eq!(finish.name, "2026-12-01 14-32-00.wav");
}

/// Windows WASAPI loopback: packets only while something plays. Five seconds of sound, three
/// minutes of nothing, ten more seconds of sound.
#[test]
fn a_loopback_that_goes_silent_for_minutes_stays_aligned() {
    let end = 195 * SEC;
    let mut loopback = steady(48_000, 10, 0, 5 * SEC, 0);
    loopback.extend(steady(48_000, 10, 185 * SEC, end, 0));
    let out = Sim::new(vec![mic(), system()], vec![steady(48_000, 10, 0, end, 0), loopback], end).run();
    out.check();
    assert_eq!(out.filled(0), 0);
    near(out.filled(1), 180 * 48_000, 480, "three minutes of silence inserted");
    near(out.end_ms(0), 195_000, 15, "mic end");
    near(out.end_ms(1), 195_000, 15, "system end");
    // The sound that resumed at 185 s is at 185 s in the file, to the millisecond.
    let resumed = out.first_sound_from(1, 6 * 48_000);
    near(resumed, 185 * 48_000, 48, "position of the resumed audio");
    near(out.finish().duration_ms, 195_000, 20, "mixed length");
}

/// The silence is written as it happens, not all at Stop: a crash during it loses nothing.
#[test]
fn silence_is_filled_while_it_lasts() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let (_, mut writer) = world.engine.begin(None, false, &[system()]).unwrap();
    let chunk = tone(&system().format, 480);
    for at in (10..=2000).step_by(10) {
        writer.push(0, at * MS, &chunk, 0.2);
    }
    for tick in (2050..=62_000).step_by(50) {
        writer.tick(tick * MS);
    }
    // A minute into the silence the file is at most the idle margin (and a tick) behind.
    near(
        writer.frames(0),
        62 * 48_000,
        48_000 * 6 / 10,
        "frames on disk during silence",
    );
}

#[test]
fn mismatched_rates_end_together() {
    let end = 90 * SEC;
    let usb_mic = spec(Role::Mic, "USB Microphone", 44_100, 1, SampleFormat::F32);
    let out = Sim::new(
        vec![usb_mic, system()],
        vec![steady(44_100, 10, 0, end, 0), steady(48_000, 10, 0, end, 0)],
        end,
    )
    .run();
    out.check();
    assert_eq!(out.frames(0), 90 * 44_100);
    assert_eq!(out.frames(1), 90 * 48_000);
    near(out.end_ms(0), out.end_ms(1), 15, "sources end together");
    near(out.finish().duration_ms, 90_000, 20, "mixed length");
}

/// Some drivers hand over half a second at a time, as fifty buffers in the same instant.
#[test]
fn bursty_callbacks_add_no_silence() {
    let end = 30 * SEC;
    let mut bursts = Vec::new();
    for burst in 1..=60u64 {
        bursts.extend(std::iter::repeat_n((burst * 500 * MS, 480), 50));
    }
    let out = Sim::new(vec![mic()], vec![bursts], end).run();
    out.check();
    assert_eq!(out.filled(0), 0);
    assert_eq!(out.frames(0), 30 * 48_000);
    near(out.end_ms(0), 30_000, 15, "end");
}

/// A device clock 500 ppm off the wall clock for an hour: 1.8 s of drift, and not one sample
/// of silence cut into continuous speech.
#[test]
fn slow_drift_never_inserts_silence() {
    let end = 3600 * SEC;
    let mut sim = Sim::new(
        vec![mic(), spec(Role::System, "Fast Speakers", 48_000, 2, SampleFormat::F32)],
        vec![steady(48_000, 20, 0, end, 500), steady(48_000, 20, 0, end, -500)],
        end,
    );
    sim.world = World::on(MemFs::sparse(4096));
    let out = sim.run();
    out.check();
    assert_eq!((out.filled(0), out.filled(1)), (0, 0));
    near(out.end_ms(0), 3_600_000 - 1_800, 30, "slow device");
    near(out.end_ms(1), 3_600_000 + 1_800, 30, "fast device");
    // Within the mix's own tolerance: the file is delivered, not rejected.
    near(out.finish().duration_ms, 3_601_800, 30, "mixed length");
}

/// Callbacks up to 150 ms late, each followed by the buffers that queued up behind it.
#[test]
fn a_jittery_callback_adds_no_silence() {
    let end = 120 * SEC;
    let mut rng = Rng::new(7);
    let mut schedule = Vec::new();
    let mut at = 0;
    while at + 200 * MS < end {
        let late_by = 1 + rng.below(15);
        // `late_by` buffers arrive together, `late_by * 10` ms after the previous one.
        at += late_by * 10 * MS;
        schedule.extend(std::iter::repeat_n((at + rng.below(4) * MS, 480), late_by as usize));
    }
    let out = Sim::new(vec![mic()], vec![schedule], end).run();
    out.check();
    assert_eq!(out.filled(0), 0, "jitter is not a gap");
}

/// The process is frozen for two seconds (swap, a debugger, App Nap) and the sound server kept
/// buffering: the backlog arrives in one burst and must not be mistaken for a gap.
#[test]
fn a_backlog_after_a_stall_is_not_a_gap() {
    let end = 20 * SEC;
    let mut schedule = steady(48_000, 10, 0, 8 * SEC, 0);
    schedule.extend(std::iter::repeat_n((10 * SEC, 480), 200));
    schedule.extend(steady(48_000, 10, 10 * SEC, end, 0));
    let mut sim = Sim::new(vec![mic()], vec![schedule], end);
    sim.frozen = Some((8 * SEC, 10 * SEC));
    let out = sim.run();
    out.check();
    assert_eq!(out.filled(0), 0);
    assert_eq!(out.frames(0), 20 * 48_000);
}

/// The same two seconds without a backlog (the device really delivered nothing): silence goes
/// in, and what follows is where the wall clock says it is.
#[test]
fn a_real_dropout_is_filled() {
    let end = 20 * SEC;
    let mut schedule = steady(48_000, 10, 0, 8 * SEC, 0);
    schedule.extend(steady(48_000, 10, 10 * SEC, end, 0));
    let mut sim = Sim::new(vec![mic()], vec![schedule.clone()], end);
    sim.frozen = Some((8 * SEC, 10 * SEC));
    let frozen = sim.run();
    frozen.check();
    near(frozen.filled(0), 2 * 48_000, 480, "silence for the dropout");
    near(
        frozen.first_sound_from(0, 8 * 48_000 + 480),
        10 * 48_000,
        48,
        "audio after the dropout",
    );

    // With the writer thread awake the whole time, the result is the same.
    let awake = Sim::new(vec![mic()], vec![schedule], end).run();
    awake.check();
    near(awake.filled(0), 2 * 48_000, 480, "silence for the dropout");
    near(
        awake.first_sound_from(0, 8 * 48_000 + 480),
        10 * 48_000,
        48,
        "audio after the dropout",
    );
    near(awake.end_ms(0), 20_000, 15, "end");
}

/// The documented limit of the rule: a server that stalls for seconds while the writer keeps
/// ticking, then delivers its backlog. The idle fill has already run, so the file ends up
/// longer than the wall clock by less than the stall. Nothing delivered is lost.
#[test]
fn a_backlog_after_an_idle_fill_only_lengthens() {
    let end = 20 * SEC;
    let mut schedule = steady(48_000, 10, 0, 8 * SEC, 0);
    schedule.extend(std::iter::repeat_n((12 * SEC, 480), 400));
    schedule.extend(steady(48_000, 10, 12 * SEC, end, 0));
    let out = Sim::new(vec![mic()], vec![schedule], end).run();
    out.check();
    assert!(out.filled(0) > 0 && out.filled(0) < 4 * 48_000, "{}", out.filled(0));
    assert!(out.end_ms(0) >= 20_000);
}

/// A gap below the threshold is left alone, whatever the wall clock says.
#[test]
fn a_short_gap_is_left_alone() {
    let end = 10 * SEC;
    let mut schedule = steady(48_000, 10, 0, 4 * SEC, 0);
    schedule.extend(steady(48_000, 10, 4 * SEC + 300 * MS, end, 0));
    let out = Sim::new(vec![mic()], vec![schedule], end).run();
    out.check();
    assert_eq!(out.filled(0), 0);
    near(out.end_ms(0), 10_000 - 300, 15, "300 ms short, uncorrected");
}

#[test]
fn a_source_that_starts_late_is_offset_not_padded() {
    let end = 30 * SEC;
    let out = Sim::new(
        vec![mic(), system()],
        vec![steady(48_000, 10, 0, end, 0), steady(48_000, 10, 12 * SEC, end, 0)],
        end,
    )
    .run();
    out.check();
    assert_eq!(out.source(1).first_sample_offset_ms, Some(12_000));
    assert_eq!(out.filled(1), 0);
    near(out.end_ms(1), 30_000, 15, "system end");
    near(out.finish().duration_ms, 30_000, 20, "mixed length");
}

#[test]
fn a_source_that_never_delivers_is_reported_not_mixed() {
    let end = 20 * SEC;
    let out = Sim::new(vec![mic(), system()], vec![steady(48_000, 10, 0, end, 0), Vec::new()], end).run();
    out.check();
    assert_eq!(out.frames(1), 0);
    let finish = out.finish();
    assert_eq!(finish.sources[1].duration_ms, 0);
    assert!(!finish.sources[1].had_signal);
    assert!(finish.sources[0].had_signal);
    // System audio that stays silent is normal: no warning during the recording.
    assert!(out.warnings().is_empty());
    assert_eq!(out.world.mixer.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// The headset is unplugged half way. Its half stays; the other source records to the end.
#[test]
fn a_device_lost_mid_way_keeps_its_audio_and_the_other_source() {
    let end = 60 * SEC;
    let mut sim = Sim::new(
        vec![mic(), system()],
        vec![steady(48_000, 10, 0, 30 * SEC, 0), steady(48_000, 10, 0, end, 0)],
        end,
    );
    sim.lost = vec![(30 * SEC + 10 * MS, 0)];
    let out = sim.run();
    out.check();
    assert_eq!(out.frames(0), 30 * 48_000, "no silence is appended to a lost device");
    assert!(out.source(0).failed.is_some());
    near(out.end_ms(1), 60_000, 15, "the other source went on");
    assert_eq!(out.warnings(), [(Some(Role::Mic), WarningKind::DeviceLost)]);
    near(out.finish().duration_ms, 60_000, 20, "mixed length");
}

/// Three hours and ten minutes of 48 kHz stereo float next to a 96 kHz source: more than 4 GiB
/// per source in total, which a single WAV cannot hold, in segments that each can.
#[test]
fn three_hours_roll_into_segments_past_4_gib() {
    let end = 190 * 60 * SEC;
    let hi_res = spec(Role::Mic, "Interface", 96_000, 2, SampleFormat::F32);
    let mut sim = Sim::new(
        vec![hi_res, system()],
        vec![steady(96_000, 20, 0, end, 0), steady(48_000, 20, 0, end, 0)],
        end,
    );
    sim.world = World::on(MemFs::sparse(4096));
    let out = sim.run();
    out.check();
    assert_eq!((out.filled(0), out.filled(1)), (0, 0));
    assert_eq!(out.frames(0), 190 * 60 * 96_000);
    assert_eq!(out.frames(1), 190 * 60 * 48_000);
    for (index, source) in out.manifest.sources.iter().enumerate() {
        let format = source.format();
        let mut total = 0u64;
        for name in &source.segments {
            let info = wav::inspect(&out.world.fs, &out.dir.join(name)).unwrap();
            let bytes = info.frames * format.bytes_per_frame();
            assert!(bytes <= 1 << 30, "{name} is {bytes} bytes");
            assert!(
                info.duration_ms() <= 30 * 60 * 1000 + 20,
                "{name} is {} ms",
                info.duration_ms()
            );
            total += bytes;
        }
        assert!(total > u64::from(u32::MAX), "source {index} holds {total} bytes");
    }
    // 96 kHz stereo float fills 1 GiB in 23 minutes, so that source rolls by size; the other by time.
    assert_eq!(out.source(0).segments.len(), 9);
    assert_eq!(out.source(1).segments.len(), 7);
    near(out.end_ms(0), 11_400_000, 25, "end");
    near(out.finish().duration_ms, 11_400_000, 50, "mixed length");
}
