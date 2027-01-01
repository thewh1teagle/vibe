//! Pause, on synthetic streams. Every sample carries the instant it was captured at, so the
//! files themselves say what went in: nothing captured during a pause, everything captured
//! outside one, each at its place on the recording clock, in every source alike.

use super::pause_streams::*;
use super::support::*;
use crate::recorder::engine::SourceSpec;
use crate::recorder::live::SessionWriter;
use crate::recorder::manifest::Role;
use crate::recorder::pause::{PauseClock, RESUME_GUARD_NS};
use crate::recorder::wav::{SampleFormat, WavFormat, HEADER_LEN};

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
    take(&streams, &presses, end, 77).check(&Tolerance { place: 12.0, edge: 7.0 });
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

/// A callback that runs 90 ms late, or 1.5 s, hands over audio from before Resume after it. The
/// device says so, and it is believed.
#[test]
fn a_late_callback_leaks_nothing() {
    for late_ns in [90 * MS, 1500 * MS] {
        for every in [3, 7, 10] {
            let mut mic = stream(Role::Mic, 24_000, 1);
            mic.late = Some((every, late_ns));
            let presses = vec![(3 * SEC, 5 * SEC), (6 * SEC, 6500 * MS), (7 * SEC, 9 * SEC)];
            take(&[mic], &presses, 12 * SEC, 31).leaks_nothing(0, 2.5);
        }
    }
}

/// The server drops audio: its stream is then ahead of the count of frames, and everything after
/// looks older than it is. Wherever the pause is, before, in or after that delivery, nothing of
/// it is written, and what is far from both is still there.
#[test]
fn a_server_that_skips_leaks_nothing() {
    for (block_ns, chunk_ns) in [(1920 * MS, 160 * MS), (100 * MS, 20 * MS)] {
        for skip_ms in [60, 300, 1000, 3000] {
            for pause_ms in (9_000..16_000).step_by(350) {
                let mut monitor = stream(Role::System, 8_000, 1);
                monitor.spec.fill_gaps = false;
                monitor.told_ns = Some(0);
                monitor.chunk_ns = chunk_ns;
                monitor.block_ns = Some(block_ns);
                monitor.quiet = vec![(10 * SEC, (10_000 + skip_ms) * MS)];
                let presses = vec![(pause_ms * MS, (pause_ms + 1500) * MS)];
                let out = take(&[monitor], &presses, 30 * SEC, pause_ms);
                // 20 ms is what the two estimates may differ by.
                out.leaks_nothing(0, 28.0);
                assert!(out.holds_ms(0, 1000.0, 6000.0) > 4990.0);
                assert!(out.holds_ms(0, 25_000.0, 29_000.0) > 3990.0);
            }
        }
    }
}

/// The same from a server that delivers every ten milliseconds without a break. Once the skip is
/// a few seconds old it is no longer in doubt: a pause long after it loses nothing.
#[test]
fn a_skip_long_ago_costs_nothing() {
    for (block_ns, chunk_ns) in [(None, 10 * MS), (Some(100 * MS), 20 * MS), (Some(1920 * MS), 160 * MS)] {
        for skip_ms in [60, 1000, 3000] {
            let mut mic = stream(Role::Mic, 8_000, 1);
            mic.spec.fill_gaps = false;
            mic.told_ns = Some(0);
            mic.chunk_ns = chunk_ns;
            mic.block_ns = block_ns;
            mic.quiet = vec![(5 * SEC, (5_000 + skip_ms) * MS)];
            let presses = vec![(20 * SEC, 22 * SEC), (25 * SEC, 26 * SEC)];
            let out = take(&[mic], &presses, 32 * SEC, skip_ms);
            out.leaks_nothing(0, 28.0);
            for (from, to) in [(15_000.0, 19_990.0), (22_090.0, 24_990.0), (26_090.0, 31_900.0)] {
                let held = out.holds_ms(0, from, to);
                assert!(
                    held > to - from - 25.0,
                    "{block_ns:?}, skip {skip_ms}: {held} ms from {from} to {to}"
                );
            }
        }
    }
}

/// This program is too slow for a while: what a server had ready is read late, and then bit by
/// bit. It looks newer than it is until the backlog is gone.
#[test]
fn a_backlog_read_slowly_leaks_nothing() {
    for (chunk_ns, read_ns) in [(10 * MS, 2 * MS), (10 * MS, 8 * MS), (100 * MS, 30 * MS), (100 * MS, 70 * MS)] {
        for stall_ms in [200, 900, 1500] {
            for resume_ms in (9_800..13_000).step_by(170) {
                let mut mic = stream(Role::Mic, 8_000, 1);
                mic.spec.fill_gaps = false;
                mic.told_ns = Some(0);
                mic.chunk_ns = chunk_ns;
                mic.backlog = Some((10 * SEC, stall_ms * MS, read_ns));
                let presses = vec![(8 * SEC, resume_ms * MS)];
                take(&[mic], &presses, 20 * SEC, resume_ms).leaks_nothing(0, 28.0);
            }
        }
    }
}

/// Stop while paused, on a sound card whose clock runs slow: the file is short of the recording
/// clock, which looks like audio that is still to come. Nothing is: Stop must not wait for it.
#[test]
fn stop_while_paused_waits_for_nothing_that_cannot_come() {
    let monitor = SourceSpec {
        fill_gaps: false,
        ..spec(Role::System, "Slow", 8_000, 1, SampleFormat::F32)
    };
    let world = World::new();
    world.engine.reserve().unwrap();
    let (_, mut writer) = world.engine.begin(None, false, std::slice::from_ref(&monitor)).unwrap();
    let chunk = tone(&monitor.format, 800);
    // A buffer of 100 ms every 100.2 ms: after ten minutes the file is 1.2 s short.
    let step = 100_200_000;
    let push = |writer: &mut SessionWriter, n: u64| {
        world.clock.set(n * step);
        writer.push(0, n * step, &chunk, 0.2);
        writer.tick(n * step + 30 * MS);
    };
    (1..=6000).for_each(|n| push(&mut writer, n));
    assert!(
        writer.awaits_tail(6000 * step + 60 * MS),
        "not paused: a block may be on its way"
    );
    world.clock.set(6000 * step + 50 * MS);
    assert!(world.engine.set_paused(true));
    assert!(
        writer.awaits_tail(6000 * step + 60 * MS),
        "just paused: what was said before it is on its way"
    );
    (6001..=6002).for_each(|n| push(&mut writer, n));
    assert!(!writer.awaits_tail(6002 * step + 60 * MS), "it has arrived");

    // A server that went quiet: nothing proves that everything arrived, but it had its time.
    let quiet = World::new();
    quiet.engine.reserve().unwrap();
    let (_, mut writer) = quiet.engine.begin(None, false, std::slice::from_ref(&monitor)).unwrap();
    writer.push(0, 2 * SEC, &tone(&monitor.format, 16_000), 0.2);
    quiet.clock.set(3 * SEC);
    quiet.engine.set_paused(true);
    assert!(writer.awaits_tail(4 * SEC));
    assert!(!writer.awaits_tail(8 * SEC));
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
