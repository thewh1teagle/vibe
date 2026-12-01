//! The session lifecycle on fakes: one session, atomic start, idempotent stop, the mix and its
//! fallbacks, save, recovery, discard, exit.

use super::support::*;
use crate::recorder::engine::Phase;
use crate::recorder::io::Fs;
use crate::recorder::manifest::{Manifest, Role, SessionState, MANIFEST_FILE, MIXED_FILE, MIXED_PART_FILE};
use crate::recorder::status::{Event, Stage, WarningKind};
use crate::recorder::wav::{self, SampleFormat};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

fn stages(events: &[Event]) -> Vec<Stage> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Processing { stage, .. } => Some(*stage),
            _ => None,
        })
        .collect()
}

fn raw_files(world: &World, id: &str) -> Vec<PathBuf> {
    let dir = root().join(id);
    world
        .fs
        .paths()
        .into_iter()
        .filter(|path| path.starts_with(&dir))
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.ends_with(".wav") && name != MIXED_FILE
        })
        .collect()
}

/// Record `ms` and stop normally. Returns the session id and the events of the finish.
fn recorded(world: &World, ms: u64) -> (String, Vec<Event>) {
    let (info, writer) = record(world, &[mic(), system()], ms);
    assert!(world.engine.request_stop());
    world.engine.finish_live(writer, world.clock.now_ns());
    (info.id, world.log.take())
}

#[test]
fn stop_is_idempotent() {
    let world = World::new();
    let (info, writer) = record(&world, &[mic(), system()], 2000);
    assert!(world.engine.request_stop(), "the first stop takes");
    assert!(!world.engine.request_stop(), "a double click does nothing");
    assert!(!world.engine.request_stop(), "nor does a third");
    assert_eq!(world.engine.current(), Phase::Finishing(info.clone()));
    world.engine.finish_live(writer, world.clock.now_ns());
    assert!(!world.engine.request_stop(), "nothing is recording any more");

    let events = world.log.take();
    assert_eq!(stages(&events), [Stage::Finalizing, Stage::Mixing]);
    let finished = finishes(&events);
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].session_id, info.id);
    assert_eq!(finished[0].started_at, info.started_at);
    assert!(!finished[0].recovered);
    assert_eq!(finished[0].path, root().join(&info.id).join(MIXED_FILE).to_string_lossy());
    assert!(world.fs.exists(&PathBuf::from(&finished[0].path)));
    assert_eq!(world.engine.current(), Phase::Idle);
}

#[test]
fn only_one_session_and_nothing_starts_while_finishing() {
    let world = World::new();
    world.engine.reserve().unwrap();
    assert!(
        world.engine.reserve().is_err(),
        "a second start while the first is opening devices"
    );
    world.engine.cancel();
    assert_eq!(world.engine.current(), Phase::Idle);

    let (_, writer) = record(&world, &[mic(), system()], 1000);
    assert!(world.engine.reserve().unwrap_err().contains("already in progress"));
    assert!(
        world.engine.begin(None, false, &[mic()]).is_err(),
        "begin without a reservation"
    );

    // While "ffmpeg" runs: no new session, and a late stop is still a no-op.
    let engine = world.engine.clone();
    *world.mixer.during.lock().unwrap() = Some(Box::new(move || {
        assert!(engine.reserve().unwrap_err().contains("still being saved"));
        assert!(!engine.request_stop());
        assert!(matches!(engine.current(), Phase::Finishing(_)));
    }));
    assert!(world.engine.request_stop());
    world.engine.finish_live(writer, world.clock.now_ns());
    assert_eq!(world.mixer.calls.load(Ordering::SeqCst), 1);
    assert_eq!(finishes(&world.log.take()).len(), 1);
    world.engine.reserve().expect("free again after the finish");
}

/// A dictation key tapped faster than the device opens: the stop arrives while the session is
/// still starting, and must not leave a recording running.
#[test]
fn a_stop_during_the_start_finishes_the_session_as_soon_as_it_exists() {
    let world = World::new();
    world.engine.reserve().unwrap();
    assert!(!world.engine.request_stop(), "nothing to flip yet");
    assert_eq!(world.engine.current(), Phase::Starting);
    let (info, mut writer) = world.engine.begin(None, true, &[mic()]).unwrap();
    assert_eq!(
        world.engine.current(),
        Phase::Finishing(info.clone()),
        "the writer thread sees a stopped session on its first turn"
    );
    assert!(!world.engine.request_stop(), "already finishing");
    feed(&world, &mut writer, &[mic()], 100);
    world.engine.finish_live(writer, world.clock.now_ns());
    assert_eq!(finishes(&world.log.take()).len(), 1);
    assert_eq!(world.engine.current(), Phase::Idle);

    // The remembered stop is used once: it does not leak into the next start, a cancelled
    // start, or a start that fails.
    let (_, writer) = record(&world, &[mic()], 100);
    assert!(matches!(world.engine.current(), Phase::Recording(_)));
    world.engine.abort(writer);
    world.engine.reserve().unwrap();
    world.engine.request_stop();
    world.engine.cancel();
    let (_, writer) = record(&world, &[mic()], 100);
    assert!(matches!(world.engine.current(), Phase::Recording(_)));
    world.engine.abort(writer);
    world.engine.reserve().unwrap();
    world.engine.request_stop();
    assert!(world.engine.begin(None, false, &[]).is_err());
    let (_, writer) = record(&world, &[mic()], 100);
    assert!(matches!(world.engine.current(), Phase::Recording(_)));
    drop(writer);
}

#[test]
fn a_start_that_fails_leaves_nothing_behind() {
    let world = World::new();
    // The second source's file cannot be created.
    world.fs.set_full(Some("system-"));
    world.engine.reserve().unwrap();
    let error = world.engine.begin(None, false, &[mic(), system()]).err().unwrap();
    assert!(error.contains("Could not create the recording files"), "{error}");
    assert!(
        world.fs.paths().is_empty(),
        "no WAV and no manifest leak: {:?}",
        world.fs.paths()
    );
    assert_eq!(world.engine.current(), Phase::Idle);

    // A stream that fails to start after the files exist: the folder goes too.
    world.fs.set_full(None);
    world.engine.reserve().unwrap();
    let (info, writer) = world.engine.begin(None, false, &[mic(), system()]).unwrap();
    assert_eq!(world.fs.paths().len(), 3);
    world.engine.abort(writer);
    assert!(world.fs.paths().is_empty());
    assert!(!world.fs.exists(&root().join(&info.id)));
    assert_eq!(world.engine.current(), Phase::Idle);
    assert!(world.log.take().is_empty());
    assert!(world.engine.begin(None, false, &[]).is_err());
}

#[test]
fn a_failed_merge_keeps_both_captures_and_delivers_the_longer_one() {
    let world = World::new();
    world.mixer.set(MixMode::FailsToMerge);
    // The microphone ran longer; the system capture holds far more samples (96 kHz stereo).
    let slow_mic = spec(Role::Mic, "Phone Microphone", 16_000, 1, SampleFormat::I16);
    let dense = spec(Role::System, "Studio Monitors", 96_000, 2, SampleFormat::F32);
    world.engine.reserve().unwrap();
    let (info, mut writer) = world.engine.begin(None, false, &[slow_mic.clone(), dense.clone()]).unwrap();
    for step in 1..=300u64 {
        let now = world.clock.advance(10 * MS);
        writer.push(0, now, &tone(&slow_mic.format, 160), 0.3);
        if step <= 200 {
            writer.push(1, now, &tone(&dense.format, 960), 0.3);
        }
    }
    writer.source_error(1, crate::recorder::live::SourceFailure::DeviceLost, "unplugged");
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());

    let events = world.log.take();
    let finished = finishes(&events);
    assert_eq!(finished.len(), 1);
    let warning = finished[0].warning.as_deref().unwrap();
    assert!(
        warning.contains("Audio merge failed") && warning.contains("every captured source is kept"),
        "{warning}"
    );
    assert!(
        finished[0].duration_ms.abs_diff(3000) <= 20,
        "the 3 s source, not the 2 s one with more samples"
    );
    assert_eq!(stages(&events), [Stage::Finalizing, Stage::Mixing, Stage::Normalizing]);
    let raws = raw_files(&world, &info.id);
    assert_eq!(raws.len(), 2, "both raw captures stay: {raws:?}");
    assert!(world.fs.removed().iter().all(|path| !raws.contains(path)));
    assert_eq!(finished[0].sources.len(), 2);
    assert!(finished[0].sources[1].duration_ms.abs_diff(2000) <= 20);
}

#[test]
fn without_a_working_ffmpeg_the_raw_capture_is_delivered() {
    for mode in [MixMode::Fails, MixMode::Truncates] {
        let world = World::new();
        world.mixer.set(mode);
        let (id, events) = recorded(&world, 1500);
        let finished = finishes(&events);
        assert_eq!(finished.len(), 1, "{mode:?}");
        assert!(finished[0].warning.is_some());
        assert_eq!(raw_files(&world, &id).len(), 2);
        // The delivered file is a real WAV, readable by an independent parser.
        let bytes = world.fs.bytes(&root().join(&id).join(MIXED_FILE));
        let reader = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
        let seconds = reader.duration() as f32 / reader.spec().sample_rate as f32;
        assert!((seconds - 1.5).abs() < 0.05, "{seconds}");
        assert!(!world.fs.exists(&root().join(&id).join(MIXED_PART_FILE)));
    }
}

#[test]
fn raw_captures_are_deleted_only_after_the_project_is_saved() {
    let world = World::new();
    let (live, writer) = record(&world, &[mic()], 500);
    assert!(world.engine.complete(&live.id).is_err(), "not while it records");
    assert!(world.engine.discard(&live.id).is_err());
    world.engine.park_live(writer, world.clock.now_ns());
    assert!(
        world.engine.complete(&live.id).unwrap_err().contains("not been finished"),
        "a session without a delivered file cannot have been saved"
    );
    world.engine.discard(&live.id).unwrap();

    let (id, _) = recorded(&world, 1000);
    let raws = raw_files(&world, &id);
    assert_eq!(raws.len(), 2);
    assert!(
        world.fs.removed().iter().all(|path| !raws.contains(path)),
        "nothing removed by the finish"
    );
    world.engine.complete(&id).unwrap();
    assert!(world.fs.paths().iter().all(|path| !path.starts_with(root().join(&id))));
    world.engine.complete(&id).expect("completing twice is fine");
    for bad in ["", "../escape", "a/b", "20261201-143200-ab12/.."] {
        assert!(world.engine.complete(bad).is_err(), "{bad:?}");
        assert!(world.engine.discard(bad).is_err(), "{bad:?}");
        assert!(world.engine.recover(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_killed_recording_is_listed_and_recovered() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let (info, mut writer) = world
        .engine
        .begin(Some("Board meeting".into()), false, &[mic(), system()])
        .unwrap();
    feed(&world, &mut writer, &[mic(), system()], 3000);
    // SIGKILL: no finalize, no header update, the manifest still says `recording`.
    drop(writer);
    assert!(
        world.engine.interrupted().is_empty(),
        "this run's own session is not 'interrupted'"
    );

    let next = world.relaunch();
    let found = next.engine.interrupted();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].session_id, info.id);
    assert_eq!(found[0].started_at, info.started_at);
    assert_eq!(found[0].name.as_deref(), Some("Board meeting"));
    assert!(found[0].duration_ms.abs_diff(3000) <= 20, "{}", found[0].duration_ms);
    assert_eq!(
        found[0].sources.iter().map(|source| source.role).collect::<Vec<_>>(),
        [Role::Mic, Role::System]
    );

    next.engine.recover(&info.id).unwrap();
    let events = next.log.take();
    assert_eq!(stages(&events), [Stage::Finalizing, Stage::Mixing]);
    let finished = finishes(&events);
    assert_eq!(finished.len(), 1);
    assert!(finished[0].recovered);
    assert_eq!(finished[0].name, "Board meeting.wav");
    assert!(finished[0].duration_ms.abs_diff(3000) <= 20);
    // The peaks were read back from the files.
    assert!(finished[0]
        .sources
        .iter()
        .all(|source| source.had_signal && source.duration_ms.abs_diff(3000) <= 20));
    assert!(next.engine.interrupted().is_empty(), "not offered twice in one run");
    assert!(next.engine.recover("20200101-000000-none").is_err());

    // The app closed again before the project was saved: still there, and not mixed twice.
    let third = next.relaunch();
    assert_eq!(third.engine.interrupted().len(), 1);
    third.engine.recover(&info.id).unwrap();
    let events = third.log.take();
    assert_eq!(finishes(&events).len(), 1);
    assert!(stages(&events).is_empty());
    assert_eq!(third.mixer.calls.load(Ordering::SeqCst), 0);
    third.engine.complete(&info.id).unwrap();
    assert!(third.relaunch().engine.interrupted().is_empty());
    assert!(third.fs.paths().is_empty());
}

#[test]
fn a_session_that_died_mid_finish_is_recovered() {
    let world = World::new();
    let (info, writer) = record(&world, &[mic(), system()], 2000);
    let fs = world.fs.clone();
    let part = root().join(&info.id).join(MIXED_PART_FILE);
    // The process dies while ffmpeg is writing: a half-written `.part` stays behind.
    *world.mixer.during.lock().unwrap() = Some(Box::new(move || {
        let mut file = fs.create(&part).unwrap();
        file.append(b"RIFF half a file").unwrap();
        panic!("killed during the mix");
    }));
    world.engine.request_stop();
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        world.engine.finish_live(writer, world.clock.now_ns());
    }));
    assert!(died.is_err());
    assert_eq!(world.engine.current(), Phase::Idle, "never stuck in finishing");
    assert_eq!(
        Manifest::load(&world.fs, &root().join(&info.id)).unwrap().state,
        SessionState::Stopped
    );
    assert_eq!(raw_files(&world, &info.id).len(), 2);

    let next = world.relaunch();
    assert_eq!(next.engine.interrupted().len(), 1);
    next.engine.recover(&info.id).unwrap();
    let events = next.log.take();
    let finished = finishes(&events);
    assert!(finished[0].recovered && finished[0].duration_ms.abs_diff(2000) <= 20);
    assert!(!next.fs.exists(&root().join(&info.id).join(MIXED_PART_FILE)));
    let mixed = wav::inspect(&next.fs, &root().join(&info.id).join(MIXED_FILE)).unwrap();
    assert!(mixed.duration_ms().abs_diff(2000) <= 20);
}

#[test]
fn quitting_flushes_the_recording_and_leaves_it_recoverable() {
    let world = World::new();
    let (info, writer) = record(&world, &[mic(), system()], 2500);
    world.engine.park_live(writer, world.clock.now_ns());
    assert_eq!(world.engine.current(), Phase::Idle);
    assert!(world.log.take().is_empty(), "no mix and no event on the way out");
    let dir = root().join(&info.id);
    let manifest = Manifest::load(&world.fs, &dir).unwrap();
    assert_eq!(manifest.state, SessionState::Stopped);
    for source in &manifest.sources {
        // Finalised: an independent reader agrees with the manifest without any repair.
        let mut frames = 0;
        for name in &source.segments {
            let reader = hound::WavReader::new(std::io::Cursor::new(world.fs.bytes(&dir.join(name)))).unwrap();
            frames += u64::from(reader.duration());
        }
        assert_eq!(Some(frames), source.frames);
        assert_eq!(frames, 120_000);
    }
    let next = world.relaunch();
    assert_eq!(next.engine.interrupted()[0].duration_ms, 2500);
    next.engine.recover(&info.id).unwrap();
    assert!(finishes(&next.log.take())[0].recovered);
}

#[test]
fn the_header_is_kept_current_while_recording() {
    let world = World::new();
    let (info, writer) = record(&world, &[mic()], 4500);
    let bytes = world.fs.bytes(&root().join(&info.id).join("mic-0001.wav"));
    let declared = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
    // Patched every two seconds: at 4.5 s the header covers at least the first four.
    assert!(declared >= 4 * 48_000 * 2, "{declared}");
    assert!(u64::from(declared) <= bytes.len() as u64 - wav::HEADER_LEN);
    // Even without recovery, a plain reader gets those four seconds.
    let reader = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
    assert!(reader.duration() >= 4 * 48_000);
    drop(writer);
}

#[test]
fn discarding_removes_the_session() {
    let world = World::new();
    let (_, writer) = record(&world, &[mic()], 800);
    drop(writer);
    let next = world.relaunch();
    let found = next.engine.interrupted();
    next.engine.discard(&found[0].session_id).unwrap();
    assert!(next.engine.interrupted().is_empty());
    assert!(next.fs.paths().is_empty());
    next.engine.discard(&found[0].session_id).expect("discarding twice is fine");
    assert!(next.log.take().is_empty());
}

#[test]
fn a_dictation_capture_is_never_offered_and_does_not_linger() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let (first, mut writer) = world.engine.begin(None, true, &[mic()]).unwrap();
    feed(&world, &mut writer, &[mic()], 1200);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let events = world.log.take();
    let path = PathBuf::from(&finishes(&events)[0].path);
    assert!(world.fs.exists(&path), "the capture is there to be transcribed");

    // The next dictation removes the previous one's folder.
    world.clock.advance(5 * SEC);
    world.engine.reserve().unwrap();
    let (second, writer) = world.engine.begin(None, true, &[mic()]).unwrap();
    assert!(!world.fs.exists(&path));
    assert!(!world.fs.exists(&root().join(&first.id)));
    drop(writer);

    // And a dictation cut short by a crash is tidied at the next launch, not "recovered".
    let next = world.relaunch();
    assert!(next.engine.interrupted().is_empty());
    assert!(!next.fs.exists(&root().join(&second.id).join(MANIFEST_FILE)));
}

#[test]
fn a_recording_without_audio_ends_with_an_error_and_no_folder() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let (info, writer) = world.engine.begin(None, false, &[mic(), system()]).unwrap();
    world.clock.advance(SEC);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let events = world.log.take();
    assert!(finishes(&events).is_empty());
    assert_eq!(errors(&events), ["Recording stopped without any captured audio"]);
    assert!(!world.fs.exists(&root().join(&info.id)));
    assert_eq!(world.engine.current(), Phase::Idle);
}

#[test]
fn the_scan_tidies_what_no_longer_matters() {
    let world = World::new();
    // Saved, but the app died before the folder was removed.
    let (saved, _) = recorded(&world, 600);
    let dir = root().join(&saved);
    let mut manifest = Manifest::load(&world.fs, &dir).unwrap();
    manifest.state = SessionState::Saved;
    manifest.save(&world.fs, &dir).unwrap();
    // Killed before the first buffer arrived.
    world.clock.advance(2 * SEC);
    world.engine.reserve().unwrap();
    let (empty, writer) = world.engine.begin(None, false, &[mic()]).unwrap();
    drop(writer);
    // Not ours: a stray folder and a manifest that does not match its folder.
    world.fs.create_dir_all(&root().join("notes")).unwrap();
    world.fs.create(&root().join("notes").join("readme.txt")).unwrap();

    let next = world.relaunch();
    assert!(next.engine.interrupted().is_empty());
    assert!(!next.fs.exists(&dir));
    assert!(!next.fs.exists(&root().join(&empty.id)));
    assert!(
        next.fs.exists(&root().join("notes").join("readme.txt")),
        "foreign files are left alone"
    );
}

#[test]
fn a_full_disk_warns_once_and_the_other_source_keeps_recording() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let specs = [mic(), system()];
    let (info, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    let mut warnings = feed(&world, &mut writer, &specs, 2000);
    assert!(warnings.is_empty());
    // Only the system capture's volume is full (think: nothing else can be written there).
    world.fs.set_full(Some("system-"));
    warnings.extend(feed(&world, &mut writer, &specs, 3000));
    assert_eq!(warnings.len(), 1, "one warning for the whole outage: {warnings:?}");
    assert_eq!(
        (warnings[0].role, warnings[0].kind),
        (Some(Role::System), WarningKind::DiskFull)
    );
    assert!(warnings[0].message.contains("disk is full"));
    assert_eq!(writer.frames(0), 5 * 48_000, "the microphone never stopped");
    assert_eq!(writer.frames(1), 2 * 48_000);

    world.fs.set_full(None);
    assert!(feed(&world, &mut writer, &specs, 2000).is_empty());
    // The three lost seconds came back as silence, so the sources are still aligned.
    assert_eq!(writer.frames(1), 7 * 48_000);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let events = world.log.take();
    assert!(finishes(&events)[0].duration_ms.abs_diff(7000) <= 20);
    let manifest = Manifest::load(&world.fs, &root().join(&info.id)).unwrap();
    assert_eq!(manifest.sources[1].filled_frames, Some(3 * 48_000));
    assert_eq!(manifest.sources[1].segments.len(), 2, "writing resumed in a fresh segment");
}

#[test]
fn no_signal_is_raised_once_for_a_muted_microphone_only() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let specs = [mic(), system()];
    let (_, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    let mut warnings = Vec::new();
    for step in 1..=1000u64 {
        let now = world.clock.advance(10 * MS);
        // Both sources deliver digital silence.
        warnings.extend(writer.push(0, now, &vec![0u8; 480 * 2], 0.0));
        warnings.extend(writer.push(1, now, &vec![0u8; 480 * 8], 0.0));
        if step % 5 == 0 {
            warnings.extend(writer.tick(now));
        }
        if step == 590 {
            assert!(warnings.is_empty(), "not before six seconds");
        }
    }
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!((warnings[0].role, warnings[0].kind), (Some(Role::Mic), WarningKind::NoSignal));
    let statuses = writer.status(world.clock.now_ns());
    assert!(statuses
        .iter()
        .all(|status| status.state == crate::recorder::status::SourceState::Quiet));

    // A microphone with an ordinary noise floor: nothing.
    let quiet = World::new();
    quiet.engine.reserve().unwrap();
    let (_, mut writer) = quiet.engine.begin(None, false, &[mic()]).unwrap();
    let mut warnings = Vec::new();
    for step in 1..=1000u64 {
        let now = quiet.clock.advance(10 * MS);
        warnings.extend(writer.push(0, now, &tone(&mic().format, 480), 3.0e-4));
        if step % 5 == 0 {
            warnings.extend(writer.tick(now));
        }
    }
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn a_silent_recording_says_so_at_the_end() {
    let world = World::new();
    world.engine.reserve().unwrap();
    let (_, mut writer) = world.engine.begin(None, false, &[mic()]).unwrap();
    for _ in 0..200 {
        let now = world.clock.advance(10 * MS);
        writer.push(0, now, &vec![0u8; 480 * 2], 0.0);
    }
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let events = world.log.take();
    let finished = finishes(&events);
    assert!(finished[0].warning.as_deref().unwrap().contains("The recording is silent"));
    assert!(finished[0].warning.as_deref().unwrap().contains("Test Microphone"));
    assert!(!finished[0].sources[0].had_signal);
    assert_eq!(stages(&events), [Stage::Finalizing, Stage::Normalizing]);
}

#[test]
fn many_sources_mix_without_panicking() {
    let world = World::new();
    let specs = [mic(), system(), mic(), system(), mic()];
    let (info, writer) = record(&world, &specs, 1000);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    assert_eq!(finishes(&world.log.take()).len(), 1);
    let manifest = Manifest::load(&world.fs, &root().join(&info.id)).unwrap();
    let prefixes: Vec<&str> = manifest.sources.iter().map(|source| source.prefix.as_str()).collect();
    assert_eq!(prefixes, ["mic", "system", "mic2", "system2", "mic3"]);
    assert_eq!(raw_files(&world, &info.id).len(), 5);
}
