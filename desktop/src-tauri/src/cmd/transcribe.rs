use crate::cmd::resume::{engine_too_old, refused_in_new_setup, started_over, CheckpointReached};
use crate::error::LogError;
use crate::server::{is_out_of_memory, Failure, Recovery, ServerEvent, Setup};
use crate::setup::ServerState;
use crate::transcript::{Segment, Transcript};
use eyre::Result;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use tauri::{Emitter, EventId, Listener, State};
use tokio::sync::Mutex;

use super::{ui::set_progress_bar, CommandError};

#[allow(dead_code)]
#[derive(Deserialize, Serialize, Clone)]
pub struct FfmpegOptions {
    pub normalize_loudness: bool,
    pub custom_command: Option<String>,
}

impl Default for FfmpegOptions {
    fn default() -> Self {
        Self {
            normalize_loudness: true,
            custom_command: None,
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct TranscribeOptions {
    pub path: String,
    pub lang: Option<String>,
    pub verbose: Option<bool>,
    pub n_threads: Option<i32>,
    pub init_prompt: Option<String>,
    pub temperature: Option<f32>,
    pub translate: Option<bool>,
    pub max_text_ctx: Option<i32>,
    pub word_timestamps: Option<bool>,
    pub max_sentence_len: Option<i32>,
    pub sampling_strategy: Option<String>,
    pub best_of: Option<i32>,
    pub beam_size: Option<i32>,
    pub diarize_model: Option<String>,
    pub stable_timestamps: Option<bool>,
    pub vad_model: Option<String>,
    /// Report `transcribe_checkpoint`, so a stopped run can be continued.
    pub checkpoints: Option<bool>,
    /// The `state` of an earlier run's checkpoint: transcribe only what follows it.
    pub resume_from: Option<String>,
}

pub(crate) const SERVER_DIED: &str = "vibe-server process died during transcription";

/// One failed attempt, and what deciding about a retry needs to know about it.
struct AttemptError {
    error: CommandError,
    /// The sidecar died under it.
    died: bool,
    /// It had got somewhere: a build of the engine this machine cannot run dies before that.
    progressed: bool,
}

impl AttemptError {
    fn alive(error: CommandError) -> Self {
        Self {
            error,
            died: false,
            progressed: false,
        }
    }
}

/// Turn a transcription failure into something diagnosable: a send failure or a
/// mid-stream decode error is usually the sidecar dying, and only the child
/// itself knows the exit code, the signal, and what it printed on the way out.
async fn transcribe_error(server_state: &State<'_, Mutex<ServerState>>, error: eyre::Error) -> AttemptError {
    if let Some(api_error) = error.downcast_ref::<crate::server::ServerApiError>() {
        return AttemptError::alive(CommandError {
            code: api_error.code.clone(),
            message: api_error.message.clone(),
        });
    }
    match crate::server::death_report(server_state, SERVER_DIED).await {
        Some(message) => AttemptError {
            error: CommandError {
                code: "internal_error".to_string(),
                message,
            },
            died: true,
            progressed: false,
        },
        None => {
            let mut command_error = CommandError::from(error);
            let stderr = crate::server::recent_stderr(server_state).await;
            if !stderr.is_empty() {
                command_error.message.push_str(&format!("\n\nvibe-server stderr: {stderr}"));
            }
            AttemptError::alive(command_error)
        }
    }
}

/// Whether an `abort_transcribe` payload names this transcription. The payload is the
/// id as a JSON string; an event without one (`null`, or anything else) aborts nothing,
/// so a cancel in one place can never stop a transcription started from another.
pub(crate) fn abort_targets(payload: &str, transcription_id: &str) -> bool {
    serde_json::from_str::<Option<String>>(payload)
        .ok()
        .flatten()
        .is_some_and(|target| target == transcription_id)
}

/// The `abort_transcribe` listener of one transcription, removed when the command ends.
/// Listeners used to stay registered forever, one more per transcription.
struct AbortListener {
    app_handle: tauri::AppHandle,
    id: Option<EventId>,
}

impl AbortListener {
    /// Without an id there is nothing an abort could name, so nothing is registered.
    fn register(app_handle: &tauri::AppHandle, transcription_id: Option<String>, abort: Arc<AtomicBool>) -> Self {
        let id = transcription_id.filter(|id| !id.is_empty()).map(|transcription_id| {
            let app_handle_c = app_handle.clone();
            app_handle.listen("abort_transcribe", move |event| {
                if abort_targets(event.payload(), &transcription_id) {
                    let _ = set_progress_bar(&app_handle_c, None);
                    abort.store(true, Ordering::Relaxed);
                }
            })
        });
        Self {
            app_handle: app_handle.clone(),
            id,
        }
    }
}

impl Drop for AbortListener {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.app_handle.unlisten(id);
        }
    }
}

/// What a dying allocation prints. A GPU out of memory is the queue's to handle: it
/// reloads on the CPU itself and remembers the model for later launches.
fn is_allocation_failure(message: &str) -> bool {
    message.contains("memory allocation of") && message.contains("bytes failed")
}

/// The server's code for a ggml compute or allocation failure while the model is on a GPU.
pub(crate) const GPU_ERROR: &str = "gpu_error";

/// Whether a failed transcription gets one more go with the model reloaded on the CPU.
/// Only a GPU failure mid-run qualifies: the sidecar dying under it (a lost Vulkan device
/// used to take the process down) or the server naming it (`gpu_error`). Every other error
/// would fail the same way on the CPU, after making the user wait for a reload and a second
/// run: a full disk, a broken file, a bug. `internal_error` used to qualify and did exactly that.
/// User errors, busy, no model and out-of-memory keep their own handling, and a run already on
/// the CPU, or already retried, has nothing left to try.
pub(crate) fn should_retry_on_cpu(error: &CommandError, died: bool, loaded_on_gpu: bool, retried: bool) -> bool {
    if retried || !loaded_on_gpu || is_allocation_failure(&error.message) {
        return false;
    }
    died || error.code == GPU_ERROR
}

/// How often a waiting transcription looks at its abort flag. The server sends nothing while it
/// converts the audio or finds the speakers, which on a long file is minutes.
const ABORT_POLL: Duration = Duration::from_millis(100);

/// Resolves once `abort` is set.
async fn aborted(abort: &AtomicBool) {
    while !abort.load(Ordering::Relaxed) {
        tokio::time::sleep(ABORT_POLL).await;
    }
}

/// What `work` resolves to, or `None` as soon as `abort` is set.
async fn unless_aborted<F: std::future::Future>(work: F, abort: &AtomicBool) -> Option<F::Output> {
    tokio::select! {
        biased;
        () = aborted(abort) => None,
        output = work => Some(output),
    }
}

/// The next item of `stream`, or `None` as soon as `abort` is set, whichever comes first. Waiting
/// on the stream alone meant Cancel did nothing until the server's next event.
async fn next_unless_aborted<S: futures_util::Stream + Unpin>(stream: &mut S, abort: &AtomicBool) -> Option<S::Item> {
    unless_aborted(stream.next(), abort).await.flatten()
}

/// Told to the main window when the one CPU retry of a GPU failure has ended, so it can remember
/// that this model does not work on this GPU (`succeeded`), or that the GPU was not the problem.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct GpuFallbackResult {
    model: Option<String>,
    succeeded: bool,
    transcription_id: Option<String>,
}

pub(crate) fn emit_gpu_fallback_result(
    app_handle: &tauri::AppHandle,
    model: &Option<String>,
    succeeded: bool,
    id: &Option<String>,
) {
    let payload = GpuFallbackResult {
        model: model.clone(),
        succeeded,
        transcription_id: id.clone(),
    };
    app_handle.emit_to("main", "gpu_fallback_result", payload).log_error();
}

/// Whether a run already on the CPU is tried again after the engine died under it. A build of the
/// CPU backend the machine cannot run dies on its first graph, before any progress; a crash later
/// on is something else, and a second run would take as long as the first. Out of memory fails the
/// same way every time.
fn should_retry_cpu_crash(failure: &AttemptError, illegal_instruction: bool) -> bool {
    failure.died && !is_out_of_memory(&failure.error.message) && (illegal_instruction || !failure.progressed)
}

/// The model the sidecar holds, and whether it was loaded with the GPU allowed.
async fn loaded_model(server_state: &State<'_, Mutex<ServerState>>) -> Option<crate::server::LoadedModel> {
    let state = server_state.lock().await;
    state.process.as_ref().and_then(|process| process.loaded_model()).cloned()
}

/// Refuses an input that cannot be read, naming the real reason. `Path::exists` is also false for a
/// file behind a permission or a drive error, which used to be reported as a missing file.
fn check_input_file(path: &Path) -> Result<(), CommandError> {
    let refuse = |message: String| CommandError {
        code: "invalid_request".to_string(),
        message,
    };
    let unreadable = |error: std::io::Error| {
        refuse(match error.kind() {
            ErrorKind::NotFound => format!("Audio file not found: {}", path.display()),
            ErrorKind::PermissionDenied => format!("No permission to read the file: {}", path.display()),
            _ => format!("Could not read the file ({error}): {}", path.display()),
        })
    };
    if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err(refuse(format!("Path is not a file: {}", path.display())));
    }
    std::fs::File::open(path).map(drop).map_err(unreadable)
}

#[tauri::command]
pub async fn transcribe(
    app_handle: tauri::AppHandle,
    options: TranscribeOptions,
    // Optional so older callers keep working; an `abort_transcribe` must name it to cancel.
    transcription_id: Option<String>,
    server_state: State<'_, Mutex<ServerState>>,
) -> Result<Transcript, CommandError> {
    check_input_file(Path::new(&options.path))?;

    let abort = Arc::new(AtomicBool::new(false));
    let _abort_listener = AbortListener::register(&app_handle, transcription_id.clone(), abort.clone());

    // Set by the first retry. The model is reloaded in another setup for each one.
    let mut recovery: Option<Retries> = None;
    loop {
        let mut failure = match run_attempt(&app_handle, &options, &server_state, &abort).await {
            Ok(transcript) => {
                if let Some(retries) = recovery.as_ref().filter(|_| !abort.load(Ordering::Relaxed)) {
                    retries.report(&app_handle, &transcription_id, true);
                }
                return Ok(transcript);
            }
            Err(failure) => failure,
        };
        if abort.load(Ordering::Relaxed) {
            return Err(failure.error);
        }
        let engine = crate::server::engine_after_failure(&server_state).await;
        failure.died &= !engine.as_ref().is_some_and(|engine| engine.killed);
        let on_gpu = engine.as_ref().is_some_and(|engine| !engine.setup.no_gpu);
        let setup = engine.as_ref().map(|engine| engine.setup);
        let retry = engine.filter(|engine| {
            should_retry_on_cpu(&failure.error, failure.died, on_gpu, false)
                || (!on_gpu && should_retry_cpu_crash(&failure, engine.illegal_instruction))
        });
        let next = match retry {
            Some(engine) => {
                if recovery.is_none() {
                    let model = loaded_model(&server_state).await.map(|model| model.path);
                    recovery = Some(Retries::new(model, engine.setup));
                }
                recovery.as_mut().and_then(|retries| {
                    retries.next(Failure {
                        died: failure.died,
                        illegal_instruction: engine.illegal_instruction,
                        gpu_error: failure.error.code == GPU_ERROR,
                        out_of_memory: false,
                    })
                })
            }
            None => None,
        };
        let Some(next) = next else {
            if let Some(retries) = &recovery {
                retries.report(&app_handle, &transcription_id, false);
                failure.error.message.push_str(&format!("\n\nTried: {}", retries.tried()));
            }
            return Err(failure.error);
        };
        tracing::warn!(
            code = %failure.error.code,
            died = failure.died,
            "transcription failed; reloading the model with {} and retrying: {}",
            next.label(),
            failure.error.message
        );
        if let Some(from) = setup {
            if on_gpu && next.no_gpu {
                crate::analytics::track_event_handle_with_props(
                    &app_handle,
                    crate::analytics::events::SERVER_GPU_TRANSCRIBE_FALLBACK,
                    Some(serde_json::json!({ "died": failure.died, "error_code": failure.error.code })),
                );
            }
            super::server_cmd::track_cpu_build_step(&app_handle, from, next, "transcribe");
        }
        // The segments streamed so far belong to the failed attempt; the retry sends them again.
        app_handle
            .emit_to("main", "transcribe_restart", transcription_id.as_deref())
            .log_error();
        let _ = set_progress_bar(&app_handle, Some(0.0));
        // On its own task, so Cancel returns at once. The reload goes on and keeps the engine locked:
        // the next file of the queue waits for it and finds its model.
        let app_handle_c = app_handle.clone();
        let reload =
            tauri::async_runtime::spawn(async move { super::server_cmd::reload_loaded_model(&app_handle_c, next).await });
        let Some(reloaded) = unless_aborted(reload, &abort).await else {
            let _ = set_progress_bar(&app_handle, None);
            return Ok(Transcript {
                processing_time_sec: 0,
                segments: Vec::new(),
            });
        };
        let reloaded = reloaded.unwrap_or_else(|error| Err(error.into()));
        if let (Ok(setup), Some(retries)) = (&reloaded, recovery.as_mut()) {
            retries.loaded_with(*setup);
        }
        if let Err(reload_error) = reloaded {
            tracing::error!("reloading the model failed: {reload_error:#}");
            let _ = set_progress_bar(&app_handle, None);
            if let Some(retries) = &recovery {
                retries.report(&app_handle, &transcription_id, false);
            }
            return Err(CommandError {
                code: failure.error.code,
                message: format!(
                    "{}\n\nRetrying with {} failed: {reload_error:#}",
                    failure.error.message,
                    next.label()
                ),
            });
        }
        if let Some(refused) = refused_in_new_setup(&options) {
            let _ = set_progress_bar(&app_handle, None);
            return Err(refused);
        }
    }
}

/// The retries of one transcription, and what their outcome says about the machine.
struct Retries {
    model: Option<String>,
    first: Setup,
    steps: Vec<Setup>,
    recovery: Recovery,
}

impl Retries {
    fn new(model: Option<String>, first: Setup) -> Self {
        Self {
            model,
            first,
            steps: vec![first],
            recovery: Recovery::new(first),
        }
    }

    fn next(&mut self, failure: Failure) -> Option<Setup> {
        let next = self.recovery.next(failure)?;
        self.steps.push(next);
        Some(next)
    }

    /// The reload itself had to go further down than the step asked for.
    fn loaded_with(&mut self, setup: Setup) {
        if setup != self.recovery.current() {
            self.steps.push(setup);
            self.recovery = Recovery::new(setup);
        }
    }

    fn tried(&self) -> String {
        self.steps.iter().map(|setup| setup.label()).collect::<Vec<_>>().join(", ")
    }

    /// Whether the GPU was the problem: the CPU build that failed with it worked without it.
    fn gpu_was_the_problem(&self) -> bool {
        let last = self.recovery.current();
        last.no_gpu && self.steps.contains(&Setup { no_gpu: false, ..last })
    }

    /// Remember what worked, or say that nothing did.
    fn report(&self, app_handle: &tauri::AppHandle, id: &Option<String>, succeeded: bool) {
        if !self.first.no_gpu && self.recovery.current().no_gpu {
            emit_gpu_fallback_result(app_handle, &self.model, succeeded && self.gpu_was_the_problem(), id);
        }
        if succeeded {
            super::server_cmd::keep_cpu_variant(app_handle, self.first.cpu_variant, self.recovery.current().cpu_variant);
        }
    }
}

/// One pass over the server's event stream, forwarding progress and segments to the window.
async fn run_attempt(
    app_handle: &tauri::AppHandle,
    options: &TranscribeOptions,
    server_state: &State<'_, Mutex<ServerState>>,
    abort: &AtomicBool,
) -> Result<Transcript, AttemptError> {
    // Read per attempt: a CPU retry runs against a freshly spawned process on a new port.
    let (client, base_url) = {
        let state = server_state.lock().await;
        let process = state.process.as_ref().ok_or_else(|| {
            AttemptError::alive(CommandError {
                code: "no_model".to_string(),
                message: "Please load model first".to_string(),
            })
        })?;
        (process.client(), process.base_url())
    }; // lock released here, before any I/O

    let start = std::time::Instant::now();

    let stream = match crate::server::ServerProcess::transcribe_stream(&client, &base_url, options).await {
        Ok(stream) => stream,
        Err(e) => return Err(transcribe_error(server_state, e).await),
    };

    tokio::pin!(stream);

    let mut segments = Vec::new();
    let mut completed = false;
    let mut progressed = false;
    let mut resumed = false;

    while let Some(event_result) = next_unless_aborted(&mut stream, abort).await {
        if abort.load(Ordering::Relaxed) {
            tracing::debug!("transcription aborted by user");
            break;
        }

        match event_result {
            Ok(event) if started_over(options, resumed, &event) => {
                tracing::warn!("the engine does not continue transcriptions; stopping instead of repeating the start");
                let _ = set_progress_bar(app_handle, None);
                return Err(AttemptError::alive(engine_too_old()));
            }
            Ok(event) => match event {
                ServerEvent::Resumed { time } => {
                    tracing::debug!("continuing from {time} s");
                    resumed = true;
                }
                ServerEvent::Checkpoint { time, state } => {
                    let reached = CheckpointReached {
                        state,
                        time,
                        segments: segments.len(),
                    };
                    app_handle.emit_to("main", "transcribe_checkpoint", reached).log_error();
                }
                ServerEvent::Stage { stage } => {
                    app_handle.emit_to("main", "transcribe_stage", stage).log_error();
                }
                ServerEvent::Progress { progress } => {
                    progressed |= progress > 0;
                    let _ = set_progress_bar(app_handle, Some(progress.into()));
                }
                ServerEvent::Segment {
                    start,
                    end,
                    text,
                    speaker,
                    words,
                } => {
                    let segment = Segment::from_server(start, end, text, speaker, words);
                    app_handle.emit_to("main", "new_segment", segment.clone()).log_error();
                    segments.push(segment);
                    progressed = true;
                }
                ServerEvent::Result { .. } => {
                    tracing::debug!("transcription complete");
                    completed = true;
                }
                ServerEvent::Error { code, message } => {
                    tracing::error!("vibe-server transcription error: {}", message);
                    let _ = set_progress_bar(app_handle, None);
                    return Err(AttemptError::alive(CommandError {
                        code: code.unwrap_or_else(|| "internal_error".to_string()),
                        message,
                    }));
                }
            },
            Err(e) => {
                tracing::error!("stream error: {:?}", e);
                let _ = set_progress_bar(app_handle, None);
                let failure = transcribe_error(server_state, e).await;
                return Err(AttemptError { progressed, ..failure });
            }
        }
    }

    let _ = set_progress_bar(app_handle, None);

    if !abort.load(Ordering::Relaxed) && !completed {
        // A stream that just stops is almost always the sidecar dying under it;
        // say how it died rather than reporting a truncated stream.
        let report = crate::server::death_report(server_state, SERVER_DIED).await;
        let died = report.is_some();
        let message = report.unwrap_or_else(|| "vibe-server transcription stream ended before completion".to_string());
        return Err(AttemptError {
            error: CommandError {
                code: "internal_error".to_string(),
                message,
            },
            died,
            progressed,
        });
    }

    let elapsed = start.elapsed();
    Ok(Transcript {
        processing_time_sec: elapsed.as_secs(),
        segments,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        abort_targets, check_input_file, next_unless_aborted, should_retry_cpu_crash, should_retry_on_cpu, unless_aborted,
        AttemptError, CommandError, Failure, Recovery, Retries, Setup,
    };
    use crate::cmd::config::CpuVariant;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const DIED: &str = "vibe-server process died during transcription (exited with code 1)";

    fn error(code: &str, message: &str) -> CommandError {
        CommandError {
            code: code.to_string(),
            message: message.to_string(),
        }
    }

    #[test]
    fn a_missing_file_and_a_folder_are_named_as_such() {
        let folder = std::env::temp_dir();
        let missing = check_input_file(&folder.join("vibe-no-such-file.wav")).unwrap_err();
        assert_eq!(missing.code, "invalid_request");
        assert!(missing.message.starts_with("Audio file not found"), "{}", missing.message);
        let not_a_file = check_input_file(&folder).unwrap_err();
        assert!(not_a_file.message.starts_with("Path is not a file"), "{}", not_a_file.message);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_may_not_be_read_is_not_reported_missing() {
        use std::os::unix::fs::PermissionsExt;
        let file = std::env::temp_dir().join(format!("vibe-locked-{}.wav", crate::ffmpeg::random_string(10)));
        std::fs::write(&file, b"x").unwrap();
        assert!(check_input_file(&file).is_ok());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let locked = check_input_file(&file).unwrap_err();
        std::fs::remove_file(&file).unwrap();
        assert!(locked.message.starts_with("No permission to read"), "{}", locked.message);
    }

    #[test]
    fn an_abort_names_its_transcription() {
        assert!(abort_targets("\"job-1\"", "job-1"));
        assert!(!abort_targets("\"job-2\"", "job-1"), "another transcription's cancel");
        assert!(!abort_targets("null", "job-1"), "a cancel with no id aborts nothing");
        assert!(!abort_targets("", "job-1"));
        assert!(!abort_targets("{\"id\":\"job-1\"}", "job-1"));
        assert!(!abort_targets("\"job-10\"", "job-1"));
    }

    #[test]
    fn a_gpu_death_mid_run_retries_on_the_cpu() {
        let died = error("internal_error", DIED);
        assert!(should_retry_on_cpu(&died, true, true, false));
    }

    #[test]
    fn a_gpu_error_retries_on_the_cpu() {
        let failed = error("gpu_error", "ggml operation failed: encoder graph compute");
        assert!(should_retry_on_cpu(&failed, false, true, false));
        assert!(!should_retry_on_cpu(&failed, false, false, false), "already on the CPU");
        assert!(!should_retry_on_cpu(&failed, false, true, true), "already retried");
    }

    #[test]
    fn an_internal_error_no_longer_retries_on_the_cpu() {
        let failed = error("internal_error", "failed to convert audio: No space left on device");
        assert!(!should_retry_on_cpu(&failed, false, true, false));
        // Unless the process died under it, which is what a lost GPU device does.
        assert!(should_retry_on_cpu(&failed, true, true, false));
    }

    #[tokio::test]
    async fn an_abort_ends_the_wait_while_the_server_is_silent() {
        // A stream that never yields: the server converting a long file.
        let mut silent = futures_util::stream::pending::<u32>();
        let abort = Arc::new(AtomicBool::new(false));
        let setter = abort.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            setter.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert_eq!(next_unless_aborted(&mut silent, &abort).await, None);
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn events_still_arrive_when_nothing_is_aborted() {
        let mut events = futures_util::stream::iter([1, 2]);
        let abort = AtomicBool::new(false);
        assert_eq!(next_unless_aborted(&mut events, &abort).await, Some(1));
        assert_eq!(next_unless_aborted(&mut events, &abort).await, Some(2));
        assert_eq!(next_unless_aborted(&mut events, &abort).await, None);
        abort.store(true, Ordering::Relaxed);
        let mut more = futures_util::stream::iter([3]);
        assert_eq!(
            next_unless_aborted(&mut more, &abort).await,
            None,
            "an abort wins over a ready event"
        );
    }

    #[test]
    fn a_run_already_on_the_cpu_does_not_retry() {
        let died = error("internal_error", DIED);
        assert!(!should_retry_on_cpu(&died, true, false, false));
    }

    #[test]
    fn a_user_error_does_not_retry() {
        for code in [
            "invalid_audio",
            "invalid_request",
            "busy",
            "no_model",
            "aborted",
            "out_of_memory",
            "disk_full",
            "unsupported_model",
            "server_binary_missing",
        ] {
            assert!(!should_retry_on_cpu(&error(code, "nope"), false, true, false), "{code}");
        }
    }

    #[test]
    fn a_gpu_out_of_memory_stays_with_the_queue() {
        assert!(!should_retry_on_cpu(&error("gpu_out_of_memory", "oom"), false, true, false));
        let death = error(
            "internal_error",
            "vibe-server process died during transcription (exited with code 1)\n\nvibe-server stderr: memory allocation of 123 bytes failed",
        );
        assert!(!should_retry_on_cpu(&death, true, true, false));
    }

    #[test]
    fn a_second_failure_does_not_retry() {
        let died = error("internal_error", DIED);
        assert!(!should_retry_on_cpu(&died, true, true, true));
    }

    fn death(message: &str, progressed: bool) -> AttemptError {
        AttemptError {
            error: error("internal_error", message),
            died: true,
            progressed,
        }
    }

    const ALLOCATION: &str =
        "vibe-server process died during transcription\n\nvibe-server stderr: memory allocation of 268435456 bytes failed";

    #[test]
    fn a_cpu_crash_is_retried_only_before_any_progress() {
        assert!(should_retry_cpu_crash(&death(DIED, false), false));
        assert!(!should_retry_cpu_crash(&death(DIED, true), false));
        assert!(should_retry_cpu_crash(&death(DIED, true), true), "an illegal instruction");
        assert!(!should_retry_cpu_crash(&death(ALLOCATION, false), false));
        assert!(!should_retry_cpu_crash(
            &AttemptError::alive(error("internal_error", "no")),
            false
        ));
    }

    #[test]
    fn the_gpu_is_blamed_only_when_its_own_cpu_build_worked() {
        let crash = Failure {
            died: true,
            ..Failure::default()
        };
        let gpu = Setup {
            no_gpu: false,
            cpu_variant: CpuVariant::Auto,
        };
        let mut retries = Retries::new(None, gpu);
        retries.recovery = Recovery::with_builds(gpu, true);
        assert_eq!(retries.next(crash).unwrap().label(), "cpu/auto");
        assert!(retries.gpu_was_the_problem());
        assert_eq!(retries.next(crash).unwrap().label(), "cpu/auto");
        assert_eq!(retries.next(crash).unwrap().label(), "cpu/baseline");
        assert!(!retries.gpu_was_the_problem());
        assert_eq!(retries.tried(), "gpu/auto, cpu/auto, cpu/auto, cpu/baseline");
    }

    #[tokio::test]
    async fn a_cancel_does_not_wait_for_the_reload() {
        let abort = AtomicBool::new(true);
        assert_eq!(unless_aborted(std::future::pending::<()>(), &abort).await, None);
        abort.store(false, Ordering::Relaxed);
        assert_eq!(unless_aborted(async { 7 }, &abort).await, Some(7));
    }
}
