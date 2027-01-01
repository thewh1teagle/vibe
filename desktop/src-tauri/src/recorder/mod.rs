//! Recording: capture every source to its own crash-safe files, mix them at Stop.
//!
//! - `engine`, `live`, `pause`, `gate`, `writer`, `finish`, `session`, `manifest`, `wav`, `status`,
//!   `io`: the core.
//!   No audio API and no Tauri in them; they run against a fake clock and filesystem in tests.
//! - `capture`: the cpal streams. `mic_fallback`: what to try when a microphone does not open.
//!   `linux`: what a PulseAudio/PipeWire server offers.
//! - this file: the Tauri side — managed state, commands, events, the session's writer thread.
//!
//! A session lives in `<app_local_data_dir>/recordings/<id>/` until the project is saved.

pub mod capture;
pub mod engine;
pub mod finish;
pub mod gate;
pub mod io;
// Compiled for tests everywhere, so its logic is checked on the machines that build it.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod linux;
pub mod live;
pub mod manifest;
pub mod mic_fallback;
pub mod pause;
pub mod session;
pub mod status;
pub mod wav;
pub mod writer;

#[cfg(test)]
mod tests;

use crate::cmd::audio::{AudioDevice, StartRecordOutcome};
use crate::error::CommandResult;
use capture::{Msg, StreamHandle};
use engine::{Engine, LiveInfo, Phase};
use eyre::{eyre, Result};
use io::{Clock, RealClock, RealFs};
use live::{Chunk, SessionWriter};
use serde::Serialize;
use status::{Event, Events, InterruptedRecording, SourceStatus};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Listener, Manager};

const RECORDINGS_FOLDER: &str = "recordings";
/// How often the writer thread wakes without audio: gap fill, header flushes, the stop check.
const TICK: Duration = Duration::from_millis(50);
/// At most ~10 `record_status` / `record_level` events per second reach the webview.
const STATUS_INTERVAL_NS: u64 = 100_000_000;
/// Queued buffers written per loop turn, so a stop is still noticed under a flood.
const MAX_BATCH: usize = 4096;
/// How long Stop waits, at most, for a sound server to hand over what it captured before it.
const TAIL_WAIT: Duration = Duration::from_millis(2500);
/// How long quitting waits for the writers to be finalised (or a running mix to end).
const EXIT_WAIT: Duration = Duration::from_secs(3);

struct LiveHandle {
    id: String,
    wake: Sender<Msg>,
    done: Receiver<()>,
}

pub struct Recorder {
    engine: Arc<Engine>,
    clock: Arc<RealClock>,
    live: Mutex<Option<LiveHandle>>,
    last_status: Mutex<Vec<SourceStatus>>,
    exiting: AtomicBool,
    stop_listener: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct TauriEvents(AppHandle);

impl Events for TauriEvents {
    fn emit(&self, event: Event) {
        let app = &self.0;
        let sent = match event {
            Event::Status {
                session_id,
                elapsed_ms,
                paused_ms,
                sources,
            } => {
                // The pre-3.4 meter event: the loudest source, to the main window.
                let level = sources.iter().map(|source| source.level).fold(0.0f32, f32::max);
                app.emit_to("main", "record_level", level.clamp(0.0, 1.0)).ok();
                app.emit(
                    "record_status",
                    serde_json::json!({ "sessionId": session_id, "elapsedMs": elapsed_ms, "paused": paused_ms.is_some(), "pausedMs": paused_ms, "sources": sources }),
                )
            }
            Event::Warning { session_id, warning } => {
                tracing::warn!("recording {session_id}: {:?} {}", warning.kind, warning.message);
                app.emit(
                    "record_warning",
                    serde_json::json!({
                        "sessionId": session_id,
                        "role": warning.role,
                        "kind": warning.kind,
                        "message": warning.message,
                    }),
                )
            }
            Event::Processing { session_id, stage } => {
                tracing::debug!("recording {session_id}: {stage:?}");
                app.emit(
                    "record_processing",
                    serde_json::json!({ "sessionId": session_id, "stage": stage }),
                )
            }
            Event::Finish(payload) => {
                tracing::debug!("Emitting record_finish event for {}", payload.session_id);
                if let Some(warning) = &payload.warning {
                    tracing::warn!("recording {}: {warning}", payload.session_id);
                }
                if !payload.recovered {
                    // A recording this process made just finished: the one thing that lets `type_text` run.
                    crate::cmd::app::recording_finished();
                }
                app.emit("record_finish", payload)
            }
            Event::Error { session_id, message } => {
                tracing::error!("recording {session_id}: {message}");
                app.emit(
                    "record_error",
                    serde_json::json!({ "sessionId": session_id, "message": message }),
                )
            }
        };
        if let Err(error) = sent {
            tracing::error!("could not emit a recorder event: {error:?}");
        }
    }
}

struct FfmpegMixer(AppHandle);

impl finish::Mixer for FfmpegMixer {
    fn render(&self, inputs: &[finish::MixInput], out: &Path) -> std::result::Result<(), String> {
        let ffmpeg = crate::ffmpeg::recording_ffmpeg_path(&self.0).ok_or_else(|| "ffmpeg not found".to_string())?;
        tracing::debug!("ffmpeg path is {}", ffmpeg.display());
        let sources: Vec<crate::ffmpeg::MixSource> = inputs
            .iter()
            .map(|input| crate::ffmpeg::MixSource {
                segments: input.segments.clone(),
                delay_ms: input.delay_ms,
            })
            .collect();
        crate::ffmpeg::render_mix(&ffmpeg, &sources, out).map_err(|error| format!("{error:#}"))
    }
}

/// The recorder, created on first use.
fn recorder(app: &AppHandle) -> Arc<Recorder> {
    if let Some(state) = app.try_state::<Arc<Recorder>>() {
        return state.inner().clone();
    }
    let root = app
        .path()
        .app_local_data_dir()
        .unwrap_or_else(|error| {
            tracing::error!("no app local data dir, recording into the staging folder: {error}");
            crate::ffmpeg::get_vibe_temp_folder()
        })
        .join(RECORDINGS_FOLDER);
    let clock = Arc::new(RealClock::new());
    let engine = Engine::new(
        Arc::new(RealFs),
        clock.clone(),
        Arc::new(FfmpegMixer(app.clone())),
        Arc::new(TauriEvents(app.clone())),
        root,
        app.package_info().version.to_string(),
    );
    // `manage` keeps the first one if two callers raced.
    app.manage(Arc::new(Recorder {
        engine: Arc::new(engine),
        clock,
        live: Mutex::new(None),
        last_status: Mutex::new(Vec::new()),
        exiting: AtomicBool::new(false),
        stop_listener: AtomicBool::new(false),
    }));
    app.state::<Arc<Recorder>>().inner().clone()
}

/// Gives the reservation back if the start does not get as far as `Engine::begin`.
struct Reservation<'a>(&'a Engine);

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn source_label(device: &AudioDevice) -> &'static str {
    if device.is_input {
        "microphone"
    } else {
        "system audio"
    }
}

/// Start a session. Every device opens or nothing starts: on a failure the streams opened so
/// far are dropped, the session folder is removed, and the error names the source.
pub fn start(
    app: &AppHandle,
    devices: Vec<AudioDevice>,
    recording_name: Option<String>,
    ephemeral: bool,
) -> Result<StartRecordOutcome> {
    if devices.is_empty() {
        return Err(eyre!("At least one audio device is required"));
    }
    let recorder = recorder(app);
    listen_for_legacy_stop(app, &recorder);
    let engine = recorder.engine.clone();
    engine.reserve().map_err(|message| eyre!(message))?;
    let reservation = Reservation(&engine);

    let host = cpal::default_host();
    let mut outcome = StartRecordOutcome::default();
    let (tx, rx) = mpsc::channel();
    let mut streams = Vec::new();
    let mut specs: Vec<engine::SourceSpec> = Vec::new();
    for (index, device) in devices.iter().enumerate() {
        let sink = capture::Sink {
            source: index,
            tx: tx.clone(),
            clock: recorder.clock.clone(),
        };
        let source = capture::open(&host, device, &sink)
            .map_err(|error| eyre!("Could not open the {} \"{}\": {error:#}", source_label(device), device.name))?;
        outcome.device_fallbacks.extend(source.fallback);
        streams.push(source.stream);
        specs.push(source.spec);
    }

    let name = recording_name
        .as_deref()
        .map(crate::cmd::files::sanitize_filename_stem)
        .filter(|name| !name.is_empty());
    let (info, writer) = engine.begin(name, ephemeral, &specs).map_err(|message| eyre!(message))?;
    drop(reservation);

    // Only now does audio flow: the session has to exist before its first buffer.
    for (index, device) in devices.iter().enumerate() {
        if let Err(error) = streams[index].play() {
            drop(streams);
            engine.abort(writer);
            return Err(eyre!(
                "Could not start the {} \"{}\": {error:#}",
                source_label(device),
                specs[index].device_name
            ));
        }
    }

    let (done_tx, done_rx) = mpsc::channel();
    *lock(&recorder.live) = Some(LiveHandle {
        id: info.id.clone(),
        wake: tx,
        done: done_rx,
    });
    let session = Session {
        app: app.clone(),
        recorder: recorder.clone(),
        info: info.clone(),
    };
    // Before the writer thread exists: it is the one that says "stopped" and hides the indicator
    // again, and a Stop may already be waiting for it (one that arrived while the devices opened).
    crate::meeting_prompt::recording_started(app);
    let shows_indicator = !ephemeral && matches!(engine.current(), Phase::Recording(_));
    if shows_indicator {
        crate::recording_indicator::recording_started(app);
    }
    let spawned = std::thread::Builder::new()
        .name("recorder".into())
        .spawn(move || session.run(writer, rx, streams, done_tx));
    if let Err(error) = spawned {
        // The closure, and with it the streams and the writer, is already dropped.
        lock(&recorder.live).take();
        engine.force_idle();
        crate::meeting_prompt::recording_stopped(app);
        if shows_indicator {
            crate::recording_indicator::recording_finished(app);
        }
        return Err(eyre!("Could not start the recorder thread: {error}"));
    }

    tracing::info!("recording {} started ({} source(s))", info.id, specs.len());
    Ok(outcome)
}

/// Stop the live recording. Only flips the state and wakes the writer thread; a repeated stop
/// (a double click, the button and the shortcut together) does nothing.
pub fn stop(app: &AppHandle) {
    let recorder = recorder(app);
    if !recorder.engine.request_stop() {
        // Nothing to wake. If a start is under way the engine remembered the stop, and the
        // session finishes as soon as it exists.
        tracing::debug!("stop requested while nothing is recording");
        return;
    }
    tracing::debug!("stop requested");
    if let Some(live) = lock(&recorder.live).as_ref() {
        live.wake.send(Msg::Wake).ok();
    };
}

/// Pause or resume the live recording and return the state that results, which the caller shows:
/// the recorder owns it, and a repeated or late request changes nothing.
fn set_paused(app: &AppHandle, paused: bool) -> RecordingState {
    let recorder = recorder(app);
    if recorder.engine.set_paused(paused) {
        tracing::info!("recording {}", if paused { "paused" } else { "resumed" });
        // The writer thread brings the files up to date and tells every window.
        if let Some(live) = lock(&recorder.live).as_ref() {
            live.wake.send(Msg::Wake).ok();
        }
    }
    current_state(&recorder)
}

/// The pre-3.4 way to stop: the `stop_record` event. Registered once, for the app's lifetime.
fn listen_for_legacy_stop(app: &AppHandle, recorder: &Recorder) {
    if recorder.stop_listener.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    app.listen("stop_record", move |_event| stop(&handle));
}

/// The app is quitting: stop the streams, finalise the writers and leave the session for the
/// next launch to recover. Returns within `EXIT_WAIT`; safe to call more than once.
pub fn flush_on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<Arc<Recorder>>() else {
        return;
    };
    let recorder = state.inner();
    recorder.exiting.store(true, Ordering::SeqCst);
    let Some(live) = lock(&recorder.live).take() else {
        return;
    };
    tracing::info!("quitting with recording {} in progress; flushing it", live.id);
    live.wake.send(Msg::Wake).ok();
    if live.done.recv_timeout(EXIT_WAIT).is_err() {
        tracing::warn!(
            "recording {} was not flushed in time; it will be recovered at the next launch",
            live.id
        );
    }
}

/// One session's writer thread: it owns the streams and the writer from start to `record_finish`.
struct Session {
    app: AppHandle,
    recorder: Arc<Recorder>,
    info: LiveInfo,
}

/// Leaves the recorder idle if the writer thread dies, so one bug cannot block every later start.
struct IdleIfPanicking<'a>(&'a Session);

impl Drop for IdleIfPanicking<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let session = self.0;
            session.recorder.engine.force_idle();
            session.recorder.engine.events.emit(Event::Error {
                session_id: session.info.id.clone(),
                message: format!(
                    "The recorder stopped unexpectedly. The captured audio is kept in {}",
                    session.recorder.engine.root.join(&session.info.id).display()
                ),
            });
        }
    }
}

impl Session {
    fn emit_warnings(&self, warnings: Vec<status::Warning>) {
        for warning in warnings {
            self.recorder.engine.events.emit(Event::Warning {
                session_id: self.info.id.clone(),
                warning,
            });
        }
    }

    /// Hand one message to the writer. `stop_ns` is set once Stop was pressed: buffers that
    /// arrive after it are the recording's tail.
    fn absorb(&self, writer: &mut SessionWriter, stop_ns: Option<u64>, message: Msg) {
        let warnings = match message {
            Msg::Chunk {
                source,
                at_ns,
                latency_ns,
                data,
                peak,
            } => {
                let chunk = Chunk {
                    at_ns,
                    latency_ns,
                    data: &data,
                    peak,
                };
                match stop_ns.filter(|stop_ns| at_ns > *stop_ns) {
                    Some(stop_ns) => writer.push_chunk_after_stop(source, stop_ns, chunk),
                    None => writer.push_chunk(source, chunk),
                }
            }
            Msg::Failure {
                source,
                failure,
                message,
            } => writer.source_error(source, failure, &message),
            Msg::Wake => Vec::new(),
        };
        self.emit_warnings(warnings);
    }

    fn run(self, mut writer: SessionWriter, rx: Receiver<Msg>, streams: Vec<StreamHandle>, done: Sender<()>) {
        let _guard = IdleIfPanicking(&self);
        let recorder = &self.recorder;
        let engine = &recorder.engine;
        let mut last_tick_ns = 0u64;
        let mut last_status_ns = 0u64;
        let mut told_paused = false;
        let exiting = loop {
            match rx.recv_timeout(TICK) {
                Ok(message) => self.absorb(&mut writer, None, message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break false,
            }
            // Everything already queued, before the writer is asked what time it is: after a
            // slow write the queue holds a backlog, and a tick must not mistake it for silence.
            for message in rx.try_iter().take(MAX_BATCH) {
                self.absorb(&mut writer, None, message);
            }
            let now_ns = recorder.clock.now_ns();
            if now_ns.saturating_sub(last_tick_ns) >= TICK.as_nanos() as u64 {
                last_tick_ns = now_ns;
                let warnings = writer.tick(now_ns);
                self.emit_warnings(warnings);
            }
            let paused = writer.is_paused();
            if paused != told_paused || now_ns.saturating_sub(last_status_ns) >= STATUS_INTERVAL_NS {
                last_status_ns = now_ns;
                told_paused = paused;
                let sources = writer.status(now_ns);
                *lock(&recorder.last_status) = sources.clone();
                engine.events.emit(Event::Status {
                    session_id: self.info.id.clone(),
                    elapsed_ms: writer.elapsed_ms(now_ns),
                    paused_ms: writer.paused_ms(now_ns),
                    sources,
                });
            }
            if recorder.exiting.load(Ordering::SeqCst) {
                break true;
            }
            if matches!(engine.current(), Phase::Finishing(_)) {
                break false;
            }
        };

        // A sound server that delivers in blocks still holds the moments before Stop. Wait for
        // them (not when quitting), and take only what was captured before the stop.
        let stop_ns = recorder.clock.now_ns();
        if !exiting && writer.awaits_tail(stop_ns) {
            tracing::debug!("waiting for audio the sound server captured before the stop");
            while writer.awaits_tail(stop_ns) && recorder.clock.now_ns() < stop_ns + TAIL_WAIT.as_nanos() as u64 {
                if let Ok(message) = rx.recv_timeout(Duration::from_millis(20)) {
                    self.absorb(&mut writer, Some(stop_ns), message);
                }
                let warnings = writer.settle(recorder.clock.now_ns());
                self.emit_warnings(warnings);
            }
        }
        // Stop the callbacks, then write what they had already queued.
        streams.into_iter().for_each(StreamHandle::stop);
        while let Ok(message) = rx.try_recv() {
            self.absorb(&mut writer, Some(stop_ns), message);
        }
        crate::meeting_prompt::recording_stopped(&self.app);
        crate::recording_indicator::recording_finished(&self.app);
        lock(&recorder.last_status).clear();

        let now_ns = recorder.clock.now_ns();
        if exiting {
            engine.park_live(writer, now_ns);
        } else {
            engine.finish_live(writer, now_ns);
        }
        // Not a newer session's handle: `record_finish` may already have started the next one.
        let mut live = lock(&recorder.live);
        if live.as_ref().is_some_and(|handle| handle.id == self.info.id) {
            live.take();
        }
        drop(live);
        done.send(()).ok();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingState {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sources: Option<Vec<SourceStatus>>,
    paused: bool,
    /// How long the pause that is going on has lasted.
    #[serde(skip_serializing_if = "Option::is_none")]
    paused_ms: Option<u64>,
    /// Recorded so far, without the pauses.
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u64>,
}

#[tauri::command]
pub fn stop_recording(app_handle: AppHandle) {
    stop(&app_handle);
}

#[tauri::command]
pub fn pause_recording(app_handle: AppHandle) -> RecordingState {
    set_paused(&app_handle, true)
}

#[tauri::command]
pub fn resume_recording(app_handle: AppHandle) -> RecordingState {
    set_paused(&app_handle, false)
}

/// For a window that mounts while a recording is already running.
#[tauri::command]
pub fn recording_state(app_handle: AppHandle) -> RecordingState {
    current_state(&recorder(&app_handle))
}

fn current_state(recorder: &Recorder) -> RecordingState {
    let (state, info) = match recorder.engine.current() {
        Phase::Idle | Phase::Starting => ("idle", None),
        Phase::Recording(info) => ("recording", Some(info)),
        Phase::Finishing(info) => ("finishing", Some(info)),
    };
    let sources = info.as_ref().map(|_| lock(&recorder.last_status).clone());
    let (paused_ms, elapsed_ms) = recorder.engine.progress();
    RecordingState {
        state,
        paused: paused_ms.is_some(),
        paused_ms,
        elapsed_ms: info.as_ref().map(|_| elapsed_ms),
        session_id: info.as_ref().map(|info| info.id.clone()),
        started_at: info.map(|info| info.started_at),
        sources,
    }
}

/// Run a blocking recorder operation off the async runtime's workers.
async fn blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Engine) -> std::result::Result<T, String> + Send + 'static,
) -> CommandResult<T> {
    let recorder = recorder(&app);
    let result = tauri::async_runtime::spawn_blocking(move || work(&recorder.engine))
        .await
        .map_err(|error| eyre!("the recorder task failed: {error}"))?;
    Ok(result.map_err(|message| eyre!(message))?)
}

/// The project is saved: the session's raw captures and folder are removed now, not before.
#[tauri::command]
pub async fn complete_recording(app_handle: AppHandle, session_id: String) -> CommandResult<()> {
    blocking(app_handle, move |engine| engine.complete(&session_id)).await
}

#[tauri::command]
pub async fn list_interrupted_recordings(app_handle: AppHandle) -> CommandResult<Vec<InterruptedRecording>> {
    blocking(app_handle, |engine| Ok(engine.interrupted())).await
}

/// Repairs the session's files and runs the normal finish. Resolves once `record_finish`
/// (`recovered: true`) or `record_error` has been emitted.
#[tauri::command]
pub async fn recover_recording(app_handle: AppHandle, session_id: String) -> CommandResult<()> {
    blocking(app_handle, move |engine| engine.recover(&session_id)).await
}

#[tauri::command]
pub async fn discard_recording(app_handle: AppHandle, session_id: String) -> CommandResult<()> {
    blocking(app_handle, move |engine| engine.discard(&session_id)).await
}
