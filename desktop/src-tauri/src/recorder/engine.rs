//! The recorder's state machine and every operation on session folders, with no audio API and
//! no Tauri in sight: the app wires cpal streams and events to it, tests wire fakes.
//!
//! One session at a time: `Idle → Starting → Recording → Finishing → Idle`. Stop only flips
//! `Recording` to `Finishing`; whoever owns the session's writer then calls [`Engine::finish_live`].
//! A pause is not a phase: a paused session is still `Recording`, and stops, quits and crashes
//! like any other. Only its clock stands still ([`PauseClock`]).

use super::finish::{finish_session, FinishError, Mixer};
use super::io::{Clock, Fs};
use super::live::SessionWriter;
use super::manifest::{Manifest, ManifestSource, Role, SessionState, MANIFEST_VERSION};
use super::pause::PauseClock;
use super::session;
use super::status::{Event, Events, InterruptedRecording, Stage};
use super::wav::WavFormat;
use super::writer::WriterConfig;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Clone)]
pub struct SourceSpec {
    pub role: Role,
    pub device_name: String,
    pub device_id: String,
    pub format: WavFormat,
    /// False when the source's server buffers for a late client, so that an arrival gap is
    /// never lost audio (PulseAudio, PipeWire).
    pub fill_gaps: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveInfo {
    pub id: String,
    pub started_at: String,
    pub ephemeral: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    Starting,
    Recording(LiveInfo),
    Finishing(LiveInfo),
}

pub struct Engine {
    pub fs: Arc<dyn Fs>,
    pub clock: Arc<dyn Clock>,
    pub mixer: Arc<dyn Mixer>,
    pub events: Arc<dyn Events>,
    pub root: PathBuf,
    pub cfg: WriterConfig,
    pub app_version: String,
    phase: Mutex<Phase>,
    /// A Stop that arrived while the session was still `Starting`: honoured the moment the
    /// start completes. Only read and written with `phase` locked.
    stop_pending: AtomicBool,
    /// The pauses of the live session; its writer reads them. A new session starts a new one.
    pauses: Arc<Mutex<PauseClock>>,
    /// Sessions this process started or recovered: its own business until the next launch.
    own: Mutex<HashSet<String>>,
    /// Sessions being recovered, saved or discarded right now.
    busy: Mutex<HashSet<String>>,
}

/// Puts the phase back to `Idle` when a finish ends, however it ends.
struct IdleOnDrop<'a>(&'a Engine);

impl Drop for IdleOnDrop<'_> {
    fn drop(&mut self) {
        *self.0.phase() = Phase::Idle;
    }
}

struct BusyGuard<'a>(&'a Engine, String);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        lock(&self.0.busy).remove(&self.1);
    }
}

/// A poisoned lock only means another thread panicked; the data is a plain enum or set.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Engine {
    pub fn new(
        fs: Arc<dyn Fs>,
        clock: Arc<dyn Clock>,
        mixer: Arc<dyn Mixer>,
        events: Arc<dyn Events>,
        root: PathBuf,
        app_version: String,
    ) -> Self {
        Self {
            fs,
            clock,
            mixer,
            events,
            root,
            cfg: WriterConfig::default(),
            app_version,
            phase: Mutex::new(Phase::Idle),
            stop_pending: AtomicBool::new(false),
            pauses: Arc::default(),
            own: Mutex::new(HashSet::new()),
            busy: Mutex::new(HashSet::new()),
        }
    }

    fn phase(&self) -> MutexGuard<'_, Phase> {
        lock(&self.phase)
    }

    pub fn current(&self) -> Phase {
        self.phase().clone()
    }

    fn live_id(&self) -> Option<String> {
        match &*self.phase() {
            Phase::Recording(info) | Phase::Finishing(info) => Some(info.id.clone()),
            _ => None,
        }
    }

    fn dir(&self, id: &str) -> Result<PathBuf, String> {
        if !session::is_valid_id(id) {
            return Err(format!("Not a recording session id: {id:?}"));
        }
        Ok(self.root.join(id))
    }

    /// Step one of a start: claim the recorder. Fails while a session is recording or finishing.
    pub fn reserve(&self) -> Result<(), String> {
        let mut phase = self.phase();
        match &*phase {
            Phase::Idle => {
                *phase = Phase::Starting;
                self.stop_pending.store(false, Ordering::SeqCst);
                Ok(())
            }
            Phase::Starting | Phase::Recording(_) => Err("A recording is already in progress".to_string()),
            Phase::Finishing(_) => Err("The previous recording is still being saved".to_string()),
        }
    }

    /// Give the claim back: a device failed to open before anything was created.
    pub fn cancel(&self) {
        let mut phase = self.phase();
        if *phase == Phase::Starting {
            *phase = Phase::Idle;
        }
    }

    /// Step two: create the session folder, manifest and writers. Needs a prior [`reserve`];
    /// on an error nothing is left on disk and the recorder is idle again.
    ///
    /// If a Stop arrived while the devices were opening, the session starts out `Finishing`:
    /// its writer thread goes straight to [`finish_live`](Engine::finish_live).
    ///
    /// [`reserve`]: Engine::reserve
    pub fn begin(
        &self,
        name: Option<String>,
        ephemeral: bool,
        specs: &[SourceSpec],
    ) -> Result<(LiveInfo, SessionWriter), String> {
        if *self.phase() != Phase::Starting {
            return Err("The recorder was not reserved for this start".to_string());
        }
        let result = self.create_session(name, ephemeral, specs);
        let mut phase = self.phase();
        match result {
            Ok((info, writer)) => {
                lock(&self.own).insert(info.id.clone());
                *phase = if self.stop_pending.swap(false, Ordering::SeqCst) {
                    Phase::Finishing(info.clone())
                } else {
                    Phase::Recording(info.clone())
                };
                Ok((info, writer))
            }
            Err(error) => {
                *phase = Phase::Idle;
                Err(error)
            }
        }
    }

    fn create_session(
        &self,
        name: Option<String>,
        ephemeral: bool,
        specs: &[SourceSpec],
    ) -> Result<(LiveInfo, SessionWriter), String> {
        if specs.is_empty() {
            return Err("At least one audio device is required".to_string());
        }
        self.fs
            .create_dir_all(&self.root)
            .map_err(|error| format!("Could not create the recordings folder: {error}"))?;
        if ephemeral {
            // The previous dictation was transcribed long ago; its capture can go.
            let own_live = self.live_id();
            session::remove_ephemeral(self.fs.as_ref(), &self.root, &|id| Some(id) == own_live.as_deref());
        }
        let start = self.clock.wall();
        let salt = self.clock.now_ns() ^ (start.timestamp_subsec_nanos() as u64) << 20;
        let id = (0..64u64)
            .map(|attempt| session::session_id(&start, salt.wrapping_add(attempt)))
            .find(|id| !self.fs.exists(&self.root.join(id)))
            .ok_or_else(|| "Could not name the recording session".to_string())?;
        let mut sources = Vec::new();
        for spec in specs {
            let same_role = sources
                .iter()
                .filter(|source: &&ManifestSource| source.role == spec.role)
                .count();
            let prefix = match same_role {
                0 => spec.role.label().to_string(),
                n => format!("{}{}", spec.role.label(), n + 1),
            };
            sources.push(ManifestSource {
                role: spec.role,
                prefix,
                device_name: spec.device_name.clone(),
                device_id: spec.device_id.clone(),
                sample_rate: spec.format.sample_rate,
                channels: spec.format.channels,
                sample_format: spec.format.sample_format,
                segments: Vec::new(),
                gap_fill: spec.fill_gaps,
                first_sample_at: None,
                first_sample_offset_ms: None,
                frames: None,
                filled_frames: None,
                dropped_frames: None,
                peak: None,
                failed: None,
            });
        }
        let manifest = Manifest {
            version: MANIFEST_VERSION,
            app_version: self.app_version.clone(),
            session_id: id.clone(),
            started_at: start.to_rfc3339(),
            name: name.map(|name| name.trim().to_string()).filter(|name| !name.is_empty()),
            state: SessionState::Recording,
            ephemeral,
            sources,
            duration_ms: None,
            warning: None,
            sources_kept: false,
        };
        let info = LiveInfo {
            id: id.clone(),
            started_at: manifest.started_at.clone(),
            ephemeral,
        };
        let started_ns = self.clock.now_ns();
        *lock(&self.pauses) = PauseClock::new(started_ns);
        let writer = SessionWriter::create(
            self.fs.clone(),
            &self.root.join(&id),
            manifest,
            &self.cfg,
            self.pauses.clone(),
            started_ns,
        )
        .map_err(|error| format!("Could not create the recording files: {error}"))?;
        Ok((info, writer))
    }

    /// A stream failed to start after [`begin`]: remove the folder, back to idle.
    ///
    /// [`begin`]: Engine::begin
    pub fn abort(&self, writer: SessionWriter) {
        let dir = writer.dir().to_path_buf();
        drop(writer);
        self.fs.remove_dir_all(&dir).ok();
        *self.phase() = Phase::Idle;
    }

    /// The writer thread died: nothing is recording any more, whatever the phase said.
    pub fn force_idle(&self) {
        *self.phase() = Phase::Idle;
    }

    /// Stop. True when this call turned a recording into a finishing one; every later call is
    /// a no-op. A Stop during `Starting` (a key tapped faster than the device opens) returns
    /// false too, but is remembered: the session finishes as soon as its start completes.
    pub fn request_stop(&self) -> bool {
        let mut phase = self.phase();
        match &*phase {
            Phase::Recording(info) => {
                *phase = Phase::Finishing(info.clone());
                true
            }
            Phase::Starting => {
                self.stop_pending.store(true, Ordering::SeqCst);
                false
            }
            _ => false,
        }
    }

    /// Pause or resume the live recording, as of now. True when that changed anything: asking for
    /// what already is, or while nothing is being recorded, does nothing. A dictation is never
    /// paused.
    pub fn set_paused(&self, paused: bool) -> bool {
        let phase = self.phase();
        if !matches!(&*phase, Phase::Recording(info) if !info.ephemeral) {
            return false;
        }
        // The instant is read under the lock the writer reads the pauses under: no buffer that
        // arrives after it can have been judged before it.
        let mut pauses = lock(&self.pauses);
        let now_ns = self.clock.now_ns();
        if paused {
            pauses.pause(now_ns)
        } else {
            pauses.resume(now_ns)
        }
    }

    /// How long the live recording has been paused, if it is, and how much it has recorded. In
    /// milliseconds.
    pub fn progress(&self) -> (Option<u64>, u64) {
        let recording = matches!(&*self.phase(), Phase::Recording(_));
        let pauses = lock(&self.pauses);
        let now_ns = self.clock.now_ns();
        (
            pauses.paused_ms(now_ns).filter(|_| recording),
            pauses.elapsed_ns(now_ns) / 1_000_000,
        )
    }

    /// Finalise the writers and produce the file. Emits `record_processing`, then exactly one of
    /// `record_finish` / `record_error`, and always leaves the recorder idle. The recorder is
    /// idle before the last event goes out, so a listener may start the next recording at once.
    pub fn finish_live(&self, writer: SessionWriter, now_ns: u64) {
        // Also reached without a stop request, when every stream went away by itself.
        self.request_stop();
        let idle = IdleOnDrop(self);
        let id = writer.session_id().to_string();
        let dir = writer.dir().to_path_buf();
        self.emit_stage(&id, Stage::Finalizing);
        writer.finalize(now_ns);
        let outcome = self.finish_dir(&id, &dir, false);
        drop(idle);
        self.events.emit(outcome);
    }

    /// The app is exiting: finalise the writers and leave the session for the next launch.
    pub fn park_live(&self, writer: SessionWriter, now_ns: u64) {
        let _idle = IdleOnDrop(self);
        writer.finalize(now_ns);
    }

    fn emit_stage(&self, id: &str, stage: Stage) {
        self.events.emit(Event::Processing {
            session_id: id.to_string(),
            stage,
        });
    }

    /// Run the finish and say how it ended; the caller emits that.
    fn finish_dir(&self, id: &str, dir: &Path, recovered: bool) -> Event {
        // The live path already announced `finalizing`.
        let progress = |stage: Stage| {
            if recovered || stage != Stage::Finalizing {
                self.emit_stage(id, stage);
            }
        };
        match finish_session(self.fs.as_ref(), self.mixer.as_ref(), dir, recovered, &progress) {
            Ok(payload) => Event::Finish(payload),
            Err(FinishError::NoAudio) => {
                self.fs.remove_dir_all(dir).ok();
                Event::Error {
                    session_id: id.to_string(),
                    message: "Recording stopped without any captured audio".to_string(),
                }
            }
            Err(FinishError::Failed(message)) => Event::Error {
                session_id: id.to_string(),
                message,
            },
        }
    }

    /// Claim a session that is not the live one for a save, recovery or discard.
    fn claim(&self, id: &str) -> Result<(PathBuf, BusyGuard<'_>), String> {
        let dir = self.dir(id)?;
        if self.live_id().as_deref() == Some(id) {
            return Err("That recording is still in progress".to_string());
        }
        if !lock(&self.busy).insert(id.to_string()) {
            return Err("That recording is already being processed".to_string());
        }
        Ok((dir, BusyGuard(self, id.to_string())))
    }

    /// The project is saved: only now do the raw captures go, unless the delivered file holds
    /// less than they do (`sourcesKept`): then they stay, and the session is marked `kept`.
    pub fn complete(&self, id: &str) -> Result<(), String> {
        let (dir, _busy) = self.claim(id)?;
        if !self.fs.exists(&dir) {
            return Ok(());
        }
        let state = Manifest::load(self.fs.as_ref(), &dir).map(|manifest| manifest.state);
        if matches!(state, Ok(SessionState::Kept)) {
            // Saved before; its captures stay where they are.
            return Ok(());
        }
        if !matches!(state, Ok(SessionState::Mixed | SessionState::Saved)) {
            return Err("That recording has not been finished yet".to_string());
        }
        session::complete(self.fs.as_ref(), &dir).map_err(|error| format!("Could not remove the raw recording: {error}"))
    }

    pub fn discard(&self, id: &str) -> Result<(), String> {
        let (dir, _busy) = self.claim(id)?;
        session::discard(self.fs.as_ref(), &dir).map_err(|error| format!("Could not remove the recording: {error}"))
    }

    /// Sessions an earlier run left unsaved. Tidies folders that no longer matter.
    pub fn interrupted(&self) -> Vec<InterruptedRecording> {
        let own = lock(&self.own).clone();
        let busy = lock(&self.busy).clone();
        session::interrupted(self.fs.as_ref(), &self.root, &|id| own.contains(id) || busy.contains(id))
    }

    /// Repair and finish a session from an earlier run. Blocks while ffmpeg runs; emits
    /// `record_processing`, then `record_finish` with `recovered: true` (or `record_error`).
    pub fn recover(&self, id: &str) -> Result<(), String> {
        let (dir, _busy) = self.claim(id)?;
        let manifest = session::load(self.fs.as_ref(), &dir).map_err(|_| "That recording no longer exists".to_string())?;
        if matches!(manifest.state, SessionState::Saved | SessionState::Kept) {
            return Err("That recording was already saved".to_string());
        }
        // From here on it is this run's session: a second scan must not offer it again.
        lock(&self.own).insert(id.to_string());
        let outcome = self.finish_dir(id, &dir, true);
        self.events.emit(outcome);
        Ok(())
    }
}
