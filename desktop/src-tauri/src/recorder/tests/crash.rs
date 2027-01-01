//! Crash at every write. A short session is run once to count its filesystem operations, then
//! once per operation with the process "dying" at exactly that one (a torn write, or an
//! operation that never happened). After each death a new process must find valid WAV files
//! holding at least everything that had been written, and a readable manifest.

use super::support::*;
use crate::recorder::engine::SourceSpec;
use crate::recorder::manifest::{Manifest, MIXED_FILE};
use crate::recorder::status::Event;
use crate::recorder::writer::WriterConfig;
use std::io::Cursor;

fn specs() -> [SourceSpec; 2] {
    [mic(), system()]
}

/// Small limits, so a 1.5 s session rolls segments, patches headers and syncs many times.
fn config() -> WriterConfig {
    WriterConfig {
        segment_max_bytes: 48_000,
        header_every_ns: 200 * MS,
        sync_every_ns: 450 * MS,
        ..WriterConfig::default()
    }
}

#[derive(Default, Debug)]
struct Progress {
    id: Option<String>,
    /// Frames each source's writer had counted as written when the process died.
    frames: Vec<u64>,
    /// `record_finish` went out.
    finished: bool,
    /// `complete_recording` returned.
    saved: bool,
}

/// Record 1.5 s (the system source goes quiet for 0.6 s in the middle), stop, mix, save.
/// Returns as soon as the filesystem reports the process dead. `pauses` presses Pause and
/// Resume twice on the way, and stops while paused.
fn session(world: &World, pauses: bool) -> Progress {
    let mut progress = Progress::default();
    if world.engine.reserve().is_err() {
        return progress;
    }
    let specs = specs();
    let Ok((info, mut writer)) = world.engine.begin(Some("Crash test".into()), false, &specs) else {
        return progress;
    };
    progress.id = Some(info.id.clone());
    progress.frames = vec![0, 0];
    for step in 1..=150u64 {
        let now = world.clock.advance(10 * MS);
        if pauses && [20, 45, 90, 105, 130].contains(&step) {
            assert!(world.engine.set_paused(!matches!(step, 45 | 105)));
        }
        writer.push(0, now, &tone(&specs[0].format, 480), 0.2);
        if !(40..100).contains(&step) {
            writer.push(1, now, &tone(&specs[1].format, 480), 0.2);
        }
        if step % 5 == 0 {
            writer.tick(now);
        }
        if world.fs.crashed() {
            // The writer's count excludes the write that was torn.
            progress.frames = vec![writer.frames(0), writer.frames(1)];
            return progress;
        }
        progress.frames = vec![writer.frames(0), writer.frames(1)];
    }
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    if world.fs.crashed() {
        return progress;
    }
    progress.finished = world.log.take().iter().any(|event| matches!(event, Event::Finish(_)));
    world.engine.complete(&info.id).ok();
    progress.saved = !world.fs.crashed();
    progress
}

/// What the next launch does: scan, recover, check the files, save.
fn recover_and_check(dead: &World, progress: &Progress, label: &str) {
    dead.fs.revive();
    let next = dead.relaunch();
    let listed = next.engine.interrupted();
    let Some(id) = &progress.id else {
        assert!(listed.is_empty(), "{label}: nothing was started");
        return;
    };
    if progress.saved {
        assert!(listed.is_empty(), "{label}: a saved session is not recovered");
        assert!(next.fs.paths().is_empty(), "{label}: {:?}", next.fs.paths());
        return;
    }
    let had_audio = progress.frames.iter().any(|frames| *frames > 0);
    let Some(found) = listed.iter().find(|found| &found.session_id == id) else {
        // Not offered: fine before the first buffer, or once `record_finish` went out and the
        // crash hit `complete_recording` after it had marked the session saved.
        assert!(
            !had_audio || progress.finished,
            "{label}: lost a session holding audio {progress:?}"
        );
        return;
    };
    assert_eq!(listed.len(), 1, "{label}");
    assert!(found.duration_ms > 0, "{label}");
    assert_eq!(found.name.as_deref(), Some("Crash test"), "{label}");

    next.engine.recover(id).unwrap_or_else(|error| panic!("{label}: {error}"));
    let events = next.log.take();
    let finished = finishes(&events);
    assert_eq!(finished.len(), 1, "{label}: {events:?}");
    assert!(finished[0].recovered, "{label}");

    let dir = root().join(id);
    let manifest = Manifest::load(&next.fs, &dir).unwrap_or_else(|error| panic!("{label}: manifest: {error}"));
    for (index, source) in manifest.sources.iter().enumerate() {
        let mut frames = 0u64;
        for name in &source.segments {
            // An independent parser reads every segment, and reads all of it.
            let bytes = next.fs.bytes(&dir.join(name));
            let mut reader = hound::WavReader::new(Cursor::new(bytes)).unwrap_or_else(|error| panic!("{label}: {name}: {error}"));
            let spec = reader.spec();
            assert_eq!(
                (spec.sample_rate, spec.channels),
                (source.sample_rate, source.channels),
                "{label}"
            );
            let samples = if spec.sample_format == hound::SampleFormat::Float {
                reader.samples::<f32>().filter(Result::is_ok).count()
            } else {
                reader.samples::<i16>().filter(Result::is_ok).count()
            };
            assert_eq!(
                samples as u32,
                reader.duration() * u32::from(spec.channels),
                "{label}: {name}"
            );
            frames += u64::from(reader.duration());
        }
        assert!(
            frames >= progress.frames[index],
            "{label}: source {index} recovered {frames} of {} frames",
            progress.frames[index]
        );
    }
    let mixed = next.fs.bytes(&dir.join(MIXED_FILE));
    let reader = hound::WavReader::new(Cursor::new(mixed)).unwrap_or_else(|error| panic!("{label}: mixed: {error}"));
    assert!(reader.duration() > 0, "{label}");
    let longest_ms = progress.frames.iter().map(|frames| frames * 1000 / 48_000).max().unwrap_or(0);
    let mixed_ms = u64::from(reader.duration()) * 1000 / 16_000;
    assert!(mixed_ms + 20 >= longest_ms, "{label}: mixed {mixed_ms} ms of {longest_ms} ms");

    next.engine.complete(id).unwrap_or_else(|error| panic!("{label}: {error}"));
    assert!(next.relaunch().engine.interrupted().is_empty(), "{label}");
    assert!(next.fs.paths().is_empty(), "{label}: {:?}", next.fs.paths());
}

fn total_operations(pauses: bool) -> u64 {
    let world = World::configured(MemFs::new(), config());
    let progress = session(&world, pauses);
    assert!(progress.finished && progress.saved, "the script itself works: {progress:?}");
    assert!(world.fs.paths().is_empty());
    world.fs.ops()
}

#[test]
fn a_crash_at_any_write_loses_nothing_that_was_written() {
    for pauses in [false, true] {
        a_crash_at_any_write(pauses);
    }
}

fn a_crash_at_any_write(pauses: bool) {
    let total = total_operations(pauses);
    assert!(
        total > if pauses { 150 } else { 300 },
        "the script exercises {total} operations"
    );
    let mut died_while_recording = 0;
    for op in 1..=total {
        let world = World::configured(MemFs::new(), config());
        world.fs.crash_at(op);
        let progress = session(&world, pauses);
        assert!(world.fs.crashed(), "operation {op} of {total} was reached");
        if !progress.finished && progress.id.is_some() {
            died_while_recording += 1;
        }
        recover_and_check(&world, &progress, &format!("crash at operation {op}, pauses: {pauses}"));
    }
    assert!(died_while_recording > total / 2, "{died_while_recording} of {total}");
}

/// The recovery itself is killed, at every one of its operations, and the launch after that
/// still recovers everything.
#[test]
fn a_crash_during_recovery_is_recovered_too() {
    let pauses = false;
    let total = total_operations(pauses);
    // A few deaths spread over the recording and the finish.
    for first in [total / 5, total / 2, total * 3 / 4, total - 12, total - 5] {
        let recovery_operations = {
            let world = World::configured(MemFs::new(), config());
            world.fs.crash_at(first);
            let progress = session(&world, pauses);
            world.fs.revive();
            let before = world.fs.ops();
            let next = world.relaunch();
            if let Some(id) = progress.id.as_ref().filter(|_| !next.engine.interrupted().is_empty()) {
                next.engine.recover(id).unwrap();
            }
            world.fs.ops() - before
        };
        for second in 1..=recovery_operations {
            let world = World::configured(MemFs::new(), config());
            world.fs.crash_at(first);
            let progress = session(&world, pauses);
            world.fs.revive();
            let recovering = world.relaunch();
            world.fs.crash_at(world.fs.ops() + second);
            if let Some(id) = progress.id.as_ref().filter(|_| !recovering.engine.interrupted().is_empty()) {
                recovering.engine.recover(id).ok();
            }
            let finished = Progress {
                id: progress.id.clone(),
                frames: progress.frames.clone(),
                finished: progress.finished || recovering.log.take().iter().any(|event| matches!(event, Event::Finish(_))),
                saved: false,
            };
            recover_and_check(
                &world,
                &finished,
                &format!("crash at operation {first}, then at recovery operation {second}"),
            );
        }
    }
}
