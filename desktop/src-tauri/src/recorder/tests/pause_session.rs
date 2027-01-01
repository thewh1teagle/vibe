//! Pause as the recorder sees it: who may press it, what the windows are told, and what is on
//! the disk when the app ends, crashes or loses power while paused.

use super::support::*;
use crate::recorder::engine::{LiveInfo, SourceSpec};
use crate::recorder::live::{SessionWriter, SourceFailure};
use crate::recorder::manifest::{Manifest, SessionState};
use crate::recorder::status::{SourceState, WarningKind};

/// Time passes with the devices still delivering, or with nothing arriving at all.
fn wait(world: &World, writer: &mut SessionWriter, ms: u64) {
    for _ in 0..ms / 50 {
        writer.tick(world.clock.advance(50 * MS));
    }
}

fn paused_after(world: &World, specs: &[SourceSpec], ms: u64) -> (LiveInfo, SessionWriter) {
    let (info, mut writer) = record(world, specs, ms);
    assert!(world.engine.set_paused(true));
    feed(world, &mut writer, specs, 200);
    (info, writer)
}

#[test]
fn only_a_running_recording_can_be_paused() {
    let world = World::new();
    assert!(!world.engine.set_paused(true), "idle");
    world.engine.reserve().unwrap();
    assert!(!world.engine.set_paused(true), "starting");
    let specs = [mic()];
    let (_, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    assert!(!world.engine.set_paused(false), "not paused");
    assert!(world.engine.set_paused(true));
    assert!(!world.engine.set_paused(true), "twice is once");
    assert!(world.engine.progress().0.is_some());
    assert!(world.engine.reserve().is_err(), "a paused recording is still a recording");
    assert!(world.engine.set_paused(false));
    feed(&world, &mut writer, &specs, 1000);
    world.engine.set_paused(true);
    assert!(world.engine.request_stop());
    assert!(!world.engine.set_paused(false), "a resume after Stop comes too late");
    assert!(world.engine.progress().0.is_none(), "finishing is not paused");
    world.engine.finish_live(writer, world.clock.now_ns());

    // The next recording starts out running, and its clock at zero.
    world.engine.reserve().unwrap();
    let (_, writer) = world.engine.begin(None, false, &specs).unwrap();
    assert_eq!(world.engine.progress(), (None, 0));
    assert!(!writer.is_paused());

    let dictating = World::new();
    dictating.engine.reserve().unwrap();
    dictating.engine.begin(None, true, &specs).unwrap();
    assert!(!dictating.engine.set_paused(true), "a dictation is never paused");
}

#[test]
fn while_paused_the_timer_and_the_meters_stand_still() {
    let world = World::new();
    let specs = [mic(), system()];
    let (_, mut writer) = paused_after(&world, &specs, 3000);
    writer.status(world.clock.now_ns());
    for _ in 0..50 {
        assert!(feed(&world, &mut writer, &specs, 200).is_empty());
        let now = world.clock.now_ns();
        assert_eq!(writer.elapsed_ms(now), 3000);
        let (paused_ms, elapsed_ms) = world.engine.progress();
        assert_eq!(elapsed_ms, 3000);
        assert_eq!(paused_ms, writer.paused_ms(world.clock.now_ns()));
        assert!(paused_ms.is_some_and(|ms| ms >= 200), "how long the pause has lasted");
        let status = writer.status(now);
        assert!(status.iter().all(|source| source.level == 0.0), "{status:?}");
        assert!(status.iter().all(|source| source.state != SourceState::NoData), "{status:?}");
    }
    let frames = (writer.frames(0), writer.frames(1));
    assert_eq!(frames, (3 * 48_000, 3 * 48_000));
    world.engine.set_paused(false);
    feed(&world, &mut writer, &specs, 1000);
    assert!(writer.elapsed_ms(world.clock.now_ns()).abs_diff(3940) < 2);
    assert!(writer.status(world.clock.now_ns()).iter().all(|source| source.level > 0.0));
}

/// A microphone that is muted is told about after six recorded seconds, not six real ones.
#[test]
fn a_pause_at_the_start_raises_no_false_alarm() {
    let world = World::new();
    let specs = [mic()];
    world.engine.reserve().unwrap();
    let (_, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    world.engine.set_paused(true);
    assert!(feed(&world, &mut writer, &specs, 20_000).is_empty());
    world.engine.set_paused(false);
    assert!(feed(&world, &mut writer, &specs, 10_000).is_empty());
}

/// What was heard only during the pause does not count as sound in the recording.
#[test]
fn sound_during_the_pause_is_no_signal() {
    let world = World::new();
    let specs = [mic()];
    world.engine.reserve().unwrap();
    let (_, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    let silence = vec![0u8; 960];
    let mut push = |loud: bool| {
        for _ in 0..100 {
            let now = world.clock.advance(10 * MS);
            let data = if loud { tone(&mic().format, 480) } else { silence.clone() };
            writer.push(0, now, &data, if loud { 0.9 } else { 0.0 });
        }
    };
    push(false);
    world.engine.set_paused(true);
    push(true);
    push(false);
    world.engine.set_paused(false);
    push(false);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let events = world.log.take();
    assert!(!finishes(&events)[0].sources[0].had_signal);
    assert!(finishes(&events)[0].warning.as_deref().unwrap().contains("silent"));
}

/// AirPods taken off, or a device whose sample rate changes: its stream ends while paused. That
/// is said at once, and resuming goes on with what is left.
#[test]
fn a_device_lost_while_paused() {
    let world = World::new();
    let specs = [mic(), system()];
    let (info, mut writer) = paused_after(&world, &specs, 4000);
    let warnings = writer.source_error(0, SourceFailure::DeviceLost, "unplugged");
    assert_eq!(warnings[0].kind, WarningKind::DeviceLost);
    wait(&world, &mut writer, 5000);
    assert!(world.engine.set_paused(false));
    for _ in 0..200 {
        let now = world.clock.advance(10 * MS);
        writer.push(1, now, &tone(&specs[1].format, 480), 0.25);
    }
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let manifest = Manifest::load(&world.fs, &root().join(&info.id)).unwrap();
    assert_eq!(
        manifest.sources[0].frames,
        Some(4 * 48_000),
        "nothing is added to the lost one"
    );
    let system = manifest.sources[1].frames.unwrap();
    assert!(system.abs_diff(6 * 48_000 - 2880) <= 480, "{system}");
    assert_eq!(finishes(&world.log.take()).len(), 1);
}

/// The computer sleeps and wakes while paused. Some clocks count the sleep and some do not;
/// nothing arrives, no tick runs, and then everything does.
#[test]
fn sleep_and_wake_while_paused() {
    for slept in [0, 8 * 3600 * SEC] {
        let world = World::new();
        let specs = [mic(), system()];
        let (info, mut writer) = paused_after(&world, &specs, 2000);
        world.clock.advance(slept);
        feed(&world, &mut writer, &specs, 1000);
        world.engine.set_paused(false);
        feed(&world, &mut writer, &specs, 2060);
        world.engine.request_stop();
        world.engine.finish_live(writer, world.clock.now_ns());
        let manifest = Manifest::load(&world.fs, &root().join(&info.id)).unwrap();
        for source in &manifest.sources {
            assert_eq!(source.filled_frames, Some(0), "no silence for the night");
            assert!(source.frames.unwrap().abs_diff(4 * 48_000) <= 480, "{:?}", source.frames);
        }
    }
}

/// Quit, or killed, an hour into a pause. Both leave a session the next launch recovers whole.
#[test]
fn quit_and_crash_while_paused_are_recovered() {
    for graceful in [true, false] {
        let world = World::new();
        let specs = [mic(), system()];
        let (info, mut writer) = paused_after(&world, &specs, 7300);
        world.clock.advance(3600 * SEC);
        writer.tick(world.clock.now_ns());
        if graceful {
            world.engine.park_live(writer, world.clock.now_ns());
        } else {
            drop(writer);
        }
        let next = world.relaunch();
        let found = next.engine.interrupted();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].duration_ms, 7300);
        next.engine.recover(&info.id).unwrap();
        let events = next.log.take();
        assert_eq!(finishes(&events)[0].duration_ms, 7300, "graceful: {graceful}");
    }
}

/// The power goes while paused. Everything up to the pause was synced when it began, although
/// the regular ten seconds were not up.
#[test]
fn a_power_cut_while_paused_loses_nothing() {
    let world = World::new();
    let specs = [mic(), system()];
    let (info, writer) = paused_after(&world, &specs, 7300);
    world.fs.cut_power();
    drop(writer);
    let next = world.relaunch();
    next.engine.recover(&info.id).unwrap();
    assert_eq!(finishes(&next.log.take())[0].duration_ms, 7300);

    // A buffering server still owed a block when Pause was pressed: it comes, and is synced too.
    let world = World::new();
    let monitor = SourceSpec {
        fill_gaps: false,
        ..system()
    };
    world.engine.reserve().unwrap();
    let (info, mut writer) = world.engine.begin(None, false, std::slice::from_ref(&monitor)).unwrap();
    let block = tone(&monitor.format, 2 * 48_000);
    writer.push(0, world.clock.advance(2 * SEC), &block, 0.2);
    world.clock.advance(SEC);
    world.engine.set_paused(true);
    writer.tick(world.clock.now_ns());
    writer.push(0, world.clock.advance(SEC), &block, 0.2);
    wait(&world, &mut writer, 4000);
    world.fs.cut_power();
    drop(writer);
    let next = world.relaunch();
    next.engine.recover(&info.id).unwrap();
    assert_eq!(finishes(&next.log.take())[0].duration_ms, 3000);
}

/// The source stalls, a few buffers come in, and Pause is pressed while the writer is still
/// making up its mind about the gap. They do not stay in memory for the length of the pause.
#[test]
fn a_hold_is_decided_during_the_pause() {
    let world = World::new();
    let specs = [mic()];
    let (info, mut writer) = record(&world, &specs, 3000);
    wait(&world, &mut writer, 1000);
    feed(&world, &mut writer, &specs, 50);
    assert_eq!(writer.frames(0), 3 * 48_000, "held back");
    world.engine.set_paused(true);
    wait(&world, &mut writer, 6000);
    assert!(writer.frames(0).abs_diff(4050 * 48) <= 960, "{}", writer.frames(0));
    drop(writer);
    let next = world.relaunch();
    next.engine.recover(&info.id).unwrap();
    assert!(finishes(&next.log.take())[0].duration_ms.abs_diff(4050) <= 20);
}

/// The disk fills up, is paused, and is freed during the pause: the recording goes on.
#[test]
fn a_full_disk_around_a_pause() {
    let world = World::new();
    let specs = [mic()];
    let (info, mut writer) = record(&world, &specs, 3000);
    world.fs.set_full(Some("mic-"));
    feed(&world, &mut writer, &specs, 1000);
    world.engine.set_paused(true);
    feed(&world, &mut writer, &specs, 2000);
    world.fs.set_full(None);
    feed(&world, &mut writer, &specs, 2000);
    world.engine.set_paused(false);
    feed(&world, &mut writer, &specs, 3060);
    world.engine.request_stop();
    world.engine.finish_live(writer, world.clock.now_ns());
    let manifest = Manifest::load(&world.fs, &root().join(&info.id)).unwrap();
    assert_eq!(manifest.state, SessionState::Mixed);
    assert!(manifest.sources[0].frames.unwrap().abs_diff(7 * 48_000) <= 960);
}

/// A pause costs next to nothing: once it has settled, an hour of it touches no file, and the
/// audio that keeps arriving is looked at only to be dropped.
#[test]
fn an_hour_of_pause_does_no_work_on_the_disk() {
    let world = World::new();
    let specs = [mic(), system()];
    let (_, mut writer) = paused_after(&world, &specs, 2000);
    feed(&world, &mut writer, &specs, 5000);
    let (operations, frames) = (world.fs.ops(), writer.frames(0));
    feed(&world, &mut writer, &specs, 3600 * 1000);
    assert_eq!((world.fs.ops(), writer.frames(0)), (operations, frames));
    assert!(world.engine.set_paused(false));
    feed(&world, &mut writer, &specs, 1000);
    assert!(writer.frames(0) > frames);
}
