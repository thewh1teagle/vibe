//! Pause, on synthetic streams. Every sample carries the instant it was captured at, so the
//! files themselves say what went in: nothing captured during a pause, everything captured
//! outside one, each at its place on the recording clock, in every source alike.

use super::support::*;
use crate::recorder::engine::SourceSpec;
use crate::recorder::live::{Chunk, SessionWriter};
use crate::recorder::manifest::{Manifest, Role};
use crate::recorder::pause::{PauseClock, RESUME_GUARD_NS};
use crate::recorder::status::FinishPayload;
use crate::recorder::wav::{SampleFormat, WavFormat, HEADER_LEN};
use std::path::PathBuf;

/// `(pause, resume)`, as pressed.
type Presses = Vec<(u64, u64)>;

/// The instants in `[from, to)` that are not recorded, by plain reading of the presses.
fn is_cut(presses: &Presses, at_ns: u64) -> bool {
    presses
        .iter()
        .any(|(from, to)| (*from..to.saturating_add(RESUME_GUARD_NS)).contains(&at_ns))
}

#[test]
fn the_clock_stands_still_while_paused() {
    let mut clock = PauseClock::new(SEC);
    assert_eq!((clock.recorded(5 * SEC), clock.elapsed_ns(5 * SEC)), (5 * SEC, 4 * SEC));
    assert!(!clock.resume(5 * SEC), "nothing to resume");
    assert!(clock.pause(5 * SEC));
    assert!(!clock.pause(6 * SEC), "a second Pause is no second pause");
    assert_eq!(clock.paused_since(), Some(5 * SEC));
    assert_eq!(clock.recorded(3600 * SEC), 5 * SEC);
    assert!(clock.resume(3600 * SEC));
    assert!(!clock.resume(3601 * SEC));
    assert!(!clock.is_paused());
    assert_eq!(clock.recorded(3600 * SEC + RESUME_GUARD_NS), 5 * SEC);
    assert_eq!(clock.recorded(3602 * SEC + RESUME_GUARD_NS), 7 * SEC);
    // What was recorded before the pause still is where it was.
    assert_eq!(clock.recorded(4 * SEC), 4 * SEC);
}

#[test]
fn a_pause_pressed_before_the_last_resume_took_effect_goes_on() {
    let mut clock = PauseClock::new(0);
    clock.pause(SEC);
    clock.resume(2 * SEC);
    assert!(clock.pause(2 * SEC + RESUME_GUARD_NS / 2));
    assert_eq!(clock.paused_since(), Some(SEC));
    clock.resume(3 * SEC);
    assert_eq!(clock.recorded(4 * SEC + RESUME_GUARD_NS), 2 * SEC);
}

/// Random pauses, against a count of every single frame.
#[test]
fn buffers_are_cut_frame_by_frame_as_the_clock_says() {
    for seed in 1..=300u64 {
        let mut rng = Rng::new(seed);
        let format = WavFormat {
            sample_rate: [8_000, 11_025, 16_000][rng.below(3) as usize],
            channels: 1,
            sample_format: SampleFormat::I16,
        };
        let mut clock = PauseClock::new(0);
        let mut presses = Presses::new();
        let mut at = rng.below(100 * MS);
        for _ in 0..rng.below(8) {
            let to = at + rng.below(120 * MS);
            clock.pause(at);
            clock.resume(to);
            presses.push((at, to));
            at = to + rng.below(200 * MS);
        }
        // Consecutive buffers of random size, their start times running on without a gap.
        let mut position = 0u64;
        let mut recorded = 0u64;
        while format.ns_of(position) < 2 * SEC {
            let frames = 1 + rng.below(900);
            let start = format.ns_of(position);
            let kept = clock.kept(start, frames, &format);
            assert!(kept.windows(2).all(|pair| pair[0].end < pair[1].start), "{kept:?}");
            for frame in 0..frames {
                let captured = start + format.ns_of(frame);
                let is_kept = kept.iter().any(|range| range.contains(&frame));
                // Within a nanosecond of rounding of the cut itself.
                if is_cut(&presses, captured) == is_cut(&presses, captured + 1) {
                    assert_eq!(is_kept, !is_cut(&presses, captured), "seed {seed} at {captured}");
                }
                recorded += u64::from(is_kept);
            }
            position += frames;
        }
        let end = format.ns_of(position);
        // One frame of rounding per cut, in either direction, and it does not add up.
        assert!(
            format.ns_of(recorded).abs_diff(clock.recorded(end)) < 4 * format.ns_of(1),
            "seed {seed}: {} vs {}",
            format.ns_of(recorded),
            clock.recorded(end)
        );
        let mut last = 0;
        for at in (0..end).step_by(777_777) {
            let now = clock.recorded(at);
            assert!(now >= last && now <= at, "seed {seed}: the clock never runs back");
            last = now;
        }
    }
}

/// How a device delivers. Times in nanoseconds.
#[derive(Clone)]
struct Stream {
    spec: SourceSpec,
    chunk_ns: u64,
    /// From the capture of a buffer's last sample to its arrival.
    latency_ns: u64,
    /// The latency the device admits to, for the whole buffer; `None` if it says nothing.
    told_ns: Option<u64>,
    /// Arrivals are later than that by up to this much, at random.
    jitter_ns: u64,
    /// The device clock, against real time.
    drift_ppm: i64,
    /// Everything captured in a block of this length arrives together at its end.
    block_ns: Option<u64>,
    starts_ns: u64,
    /// `[from, to)`: nothing is delivered (a loopback with nothing playing).
    quiet: Vec<(u64, u64)>,
}

fn stream(role: Role, rate: u32, channels: u16) -> Stream {
    let name = role.label();
    Stream {
        spec: spec(role, name, rate, channels, SampleFormat::F32),
        chunk_ns: 10 * MS,
        latency_ns: 5 * MS,
        told_ns: Some(15 * MS),
        jitter_ns: MS,
        drift_ppm: 0,
        block_ns: None,
        starts_ns: 0,
        quiet: Vec::new(),
    }
}

/// A buffer on its way: when it arrives, whose it is, and its samples.
struct Delivery {
    at_ns: u64,
    source: usize,
    told_ns: Option<u64>,
    data: Vec<u8>,
}

/// The instant of capture as a sample: never silent, and exact to 0.1 ms over ten minutes.
fn stamp(captured_ns: u64) -> f32 {
    1.0 + captured_ns as f32 / SEC as f32
}

fn deliveries(source: usize, stream: &Stream, end_ns: u64, rng: &mut Rng) -> Vec<Delivery> {
    let format = stream.spec.format;
    let frames = format.frames_in(stream.chunk_ns);
    let real = |position: u64| {
        let nominal = format.ns_of(position) as i128;
        stream.starts_ns + (nominal + nominal * i128::from(stream.drift_ppm) / 1_000_000) as u64
    };
    let mut out: Vec<Delivery> = Vec::new();
    for index in 0.. {
        let (from, to) = (real(index * frames), real((index + 1) * frames));
        if from > end_ns {
            break;
        }
        if stream.quiet.iter().any(|(start, stop)| from >= *start && from < *stop) {
            continue;
        }
        let complete = stream.block_ns.map_or(to, |block| to.div_ceil(block) * block);
        let at_ns = complete + stream.latency_ns + rng.below(stream.jitter_ns.max(1));
        let at_ns = out.last().map_or(at_ns, |last| at_ns.max(last.at_ns));
        let data = (0..frames)
            .flat_map(|frame| {
                stamp(real(index * frames + frame))
                    .to_le_bytes()
                    .repeat(usize::from(format.channels))
            })
            .collect();
        out.push(Delivery {
            at_ns,
            source,
            told_ns: stream.told_ns,
            data,
        });
    }
    out
}

struct Take {
    world: World,
    dir: PathBuf,
    manifest: Manifest,
    presses: Presses,
    end_ns: u64,
    finish: FinishPayload,
}

fn deliver(writer: &mut SessionWriter, delivery: &Delivery, stop_ns: Option<u64>) {
    let chunk = Chunk {
        at_ns: delivery.at_ns,
        latency_ns: delivery.told_ns,
        data: &delivery.data,
        peak: 0.5,
    };
    match stop_ns {
        Some(stop_ns) => writer.push_chunk_after_stop(delivery.source, stop_ns, chunk),
        None => writer.push_chunk(delivery.source, chunk),
    };
}

/// Record the streams as the writer thread does, pressing Pause and Resume on the way. A last
/// resume after `end_ns` is never pressed: then Stop comes while paused.
fn take(streams: &[Stream], presses: &Presses, end_ns: u64, seed: u64) -> Take {
    let world = World::new();
    let mut rng = Rng::new(seed);
    let specs: Vec<SourceSpec> = streams.iter().map(|stream| stream.spec.clone()).collect();
    let mut queue: Vec<Delivery> = streams
        .iter()
        .enumerate()
        .flat_map(|(source, stream)| deliveries(source, stream, end_ns + 3 * SEC, &mut rng))
        .collect();
    queue.sort_by_key(|delivery| (delivery.at_ns, delivery.source));
    let mut queue = queue.into_iter().peekable();
    let mut pressed: Vec<(u64, bool)> = presses.iter().flat_map(|(from, to)| [(*from, true), (*to, false)]).collect();
    pressed.retain(|(at, _)| *at < end_ns);
    let mut pressed = pressed.into_iter().peekable();

    world.engine.reserve().unwrap();
    let (info, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    for tick in (1..).map(|n| n * 50 * MS).take_while(|tick| *tick <= end_ns) {
        // Presses and buffers in the order they really happen; the writer runs behind both.
        while let Some((at, paused)) = pressed.next_if(|(at, _)| *at <= tick) {
            while let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= at) {
                deliver(&mut writer, &delivery, None);
            }
            world.clock.set(at);
            world.engine.set_paused(paused);
        }
        while let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= tick) {
            deliver(&mut writer, &delivery, None);
        }
        world.clock.set(tick);
        writer.tick(tick);
    }
    while let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= end_ns) {
        deliver(&mut writer, &delivery, None);
    }
    world.clock.set(end_ns);
    assert!(world.engine.request_stop());
    while writer.awaits_tail(end_ns) {
        let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= end_ns + 2500 * MS) else {
            break;
        };
        deliver(&mut writer, &delivery, Some(end_ns));
    }
    world.engine.finish_live(writer, end_ns);
    let dir = root().join(&info.id);
    let events = world.log.take();
    Take {
        manifest: Manifest::load(&world.fs, &dir).unwrap(),
        finish: finishes(&events).first().map(|payload| (*payload).clone()).unwrap(),
        dir,
        world,
        presses: presses.clone(),
        end_ns,
    }
}

/// What a file is allowed to be off by. In milliseconds.
struct Tolerance {
    /// From one end of the recording to the other, against the recording clock.
    place: f64,
    /// Captured during a pause and recorded all the same, or captured outside and missing.
    edge: f64,
}

/// The recording clock in milliseconds, by plain reading of the presses.
struct Plain {
    /// What is cut, merged and in order: from, to, and how much was cut before.
    cuts: Vec<(f64, f64, f64)>,
}

impl Plain {
    fn new(presses: &Presses) -> Self {
        let guard = RESUME_GUARD_NS as f64 / 1e6;
        let mut cuts: Vec<(f64, f64, f64)> = Vec::new();
        for (from, to) in presses {
            let (from, to) = (*from as f64 / 1e6, *to as f64 / 1e6 + guard);
            match cuts.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                last => {
                    let before = last.map_or(0.0, |last| last.2 + last.1 - last.0);
                    cuts.push((from, to, before));
                }
            }
        }
        Self { cuts }
    }

    fn recorded(&self, at_ms: f64) -> f64 {
        match self.cuts.partition_point(|cut| cut.0 <= at_ms).checked_sub(1) {
            None => at_ms,
            Some(index) => {
                let (from, to, before) = self.cuts[index];
                at_ms - before - (at_ms.min(to) - from)
            }
        }
    }

    /// Whether a place in the file is inside `reach` of a join.
    fn near_seam(&self, place_ms: f64, reach: std::ops::Range<f64>) -> bool {
        let seam = |cut: &(f64, f64, f64)| cut.0 - cut.2;
        let passed = self.cuts.partition_point(|cut| seam(cut) + reach.start <= place_ms);
        passed > 0 && place_ms < seam(&self.cuts[passed - 1]) + reach.end
    }
}

impl Take {
    /// First channel of every frame of a source, over all its segments.
    fn samples(&self, source: usize) -> Vec<f32> {
        let source = &self.manifest.sources[source];
        let frame = source.format().bytes_per_frame() as usize;
        source
            .segments
            .iter()
            .flat_map(|name| {
                let bytes = self.world.fs.bytes(&self.dir.join(name));
                let data = &bytes[HEADER_LEN as usize..];
                data.chunks_exact(frame)
                    .map(|frame| f32::from_le_bytes(frame[..4].try_into().unwrap()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Check every frame of every source.
    fn check(&self, tolerance: &Tolerance) {
        let plain = Plain::new(&self.presses);
        for (index, source) in self.manifest.sources.iter().enumerate() {
            let label = source.prefix.as_str();
            let rate = f64::from(source.sample_rate);
            let offset_ms = source.first_sample_offset_ms.unwrap_or(0) as f64;
            let samples = self.samples(index);
            let seam_ms = 8.0 + 50.0;
            let mut smoothed = 0;
            let mut last_captured = 0.0f64;
            for (position, sample) in samples.iter().enumerate() {
                let place_ms = offset_ms + position as f64 * 1000.0 / rate;
                if *sample == 0.0 {
                    continue; // Silence the writer put in for a source that delivered nothing.
                }
                // The first milliseconds after a pause are blended, so they tell no time.
                if plain.near_seam(place_ms, -tolerance.place..seam_ms + tolerance.place) {
                    smoothed += 1;
                    continue;
                }
                let captured_ms = (f64::from(*sample) - 1.0) * 1000.0;
                assert!(captured_ms + 0.2 >= last_captured, "{label}: in order at {place_ms}");
                last_captured = captured_ms;
                let began = |press: &(u64, u64)| press.0 as f64 / 1e6 + tolerance.edge < captured_ms;
                if let Some(index) = self.presses.partition_point(began).checked_sub(1) {
                    let (from, to) = (self.presses[index].0 as f64 / 1e6, self.presses[index].1 as f64 / 1e6);
                    assert!(
                        captured_ms >= to - tolerance.edge,
                        "{label}: captured at {captured_ms} ms, in the pause from {from} to {to}"
                    );
                }
                let should_ms = plain.recorded(captured_ms);
                assert!(
                    (should_ms - place_ms).abs() <= tolerance.place,
                    "{label}: captured at {captured_ms} ms, belongs at {should_ms}, is at {place_ms}"
                );
            }
            assert!(
                samples.is_empty() || smoothed < samples.len() || self.presses.len() > 20,
                "{label}"
            );
            // Nothing is missing at the end either. Stop does not wait for less than 50 ms of a
            // buffering server (`SourceWriter::tail_owed`).
            let tail_ms = if source.gap_fill { 20.0 } else { 50.0 };
            let end_ms = offset_ms + samples.len() as f64 * 1000.0 / rate;
            let should_ms = plain.recorded(self.end_ns as f64 / 1e6);
            assert!(
                (end_ms - should_ms).abs() <= tolerance.place + tail_ms,
                "{label}: ends at {end_ms}, should end at {should_ms}"
            );
        }
    }
}

fn random_presses(rng: &mut Rng, count: u64, longest_ms: u64, apart_ms: u64) -> Presses {
    let mut at = 500 * MS + rng.below(SEC);
    (0..count)
        .map(|_| {
            let from = at;
            let to = from + 1 + rng.below(longest_ms * MS);
            at = to + 61 * MS + rng.below(apart_ms * MS);
            (from, to)
        })
        .collect()
}

const EXACT: Tolerance = Tolerance { place: 12.0, edge: 2.5 };

#[test]
fn random_pauses_keep_both_sources_in_step() {
    for seed in 1..=12 {
        let mut rng = Rng::new(seed);
        let presses = random_presses(&mut rng, 12, 4000, 4000);
        let end = presses.last().unwrap().1 + 3 * SEC;
        let streams = [stream(Role::Mic, 16_000, 1), stream(Role::System, 44_100, 2)];
        take(&streams, &presses, end, seed).check(&EXACT);
    }
}

/// Two hundred pauses with sloppy callbacks: the errors of the single seams do not add up.
#[test]
fn hundreds_of_pauses_do_not_drift_apart() {
    let mut rng = Rng::new(77);
    let presses = random_presses(&mut rng, 200, 400, 900);
    let end = presses.last().unwrap().1 + 3 * SEC;
    let mut sloppy = stream(Role::System, 8_000, 2);
    sloppy.jitter_ns = 6 * MS;
    let streams = [stream(Role::Mic, 8_000, 1), sloppy];
    take(&streams, &presses, end, 77).check(&Tolerance { place: 18.0, edge: 7.0 });
}

/// Pause and Resume hammered, faster than buffers arrive.
#[test]
fn a_burst_of_fast_presses_is_survived() {
    let mut presses = Presses::new();
    let mut at = 2 * SEC;
    for _ in 0..40 {
        presses.push((at, at + 3 * MS));
        at += 71 * MS;
    }
    let streams = [stream(Role::Mic, 16_000, 1), stream(Role::System, 48_000, 2)];
    let out = take(&streams, &presses, at + 5 * SEC, 3);
    out.check(&EXACT);
    // Presses closer together than the guard merge into one pause.
    let dense: Presses = (0..50)
        .map(|n| (2 * SEC + n * 4 * MS, 2 * SEC + n * 4 * MS + 2 * MS))
        .collect();
    take(&streams, &vec![(dense[0].0, dense[49].1)], 6 * SEC, 4).check(&EXACT);
    let merged = take(&streams, &dense, 6 * SEC, 4);
    let whole = merged.samples(0).len() as f64 / 16.0;
    assert!((whole - (6000.0 - 198.0 - 60.0)).abs() < 25.0, "{whole}");
}

/// Paused before the first buffer arrived, and for a source that only starts during the pause.
#[test]
fn a_pause_right_at_the_start() {
    let mut late = stream(Role::System, 48_000, 2);
    late.starts_ns = 1500 * MS;
    for from in [0, MS, 12 * MS, 40 * MS] {
        let presses = vec![(from, 3 * SEC)];
        let streams = [stream(Role::Mic, 16_000, 1), late.clone()];
        let out = take(&streams, &presses, 6 * SEC, 8);
        out.check(&EXACT);
        assert!(
            out.finish.duration_ms.abs_diff(2940 + from / MS) < 30,
            "{}",
            out.finish.duration_ms
        );
    }
}

/// Stop without Resume: what was said before the pause is there, and nothing else.
#[test]
fn stop_while_paused() {
    let streams = [stream(Role::Mic, 16_000, 1), stream(Role::System, 48_000, 2)];
    let out = take(&streams, &vec![(4 * SEC, u64::MAX / 2)], 60 * SEC, 9);
    out.check(&EXACT);
    assert!(out.finish.duration_ms.abs_diff(4000) < 25, "{}", out.finish.duration_ms);
}

/// Only one source, either of them, and a loopback that sends nothing while nothing plays.
#[test]
fn one_source_alone_and_a_silent_loopback() {
    let presses = vec![(3 * SEC, 6 * SEC), (8 * SEC, 9 * SEC), (15 * SEC, 30 * SEC)];
    let mut loopback = stream(Role::System, 48_000, 2);
    for alone in [stream(Role::Mic, 44_100, 1), loopback.clone()] {
        take(&[alone], &presses, 35 * SEC, 10).check(&EXACT);
    }
    // Silent into, through and out of pauses; each sound is where it belongs.
    for quiet in [
        vec![(2 * SEC, 7 * SEC)],
        vec![(4 * SEC, 12 * SEC)],
        vec![(2 * SEC, 33 * SEC)],
        vec![(5 * SEC, 5900 * MS), (20 * SEC, 31 * SEC)],
    ] {
        loopback.quiet = quiet;
        let out = take(&[stream(Role::Mic, 16_000, 1), loopback.clone()], &presses, 35 * SEC, 11);
        out.check(&EXACT);
    }
}

/// A PulseAudio server with its default latency hands over two seconds at a time and says
/// nothing useful about when they were captured. What was said just before the pause is in the
/// block that arrives during it, and what was said during it in the one that arrives after.
#[test]
fn a_server_that_buffers_two_seconds_leaks_nothing_and_loses_nothing() {
    let mut monitor = stream(Role::System, 48_000, 2);
    monitor.spec.fill_gaps = false;
    monitor.chunk_ns = 160 * MS;
    monitor.block_ns = Some(1920 * MS);
    monitor.told_ns = Some(0);
    // The microphone goes through the same server.
    let mut mic = stream(Role::Mic, 16_000, 1);
    mic.spec.fill_gaps = false;
    mic.told_ns = Some(0);
    let tight = Tolerance { place: 14.0, edge: 8.0 };
    for presses in [
        vec![(5 * SEC, 9 * SEC)],
        vec![(5 * SEC, 5300 * MS), (5900 * MS, 6100 * MS), (6200 * MS, 13 * SEC)],
        vec![(300 * MS, 900 * MS), (1100 * MS, 1400 * MS)],
        vec![(6500 * MS, u64::MAX / 2)],
    ] {
        take(&[mic.clone(), monitor.clone()], &presses, 20 * SEC, 12).check(&tight);
    }
    // PipeWire: a hundred milliseconds at a time.
    monitor.chunk_ns = 20 * MS;
    monitor.block_ns = Some(100 * MS);
    let mut rng = Rng::new(13);
    let presses = random_presses(&mut rng, 30, 700, 900);
    let end = presses.last().unwrap().1 + 2 * SEC;
    take(&[mic, monitor], &presses, end, 13).check(&tight);
}

/// A headset that is later than it says: what it heard last during the pause arrives after the
/// resume and looks new. The guard covers it.
#[test]
fn an_understated_latency_leaks_nothing() {
    let mut headset = stream(Role::Mic, 24_000, 1);
    headset.latency_ns = 50 * MS;
    headset.told_ns = None;
    let out = take(&[headset], &vec![(3 * SEC, 5 * SEC), (6 * SEC, 9 * SEC)], 12 * SEC, 14);
    for pair in out.samples(0).windows(2) {
        // Blended samples lie between the two stamps they join: they tell no time.
        if (pair[1] - pair[0] - 1.0 / 24_000.0).abs() > 1e-5 {
            continue;
        }
        let captured = (f64::from(pair[0]) - 1.0) * 1000.0;
        assert!(
            !(3000.5..4999.5).contains(&captured) && !(6000.5..8999.5).contains(&captured),
            "{captured}"
        );
    }
}

/// A timestamp that is plain wrong costs nothing but precision.
#[test]
fn a_broken_timestamp_is_not_believed() {
    let mut broken = stream(Role::Mic, 16_000, 1);
    broken.told_ns = Some(40 * 3600 * SEC);
    take(&[broken], &vec![(3 * SEC, 5 * SEC)], 8 * SEC, 15).check(&Tolerance { place: 12.0, edge: 7.0 });
}

/// Device clocks off by 300 ppm in opposite directions, and a long pause: the pause adds nothing
/// to the drift the recording would have had without it.
#[test]
fn a_long_pause_adds_no_drift() {
    let (mut slow, mut fast) = (stream(Role::Mic, 8_000, 1), stream(Role::System, 8_000, 1));
    slow.drift_ppm = 300;
    fast.drift_ppm = -300;
    let presses = vec![(10 * SEC, 400 * SEC), (410 * SEC, 420 * SEC)];
    // Forty recorded seconds of drift are 12 ms; four hundred would be 126.
    take(&[slow, fast], &presses, 450 * SEC, 16).check(&Tolerance { place: 22.0, edge: 3.0 });
}

/// The joins are smooth: no step between two samples is larger than the sound itself makes.
#[test]
fn a_seam_makes_no_click() {
    for format in [SampleFormat::I16, SampleFormat::F32] {
        let source = spec(Role::Mic, "Sine", 48_000, 2, format);
        let world = World::new();
        world.engine.reserve().unwrap();
        let (info, mut writer) = world.engine.begin(None, false, std::slice::from_ref(&source)).unwrap();
        let mut rng = Rng::new(21);
        let mut press_at = 700 * MS;
        let mut paused = false;
        let wave = |position: u64| (position as f32 * 2.0 * std::f32::consts::PI * 180.0 / 48_000.0).sin() * 0.5;
        for index in 0..3000u64 {
            let now = (index + 1) * 10 * MS;
            while press_at <= now {
                world.clock.set(press_at);
                paused = !paused;
                assert!(world.engine.set_paused(paused));
                press_at += 70 * MS + rng.below(400 * MS);
            }
            let data: Vec<u8> = (index * 480..(index + 1) * 480)
                .flat_map(|position| match format {
                    SampleFormat::I16 => ((wave(position) * 32767.0) as i16).to_le_bytes().repeat(2),
                    SampleFormat::F32 => wave(position).to_le_bytes().repeat(2),
                })
                .collect();
            writer.push(0, now, &data, 0.5);
            if index % 5 == 4 {
                writer.tick(now);
            }
        }
        world.clock.set(30 * SEC);
        world.engine.request_stop();
        world.engine.finish_live(writer, 30 * SEC);
        let bytes = world.fs.bytes(&root().join(&info.id).join("mic-0001.wav"));
        let samples: Vec<f32> = bytes[HEADER_LEN as usize..]
            .chunks_exact(source.format.bytes_per_frame() as usize)
            .map(|frame| match format {
                SampleFormat::I16 => f32::from(i16::from_le_bytes([frame[0], frame[1]])) / 32767.0,
                SampleFormat::F32 => f32::from_le_bytes(frame[..4].try_into().unwrap()),
            })
            .collect();
        assert!(samples.len() > 5 * 48_000);
        // The sine itself moves 0.012 a sample; a full swing over 8 ms adds 0.003.
        let step = samples.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
        assert!(step < 0.016, "{format:?}: a step of {step}");
        assert!(
            samples.iter().all(|sample| sample.abs() <= 0.5001),
            "{format:?}: a blend never overshoots"
        );
    }
}
