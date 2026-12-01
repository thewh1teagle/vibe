//! Faults a real disk produces, and what must never follow from them: a deleted recording.
//! A volume that refuses header repairs, a disk that is full for minutes, a merge that fails,
//! a segment that cannot be read, a manifest torn by a crash.

use super::support::*;
use crate::recorder::finish::finish_session;
use crate::recorder::io::Fs;
use crate::recorder::manifest::{Manifest, Role, SessionState, MANIFEST_FILE, MIXED_FILE};
use crate::recorder::session::segments_on_disk;
use crate::recorder::status::WarningKind;
use crate::recorder::writer::WriterConfig;
use std::path::PathBuf;

fn dir_of(id: &str) -> PathBuf {
    root().join(id)
}

/// The session's WAV files other than the delivered one, with their sizes.
fn captures(world: &World, id: &str) -> Vec<(String, u64)> {
    let dir = dir_of(id);
    world
        .fs
        .paths()
        .into_iter()
        .filter(|path| path.starts_with(&dir))
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            (name.ends_with(".wav") && name != MIXED_FILE).then(|| (name, world.fs.len(&path).unwrap()))
        })
        .collect()
}

/// Five seconds of microphone, then the process dies without finalising anything.
fn crashed(world: &World) -> String {
    let (info, writer) = record(world, &[mic()], 5000);
    drop(writer);
    info.id
}

fn overwrite_header(world: &World, id: &str, name: &str) {
    let mut file = world.fs.open_existing(&dir_of(id).join(name)).unwrap();
    file.write_at(0, &[0u8; 44]).unwrap();
}

#[test]
fn recovery_delivers_what_is_readable_when_headers_cannot_be_repaired() {
    let world = World::new();
    let id = crashed(&world);
    let before = captures(&world, &id);
    assert_eq!(before, [("mic-0001.wav".to_string(), 44 + 5 * 96_000)]);

    // The next launch, on a volume that takes no overwrite (full, copy-on-write).
    let next = world.relaunch();
    assert_eq!(next.engine.interrupted().len(), 1);
    next.fs.fail_patches(true);
    next.engine.recover(&id).unwrap();
    let events = next.log.take();
    assert!(errors(&events).is_empty(), "{events:?}");
    let finished = finishes(&events);
    assert_eq!(finished.len(), 1);
    // The header was last brought up to date at 4 s: that much is readable without a repair.
    assert!((4000..5000).contains(&finished[0].duration_ms), "{}", finished[0].duration_ms);
    assert!(finished[0].recovered && finished[0].sources_kept);
    let warning = finished[0].warning.as_deref().unwrap();
    assert!(
        warning.contains("could not be read") && warning.contains(&*dir_of(&id).to_string_lossy()),
        "{warning}"
    );
    assert_eq!(captures(&next, &id), before, "the capture is untouched");

    // Saving the project leaves the capture, which holds more than the delivered file.
    next.engine.complete(&id).unwrap();
    assert_eq!(captures(&next, &id), before);
}

#[test]
fn recovery_on_a_full_volume_fails_with_the_folder_and_removes_nothing() {
    let world = World::new();
    let id = crashed(&world);
    let before = captures(&world, &id);

    let next = world.relaunch();
    next.fs.fail_patches(true);
    next.fs.set_full(Some(&id));
    next.engine.recover(&id).unwrap();
    let events = next.log.take();
    assert!(finishes(&events).is_empty());
    let messages = errors(&events);
    assert_eq!(messages.len(), 1);
    assert!(
        messages[0].contains("kept in") && messages[0].contains(&*dir_of(&id).to_string_lossy()),
        "{}",
        messages[0]
    );
    assert_eq!(captures(&next, &id), before);
    assert!(next.fs.removed().iter().all(|path| !path.ends_with("mic-0001.wav")));

    // Space was freed: the launch after that recovers all five seconds.
    next.fs.fail_patches(false);
    next.fs.set_full(None);
    let third = next.relaunch();
    let found = third.engine.interrupted();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].duration_ms, 5000);
    third.engine.recover(&id).unwrap();
    let events = third.log.take();
    let finished = finishes(&events);
    assert_eq!(finished[0].duration_ms, 5000);
    assert!(!finished[0].sources_kept);
}

#[test]
fn a_session_whose_audio_cannot_be_read_is_never_taken_for_an_empty_one() {
    // At recovery: neither repairable nor readable.
    let world = World::new();
    let id = crashed(&world);
    overwrite_header(&world, &id, "mic-0001.wav");
    let before = captures(&world, &id);
    let next = world.relaunch();
    next.fs.fail_patches(true);
    next.engine.recover(&id).unwrap();
    let events = next.log.take();
    let messages = errors(&events);
    assert_eq!(messages.len(), 1, "{events:?}");
    assert!(!messages[0].contains("without any captured audio"), "{}", messages[0]);
    assert!(messages[0].contains(&*dir_of(&id).to_string_lossy()), "{}", messages[0]);
    assert_eq!(captures(&next, &id), before);
    // Still there for the launch after the disk was seen to.
    next.fs.fail_patches(false);
    assert_eq!(next.relaunch().engine.interrupted().len(), 1);

    // At Stop: finalised files whose headers are unreadable.
    let world = World::new();
    let (info, writer) = record(&world, &[mic()], 2000);
    world.engine.park_live(writer, world.clock.now_ns());
    overwrite_header(&world, &info.id, "mic-0001.wav");
    let before = captures(&world, &info.id);
    let outcome = finish_session(&world.fs, world.mixer.as_ref(), &dir_of(&info.id), false, &|_| {});
    let Err(crate::recorder::finish::FinishError::Failed(message)) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(message.contains("kept in"), "{message}");
    assert_eq!(captures(&world, &info.id), before);
}

/// Three seconds fine, two minutes of a full disk, a minute after space was freed.
#[test]
fn a_full_disk_costs_one_segment_not_one_per_buffer() {
    for creates_fail_too in [true, false] {
        let world = World::new();
        world.engine.reserve().unwrap();
        let specs = [mic()];
        let (info, mut writer) = world.engine.begin(None, false, &specs).unwrap();
        assert!(feed(&world, &mut writer, &specs, 3000).is_empty());
        if creates_fail_too {
            world.fs.set_full(Some("mic-"));
        } else {
            world.fs.fail_appends(Some("mic-"));
        }
        let warnings = feed(&world, &mut writer, &specs, 120_000);
        assert_eq!(warnings.len(), 1, "said once: {warnings:?}");
        assert_eq!((warnings[0].role, warnings[0].kind), (Some(Role::Mic), WarningKind::DiskFull));
        assert!(captures(&world, &info.id).len() <= 2, "{:?}", captures(&world, &info.id));
        world.fs.set_full(None);
        world.fs.fail_appends(None);
        assert!(
            feed(&world, &mut writer, &specs, 60_000).is_empty(),
            "no warning for the recovery"
        );

        // The outage came back as silence (and up to one retry interval more), so the file is
        // as long as the recording.
        assert_eq!(writer.frames(0), 183 * 48_000);
        let lost = writer.filled_frames(0);
        assert!((120 * 48_000..=121 * 48_000).contains(&lost), "{lost}");
        world.engine.request_stop();
        world.engine.finish_live(writer, world.clock.now_ns());

        let files = captures(&world, &info.id);
        assert_eq!(files.len(), 2, "one segment before the outage, one after: {files:?}");
        let manifest = Manifest::load(&world.fs, &dir_of(&info.id)).unwrap();
        assert_eq!(manifest.sources[0].segments, ["mic-0001.wav", "mic-0002.wav"]);
        assert_eq!(manifest.sources[0].dropped_frames, Some(lost));
        let events = world.log.take();
        let finished = finishes(&events);
        assert_eq!(finished[0].duration_ms, 183_000);
        assert!(!finished[0].sources_kept);
        let warning = finished[0].warning.as_deref().unwrap();
        assert!(
            warning.contains("120.") && warning.contains("could not be saved"),
            "{warning}"
        );
    }
}

#[test]
fn segments_past_9999_are_found_and_stay_in_order() {
    let world = World::new();
    let (info, writer) = record(&world, &[mic(), system()], 100);
    let dir = dir_of(&info.id);
    for name in [
        "mic-10000.wav",
        "mic-9999.wav",
        "mic-0002.wav",
        "mic-123.wav",
        "mic2-0001.wav",
    ] {
        world.fs.create(&dir.join(name)).unwrap();
    }
    world.engine.park_live(writer, world.clock.now_ns());
    let manifest = Manifest::load(&world.fs, &dir).unwrap();
    let names: Vec<String> = segments_on_disk(&world.fs, &dir, &manifest.sources[0])
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["mic-0001.wav", "mic-0002.wav", "mic-9999.wav", "mic-10000.wav"]);
}

#[test]
fn a_segment_that_cannot_be_mixed_keeps_the_captures_through_the_save() {
    let cfg = WriterConfig {
        segment_max_ns: SEC,
        ..WriterConfig::default()
    };
    let world = World::configured(MemFs::new(), cfg);
    let (info, writer) = record(&world, &[mic()], 3500);
    world.engine.park_live(writer, world.clock.now_ns());
    let before = captures(&world, &info.id);
    assert_eq!(before.len(), 4);
    // The second segment is on disk, and counted by the writers, but no reader can open it.
    overwrite_header(&world, &info.id, "mic-0002.wav");

    let dir = dir_of(&info.id);
    let payload = finish_session(&world.fs, world.mixer.as_ref(), &dir, false, &|_| {}).unwrap();
    assert!(payload.sources_kept, "a short mix does not pass as the whole recording");
    assert_eq!(payload.duration_ms, 2500);
    let warning = payload.warning.as_deref().unwrap();
    assert!(
        warning.contains("could not be read") && warning.contains(&*dir.to_string_lossy()),
        "{warning}"
    );
    world.engine.complete(&info.id).unwrap();
    assert_eq!(captures(&world, &info.id), before, "the save removes no capture");
}

#[test]
fn the_single_source_fallback_keeps_every_capture_for_good() {
    let world = World::new();
    world.mixer.set(MixMode::FailsToMerge);
    let (info, writer) = record(&world, &[mic(), system()], 2000);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let events = world.log.take();
    let finished = finishes(&events);
    assert!(finished[0].sources_kept);
    assert!(finished[0]
        .warning
        .as_deref()
        .unwrap()
        .contains(&*dir_of(&info.id).to_string_lossy()));
    assert_eq!(serde_json::to_value(finished[0]).unwrap()["sourcesKept"], true);
    let before = captures(&world, &info.id);
    assert_eq!(before.len(), 2);

    // Closed before the project was saved: offered again, with the same flag.
    let next = world.relaunch();
    assert_eq!(next.engine.interrupted().len(), 1);
    next.engine.recover(&info.id).unwrap();
    assert!(finishes(&next.log.take())[0].sources_kept);

    // The project is saved: the delivered copy goes, the captures stay.
    next.engine.complete(&info.id).unwrap();
    assert_eq!(captures(&next, &info.id), before);
    assert!(!next.fs.exists(&dir_of(&info.id).join(MIXED_FILE)));
    assert_eq!(Manifest::load(&next.fs, &dir_of(&info.id)).unwrap().state, SessionState::Kept);
    next.engine.complete(&info.id).expect("completing twice is fine");

    // Not a project again at every launch, and not tidied away either.
    let third = next.relaunch();
    assert!(third.engine.interrupted().is_empty());
    assert!(third.engine.recover(&info.id).is_err());
    assert_eq!(captures(&third, &info.id), before);
    // Only the user removes it.
    third.engine.discard(&info.id).unwrap();
    assert!(third.fs.paths().is_empty());

    // An ordinary finish says so too, and its captures go with the save.
    let plain = World::new();
    let (info, writer) = record(&plain, &[mic(), system()], 1000);
    plain.engine.request_stop();
    plain.engine.finish_live(writer, plain.clock.now_ns());
    let events = plain.log.take();
    assert_eq!(serde_json::to_value(finishes(&events)[0]).unwrap()["sourcesKept"], false);
    plain.engine.complete(&info.id).unwrap();
    assert!(plain.fs.paths().is_empty());
}

#[test]
fn a_torn_manifest_does_not_hide_the_recording() {
    let world = World::new();
    let (info, writer) = record(&world, &[mic(), system()], 3000);
    drop(writer);
    // The crash caught the manifest: neither it nor a temp copy can be read.
    let dir = dir_of(&info.id);
    world
        .fs
        .create(&dir.join(MANIFEST_FILE))
        .unwrap()
        .append(b"{\"version\":1,\"sess")
        .unwrap();

    let next = world.relaunch();
    let found = next.engine.interrupted();
    assert_eq!(found.len(), 1, "listed from its segment files");
    assert_eq!(found[0].session_id, info.id);
    assert!(found[0].duration_ms.abs_diff(3000) <= 20, "{}", found[0].duration_ms);
    assert_eq!(
        found[0].sources.iter().map(|source| source.role).collect::<Vec<_>>(),
        [Role::Mic, Role::System]
    );
    next.engine.recover(&info.id).unwrap();
    let events = next.log.take();
    let finished = finishes(&events);
    assert_eq!(finished.len(), 1, "{events:?}");
    assert!(finished[0].recovered && finished[0].duration_ms.abs_diff(3000) <= 20);
    assert!(finished[0].sources.iter().all(|source| source.had_signal));
    let rebuilt = Manifest::load(&next.fs, &dir).unwrap();
    assert_eq!(rebuilt.state, SessionState::Mixed);
    assert_eq!((rebuilt.sources[1].sample_rate, rebuilt.sources[1].channels), (48_000, 2));

    // A folder with a torn manifest and no audio is nobody's recording, and is left alone.
    let empty = World::new();
    empty.engine.reserve().unwrap();
    let (info, writer) = empty.engine.begin(None, false, &[mic()]).unwrap();
    drop(writer);
    empty.fs.create(&dir_of(&info.id).join(MANIFEST_FILE)).unwrap();
    let next = empty.relaunch();
    assert!(next.engine.interrupted().is_empty());
    assert!(next.fs.removed().is_empty());
}
