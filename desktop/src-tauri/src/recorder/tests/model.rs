//! Random event sequences against the recorder core. A few thousand seeds, each a different
//! interleaving of start / pause / resume / stop / stop again / source failure / disk full / broken ffmpeg /
//! quit / kill / save / recover / discard. After every single step the invariants must hold:
//!
//! - never two live sessions, and never stuck in `starting` or `finishing`;
//! - no capture file holding audio disappears before `complete_recording` or `discard_recording`;
//! - a stop that takes produces exactly one `record_finish` or `record_error`; a repeated stop
//!   produces nothing; a session gets at most one non-recovered `record_finish`;
//! - a delivered file exists;
//! - nothing panics.

use super::support::*;
use crate::recorder::engine::{LiveInfo, Phase, SourceSpec};
use crate::recorder::io::Fs;
use crate::recorder::live::{SessionWriter, SourceFailure};
use crate::recorder::manifest::{Manifest, Role, SessionState, MIXED_FILE};
use crate::recorder::status::Event;
use crate::recorder::wav::{self, SampleFormat};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Small formats keep a seed fast: 10 ms is 80 frames.
fn specs(rng: &mut Rng) -> Vec<SourceSpec> {
    let mic = spec(Role::Mic, "Model Microphone", 8_000, 1, SampleFormat::I16);
    let system = spec(Role::System, "Model Speakers", 8_000, 2, SampleFormat::F32);
    match rng.below(4) {
        0 => vec![mic],
        1 => vec![system],
        2 => vec![mic, system],
        _ => vec![mic.clone(), system, mic],
    }
}

#[derive(Default)]
struct Track {
    /// Capture files that held audio the last time we looked.
    audio_files: BTreeSet<PathBuf>,
    /// `complete_recording` or `discard_recording` succeeded.
    released: bool,
    live_finishes: usize,
}

struct Model {
    world: World,
    rng: Rng,
    live: Option<(LiveInfo, SessionWriter, Vec<SourceSpec>)>,
    sessions: BTreeMap<String, Track>,
    seed: u64,
    step: usize,
    trail: Vec<String>,
}

impl Model {
    fn new(seed: u64) -> Self {
        Self {
            world: World::new(),
            rng: Rng::new(seed),
            live: None,
            sessions: BTreeMap::new(),
            seed,
            step: 0,
            trail: Vec::new(),
        }
    }

    fn context(&self) -> String {
        format!("seed {} step {}: {}", self.seed, self.step, self.trail.join(" → "))
    }

    /// Note which capture files hold audio now; they must outlive everything but a save or discard.
    fn snapshot(&mut self, id: &str) {
        let dir = root().join(id);
        let track = self.sessions.entry(id.to_string()).or_default();
        for path in self.world.fs.paths() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.starts_with(&dir)
                && name.ends_with(".wav")
                && name != MIXED_FILE
                && self.world.fs.len(&path).unwrap_or(0) > wav::HEADER_LEN + 8
            {
                track.audio_files.insert(path);
            }
        }
    }

    fn known_id(&mut self) -> Option<String> {
        if self.sessions.is_empty() {
            return None;
        }
        let index = self.rng.below(self.sessions.len() as u64) as usize;
        self.sessions.keys().nth(index).cloned()
    }

    fn start(&mut self) {
        let wanted = specs(&mut self.rng);
        if self.world.engine.reserve().is_err() {
            assert!(self.live.is_some(), "{}: refused while idle", self.context());
            return;
        }
        assert!(self.live.is_none(), "{}: two live sessions", self.context());
        match self.rng.below(10) {
            // A device failed to open before anything was created.
            0 => self.world.engine.cancel(),
            // A stream failed to start after the files were created.
            1 => {
                if let Ok((info, writer)) = self.world.engine.begin(None, false, &wanted) {
                    self.world.engine.abort(writer);
                    assert!(!self.world.fs.exists(&root().join(&info.id)), "{}", self.context());
                }
            }
            _ => {
                let name = self.rng.chance(30).then(|| "Standup".to_string());
                // Fails when the disk is full: then nothing may be left and the recorder is idle.
                if let Ok((info, writer)) = self.world.engine.begin(name, false, &wanted) {
                    self.sessions.entry(info.id.clone()).or_default();
                    self.live = Some((info, writer, wanted));
                }
            }
        }
    }

    fn feed(&mut self) {
        let steps = 1 + self.rng.below(40);
        let gap = self.rng.chance(15);
        if self.rng.chance(20) {
            // Pause or resume, whichever: with nothing recording, or a second time, it is nothing.
            let paused = self.rng.chance(50);
            let before = self.world.engine.progress();
            let took = self.world.engine.set_paused(paused);
            assert_eq!(
                took,
                self.live.is_some() && before.0.is_some() != paused,
                "{}",
                self.context()
            );
            assert_eq!(
                self.world.engine.progress().0.is_some(),
                self.live.is_some() && paused,
                "{}",
                self.context()
            );
        }
        let Some((info, writer, wanted)) = self.live.as_mut() else {
            return;
        };
        for step in 0..steps {
            let now = self.world.clock.advance(10 * MS);
            for (index, source) in wanted.iter().enumerate() {
                // Now and then the last source delivers nothing for a while.
                if gap && index + 1 == wanted.len() && wanted.len() > 1 {
                    continue;
                }
                writer.push(index, now, &tone(&source.format, 80), 0.2);
            }
            if step % 5 == 4 {
                writer.tick(now);
            }
        }
        if gap {
            let now = self.world.clock.advance(self.rng.below(3000) * MS);
            writer.tick(now);
        }
        let id = info.id.clone();
        self.snapshot(&id);
    }

    fn stop(&mut self) {
        let took = self.world.engine.request_stop();
        assert_eq!(
            took,
            self.live.is_some(),
            "{}: stop took iff something was recording",
            self.context()
        );
        let Some((info, writer, _)) = self.live.take() else {
            assert!(
                self.world.log.take().is_empty(),
                "{}: a stop with nothing recording is silent",
                self.context()
            );
            return;
        };
        self.snapshot(&info.id);
        // The writer thread notices the state and finishes.
        self.world.engine.finish_live(writer, self.world.clock.now_ns());
        let events = self.world.log.take();
        let outcomes: Vec<&Event> = events
            .iter()
            .filter(|event| matches!(event, Event::Finish(_) | Event::Error { .. }))
            .collect();
        assert_eq!(outcomes.len(), 1, "{}: one outcome per stop, got {events:?}", self.context());
        match outcomes[0] {
            Event::Finish(payload) => {
                assert_eq!(payload.session_id, info.id, "{}", self.context());
                assert!(!payload.recovered, "{}", self.context());
                assert!(self.world.fs.exists(&PathBuf::from(&payload.path)), "{}", self.context());
                let track = self.sessions.get_mut(&info.id).unwrap();
                track.live_finishes += 1;
                let live_finishes = track.live_finishes;
                assert_eq!(live_finishes, 1, "{}", self.context());
            }
            Event::Error { session_id, .. } => assert_eq!(session_id, &info.id, "{}", self.context()),
            _ => unreachable!(),
        }
        // A second and a third stop, as from a double click and the shortcut.
        for _ in 0..self.rng.below(3) {
            assert!(!self.world.engine.request_stop(), "{}", self.context());
            assert!(self.world.log.take().is_empty(), "{}", self.context());
        }
    }

    /// Quit (writers finalised) or kill (nothing finalised), then the next launch.
    fn relaunch(&mut self, graceful: bool) {
        if let Some((info, writer, _)) = self.live.take() {
            self.snapshot(&info.id);
            if graceful {
                self.world.engine.park_live(writer, self.world.clock.now_ns());
                assert_eq!(self.world.engine.current(), Phase::Idle, "{}", self.context());
            } else {
                drop(writer);
            }
        }
        assert!(self.world.log.take().is_empty(), "{}: quitting emits nothing", self.context());
        self.world.fs.set_full(None);
        self.world = self.world.relaunch();
        self.world.clock.advance(SEC);
    }

    fn recover(&mut self) {
        let listed = self.world.engine.interrupted();
        let live_id = self.live.as_ref().map(|(info, _, _)| info.id.clone());
        for found in &listed {
            assert_ne!(
                Some(&found.session_id),
                live_id.as_ref(),
                "{}: the live session is never listed",
                self.context()
            );
            assert!(found.duration_ms > 0, "{}", self.context());
        }
        let id = if self.rng.chance(80) && !listed.is_empty() {
            Some(listed[self.rng.below(listed.len() as u64) as usize].session_id.clone())
        } else {
            self.known_id()
        };
        let Some(id) = id else { return };
        let result = self.world.engine.recover(&id);
        let events = self.world.log.take();
        let outcomes: Vec<&Event> = events
            .iter()
            .filter(|event| matches!(event, Event::Finish(_) | Event::Error { .. }))
            .collect();
        match result {
            Ok(()) => {
                assert_eq!(
                    outcomes.len(),
                    1,
                    "{}: one outcome per recovery, got {events:?}",
                    self.context()
                );
                if let Event::Finish(payload) = outcomes[0] {
                    assert!(payload.recovered, "{}", self.context());
                    assert_eq!(payload.session_id, id, "{}", self.context());
                    assert!(self.world.fs.exists(&PathBuf::from(&payload.path)), "{}", self.context());
                }
            }
            Err(_) => assert!(events.is_empty(), "{}: a refused recovery is silent", self.context()),
        }
    }

    fn release(&mut self, save: bool) {
        let Some(id) = self.known_id() else { return };
        let is_live = self.live.as_ref().is_some_and(|(info, _, _)| info.id == id);
        let state = Manifest::load(&self.world.fs, &root().join(&id)).map(|manifest| manifest.state);
        let result = if save {
            self.world.engine.complete(&id)
        } else {
            self.world.engine.discard(&id)
        };
        if is_live {
            assert!(
                result.is_err(),
                "{}: the live session cannot be saved or discarded",
                self.context()
            );
            return;
        }
        if save && matches!(state, Ok(SessionState::Recording | SessionState::Stopped)) {
            assert!(
                result.is_err(),
                "{}: an unfinished session cannot have been saved",
                self.context()
            );
            return;
        }
        // The caller gave the audio up (or says the project has it).
        if result.is_ok() {
            self.sessions.get_mut(&id).unwrap().released = true;
        }
    }

    fn check(&self) {
        let phase = self.world.engine.current();
        match (&phase, &self.live) {
            (Phase::Idle, None) => {}
            (Phase::Recording(info), Some((live, _, _))) => assert_eq!(info, live, "{}", self.context()),
            _ => panic!("{}: phase {phase:?} with live={}", self.context(), self.live.is_some()),
        }
        for (id, track) in &self.sessions {
            if track.released {
                continue;
            }
            for path in &track.audio_files {
                assert!(
                    self.world.fs.exists(path),
                    "{}: {} of session {id} was deleted before the project was saved",
                    self.context(),
                    path.display()
                );
            }
        }
    }

    fn run(&mut self, steps: usize) {
        for step in 0..steps {
            self.step = step;
            let (name, action): (&str, fn(&mut Model)) = match self.rng.below(100) {
                0..=17 => ("start", Model::start),
                18..=42 => ("feed", Model::feed),
                43..=58 => ("stop", Model::stop),
                59..=63 => ("lose-source", |model| {
                    let lost = model.rng.below(3) as usize;
                    let failure = if model.rng.chance(50) {
                        SourceFailure::DeviceLost
                    } else {
                        SourceFailure::Stream
                    };
                    if let Some((_, writer, _)) = model.live.as_mut() {
                        writer.source_error(lost, failure, "simulated");
                    }
                }),
                64..=68 => ("disk-full", |model| {
                    let marker = ["", "system-", "mic-", "mixed"][model.rng.below(4) as usize];
                    model.world.fs.set_full(Some(marker));
                }),
                69..=73 => ("disk-free", |model| model.world.fs.set_full(None)),
                74..=78 => ("ffmpeg", |model| {
                    let mode =
                        [MixMode::Works, MixMode::Fails, MixMode::FailsToMerge, MixMode::Truncates][model.rng.below(4) as usize];
                    model.world.mixer.set(mode);
                }),
                79..=82 => ("quit", |model| model.relaunch(true)),
                83..=86 => ("kill", |model| model.relaunch(false)),
                87..=92 => ("recover", Model::recover),
                93..=96 => ("save", |model| model.release(true)),
                _ => ("discard", |model| model.release(false)),
            };
            self.trail.push(name.to_string());
            action(self);
            self.check();
        }
    }
}

#[test]
fn random_event_sequences_keep_the_invariants() {
    let mut finished = 0usize;
    let mut started = 0usize;
    for seed in 1..=3000u64 {
        let mut model = Model::new(seed);
        model.run(60);
        started += model.sessions.len();
        finished += model.sessions.values().map(|track| track.live_finishes).sum::<usize>();
    }
    // The sequences really exercise the recorder, not just refuse things.
    assert!(started > 6000, "{started}");
    assert!(finished > 2000, "{finished}");
}
