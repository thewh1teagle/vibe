use super::CommandError;
use crate::error::CommandResult;
use crate::error::LogError;
use crate::server::{LoadError, ServerApiError, SERVER_BINARY_MISSING};
use crate::setup::ServerState;
use eyre::{Context, ContextCompat, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};
use tokio::sync::Mutex;

#[cfg(target_os = "windows")]
const SERVER_BINARY_NAME: &str = "vibe-server.exe";
#[cfg(not(target_os = "windows"))]
const SERVER_BINARY_NAME: &str = "vibe-server";

/// What the user is told when the engine binary is not where the installer puts it. An
/// interrupted update or an antivirus quarantine leaves the app like this (#1354, #1768), and
/// "vibe-server binary not found" told nobody what to do about it.
fn engine_missing_message(dir: &Path, ffmpeg_present: bool) -> String {
    let ffmpeg = if ffmpeg_present {
        "ffmpeg is still there"
    } else {
        "ffmpeg is missing too"
    };
    format!(
        "The transcription engine ({SERVER_BINARY_NAME}) is missing from {} ({ffmpeg}). An interrupted update or an antivirus can remove it. Install Vibe again to restore it.",
        dir.display()
    )
}

/// Bundled next to the engine, or anywhere the recorder would find one.
fn ffmpeg_present(app_handle: &tauri::AppHandle) -> bool {
    resolve_ffmpeg_path(app_handle).is_some() || crate::ffmpeg::find_ffmpeg_path().is_some()
}

/// Whether the engine is installed, for the launch check. `dir` is where it is expected.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub present: bool,
    pub dir: String,
    pub ffmpeg_present: bool,
}

/// Looks for the engine binary without starting it: a few `stat` calls.
#[tauri::command]
pub fn engine_status(app_handle: tauri::AppHandle) -> EngineStatus {
    let dir = app_handle
        .path()
        .resource_dir()
        .map(|dir| dir.to_string_lossy().to_string())
        .unwrap_or_default();
    EngineStatus {
        present: resolve_server_binary(&app_handle).is_ok(),
        dir,
        ffmpeg_present: ffmpeg_present(&app_handle),
    }
}

/// The error a command reports for `report`: the code the server (or the missing engine) gave it
/// when there is one, the whole cause chain as the message otherwise.
pub(crate) fn command_error(report: eyre::Report) -> CommandError {
    if let Some(error) = report.downcast_ref::<LoadError>() {
        return CommandError {
            code: error.code.clone(),
            message: error.message.clone(),
        };
    }
    if let Some(error) = report.downcast_ref::<ServerApiError>() {
        return CommandError {
            code: error.code.clone(),
            message: error.message.clone(),
        };
    }
    CommandError {
        code: "internal_error".to_string(),
        message: format!("{report:#}"),
    }
}

/// Whether a failed model load is tried once more on the CPU. Only when the GPU is what failed:
/// the server said so, or the process died under the load (a driver crash takes it down without
/// a word). Not enough RAM, a full disk or a model this build cannot read fail the same way on
/// the CPU, and the fallback used to hide the real message behind a second, slower failure.
pub(crate) fn load_falls_back_to_cpu(error: &LoadError, no_gpu: bool) -> bool {
    if no_gpu {
        // Asking for the CPU is a choice rather than a failure, so there is nothing to fall back to.
        return false;
    }
    error.died || matches!(error.code.as_str(), "gpu_error" | "gpu_out_of_memory")
}

pub fn resolve_server_binary(app_handle: &tauri::AppHandle) -> Result<PathBuf> {
    // Try to find server binary in the app's resource directory (sidecar)
    let resource_dir = app_handle.path().resource_dir().context("get resource dir")?;
    let binary_name = SERVER_BINARY_NAME;

    // Check resource dir (Tauri externalBin places them here)
    let sidecar_path = resource_dir.join(binary_name);
    if sidecar_path.exists() {
        return Ok(sidecar_path);
    }

    // Check in same directory as the executable
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let path = exe_dir.join(binary_name);
            if path.exists() {
                return Ok(path);
            }
        }
    }

    // Common Linux install paths (deb/rpm/AUR packages)
    #[cfg(target_os = "linux")]
    {
        let linux_paths = [
            PathBuf::from("/usr/lib/vibe").join(binary_name),
            PathBuf::from("/usr/lib/vibe/binaries").join(binary_name),
            PathBuf::from("/opt/vibe").join(binary_name),
            PathBuf::from("/opt/vibe/binaries").join(binary_name),
        ];
        for path in &linux_paths {
            if path.exists() {
                return Ok(path.clone());
            }
        }
    }

    // Fallback: check PATH
    if let Ok(path) = which::which(binary_name) {
        return Ok(path);
    }

    Err(eyre::Report::new(ServerApiError {
        code: SERVER_BINARY_MISSING.to_string(),
        message: engine_missing_message(&resource_dir, ffmpeg_present(app_handle)),
    }))
}

pub fn resolve_ffmpeg_path(app_handle: &tauri::AppHandle) -> Option<PathBuf> {
    let resource_dir = app_handle.path().resource_dir().ok()?;

    #[cfg(target_os = "windows")]
    let binary_name = "ffmpeg.exe";
    #[cfg(not(target_os = "windows"))]
    let binary_name = "ffmpeg";

    let sidecar_path = resource_dir.join(binary_name);
    if sidecar_path.exists() {
        return Some(sidecar_path);
    }

    None
}

#[tauri::command]
pub async fn load_model(
    app_handle: tauri::AppHandle,
    model_path: String,
    gpu_device: Option<i32>,
    unload_timeout_minutes: u32,
    no_gpu: Option<bool>,
) -> Result<String, CommandError> {
    // Absent means "use the GPU": the setting is opt-in, and older callers do not send it.
    let no_gpu = no_gpu.unwrap_or(false);
    crate::analytics::run::model_loading(&model_path, !no_gpu);
    let server_state: State<'_, Mutex<ServerState>> = app_handle.state();
    let mut state_guard = server_state.lock().await;

    let process_is_alive = state_guard
        .process
        .as_mut()
        .is_some_and(crate::server::ServerProcess::is_alive);
    if !process_is_alive {
        if state_guard.process.is_some() {
            tracing::warn!("cached server process is no longer running; restarting it");
        }
        state_guard.process = None;
    }

    let cpu_variant = crate::cmd::config::cpu_variant(&app_handle);
    if state_guard
        .process
        .as_ref()
        .is_some_and(|process| process.unload_timeout_minutes() != unload_timeout_minutes || process.cpu_variant() != cpu_variant)
    {
        tracing::debug!(unload_timeout_minutes, ?cpu_variant, "restarting server to apply settings");
        // Dropping ServerProcess kills and waits for its child process via its Drop implementation.
        state_guard.process = None;
    }

    let spawn_server = |cpu_variant: crate::cmd::config::CpuVariant| -> Result<crate::server::ServerProcess> {
        let binary_path = resolve_server_binary(&app_handle)?;
        let ffmpeg_path = resolve_ffmpeg_path(&app_handle);
        crate::server::ServerProcess::spawn(&binary_path, ffmpeg_path.as_deref(), unload_timeout_minutes, cpu_variant)
    };

    // Spawn server if not running
    if state_guard.process.is_none() {
        match spawn_server(cpu_variant) {
            Ok(process) => state_guard.process = Some(process),
            Err(e) => {
                let error = command_error(e);
                crate::analytics::track_event_handle_with_props(
                    &app_handle,
                    crate::analytics::events::SERVER_SPAWN_FAILED,
                    Some(serde_json::json!({"error_message": error.message, "error_code": error.code})),
                );
                return Err(error);
            }
        }
    }

    // Load model via HTTP
    let mut load_result = {
        let server = state_guard.process.as_mut().unwrap();
        server.load_model(&model_path, gpu_device, no_gpu).await
    };

    // A CPU that advertises instructions it cannot execute kills the engine on the first
    // one, while the model loads. Once is enough to know: relaunch on the next lower build,
    // down to the one without AVX, and keep the choice that works so the next launch does
    // not die again first (#1499, #1731).
    for &lower in cpu_variant.lower() {
        let died = load_result.is_err()
            && state_guard
                .process
                .as_mut()
                .is_some_and(crate::server::ServerProcess::died_with_illegal_instruction);
        if !died {
            break;
        }
        tracing::warn!(
            to = lower.as_str(),
            "server died with an illegal instruction while loading the model; retrying on a lower CPU build"
        );
        crate::analytics::track_event_handle_with_props(
            &app_handle,
            crate::analytics::events::SERVER_CPU_BASELINE_FALLBACK,
            None,
        );
        state_guard.process = None;
        let process = spawn_server(lower)
            .context("failed to respawn server on a lower CPU build")
            .map_err(command_error)
            .inspect_err(|error| track_load_failure(&app_handle, error))?;
        state_guard.process = Some(process);
        load_result = state_guard
            .process
            .as_mut()
            .unwrap()
            .load_model(&model_path, gpu_device, no_gpu)
            .await;
        if load_result.is_ok() {
            crate::cmd::config::set_cpu_variant(&app_handle, lower).log_error();
        }
    }

    match load_result {
        Ok(()) => {
            // After a fallback the server may have answered with the CPU copy it kept.
            let loaded = state_guard.process.as_ref().and_then(|process| process.loaded_model());
            crate::analytics::run::model_loading(&model_path, loaded.map_or(!no_gpu, |model| model.gpu));
            Ok(model_path)
        }
        Err(error) if load_falls_back_to_cpu(&error, no_gpu) => {
            tracing::warn!(
                code = %error.code,
                died = error.died,
                "model load failed with GPU enabled, falling back to CPU: {}",
                error.message
            );
            respawn_on_cpu(&app_handle, &mut state_guard, &model_path, gpu_device, unload_timeout_minutes)
                .await
                .map_err(command_error)
                .inspect_err(|error| track_load_failure(&app_handle, error))?;
            Ok("gpu_fallback".to_string())
        }
        Err(error) => {
            tracing::warn!(code = %error.code, "model load failed: {}", error.message);
            let error = CommandError {
                code: error.code,
                message: error.message,
            };
            track_load_failure(&app_handle, &error);
            Err(error)
        }
    }
}

/// The load is over and failed. An engine that would not start has its own event.
fn track_load_failure(app_handle: &tauri::AppHandle, error: &CommandError) {
    crate::analytics::track_event_handle_with_props(
        app_handle,
        crate::analytics::events::MODEL_LOAD_FAILED,
        Some(crate::analytics::run::model_load_failed_props(&error.code, &error.message)),
    );
}

/// Kill the sidecar, start a fresh one and load `model_path` on the CPU. A fresh process
/// because a GPU that failed once (a lost Vulkan device, say) can leave the old one unusable.
/// The CPU copy then lasts as long as that process keeps the model: a later `load_model`
/// that does not send `no_gpu` reuses it rather than going back to the GPU.
async fn respawn_on_cpu(
    app_handle: &tauri::AppHandle,
    state: &mut ServerState,
    model_path: &str,
    gpu_device: Option<i32>,
    unload_timeout_minutes: u32,
) -> Result<()> {
    crate::analytics::run::model_loading(model_path, false);
    if let Some(mut old) = state.process.take() {
        old.kill();
    }
    let binary_path = resolve_server_binary(app_handle)?;
    let ffmpeg_path = resolve_ffmpeg_path(app_handle);
    let cpu_variant = crate::cmd::config::cpu_variant(app_handle);
    let process = crate::server::ServerProcess::spawn(&binary_path, ffmpeg_path.as_deref(), unload_timeout_minutes, cpu_variant)
        .context("failed to respawn server")?;
    Ok(state.process.insert(process).load_model(model_path, gpu_device, true).await?)
}

/// Reload the model the sidecar last loaded, on the CPU, in a fresh process. For a
/// transcription the GPU failed under; `load_model` does the same when the load itself fails.
pub(crate) async fn reload_loaded_model_on_cpu(app_handle: &tauri::AppHandle) -> Result<()> {
    let server_state: State<'_, Mutex<ServerState>> = app_handle.state();
    let mut state_guard = server_state.lock().await;
    let process = state_guard.process.as_ref().context("no server process to reload")?;
    let model = process.loaded_model().cloned().context("no model was loaded")?;
    let unload_timeout_minutes = process.unload_timeout_minutes();
    respawn_on_cpu(
        app_handle,
        &mut state_guard,
        &model.path,
        model.gpu_device,
        unload_timeout_minutes,
    )
    .await
}

#[tauri::command]
pub async fn get_gpu_devices(app_handle: tauri::AppHandle) -> CommandResult<Vec<crate::server::GpuDevice>> {
    let binary_path = resolve_server_binary(&app_handle)?;
    let devices = crate::server::list_gpu_devices(&binary_path)?;
    Ok(devices)
}

#[tauri::command]
pub async fn get_model_metadata(app_handle: tauri::AppHandle, model_path: String) -> CommandResult<crate::server::ModelMetadata> {
    let server_state: State<'_, Mutex<ServerState>> = app_handle.state();
    let mut state = server_state.lock().await;
    if state.process.as_mut().is_none_or(|process| !process.is_alive()) {
        let binary_path = resolve_server_binary(&app_handle)?;
        let ffmpeg_path = resolve_ffmpeg_path(&app_handle);
        let cpu_variant = crate::cmd::config::cpu_variant(&app_handle);
        state.process = Some(crate::server::ServerProcess::spawn(
            &binary_path,
            ffmpeg_path.as_deref(),
            5,
            cpu_variant,
        )?);
    }
    let metadata = state.process.as_ref().unwrap().model_metadata(&model_path).await?;
    crate::analytics::run::remember_engine(&model_path, &metadata.capabilities.engine);
    Ok(metadata)
}

#[tauri::command]
pub async fn get_api_base_url(server_state: State<'_, Mutex<ServerState>>) -> CommandResult<Option<String>> {
    let state = server_state.lock().await;
    Ok(state.process.as_ref().map(|process| process.base_url()))
}

#[tauri::command]
pub async fn start_api_server(
    app_handle: tauri::AppHandle,
    server_state: State<'_, Mutex<ServerState>>,
    unload_timeout_minutes: u32,
) -> CommandResult<String> {
    let mut state_guard = server_state.lock().await;
    let cpu_variant = crate::cmd::config::cpu_variant(&app_handle);
    if state_guard
        .process
        .as_ref()
        .is_some_and(|process| process.unload_timeout_minutes() != unload_timeout_minutes || process.cpu_variant() != cpu_variant)
    {
        tracing::debug!(unload_timeout_minutes, ?cpu_variant, "restarting server to apply settings");
        // Dropping ServerProcess kills and waits for its child process via its Drop implementation.
        state_guard.process = None;
    }
    if state_guard.process.is_none() {
        let binary_path = resolve_server_binary(&app_handle)?;
        let ffmpeg_path = resolve_ffmpeg_path(&app_handle);
        let process =
            crate::server::ServerProcess::spawn(&binary_path, ffmpeg_path.as_deref(), unload_timeout_minutes, cpu_variant)?;
        state_guard.process = Some(process);
    }
    let process = state_guard.process.as_ref().context("API server process missing")?;
    let base_url = process.base_url();
    // Best-effort: an agent losing the hint is not a reason to fail starting the server.
    crate::cmd::config::set_api_base_url(&app_handle, Some(&base_url)).log_error();
    Ok(base_url)
}

#[tauri::command]
pub async fn stop_api_server(app_handle: tauri::AppHandle, server_state: State<'_, Mutex<ServerState>>) -> CommandResult<bool> {
    let mut state_guard = server_state.lock().await;
    // The port dies with the process, so the hint in the config file has to go with it.
    crate::cmd::config::set_api_base_url(&app_handle, None).log_error();
    if let Some(mut process) = state_guard.process.take() {
        process.kill();
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_error(code: &str, died: bool) -> LoadError {
        LoadError {
            code: code.to_string(),
            message: "nope".to_string(),
            died,
        }
    }

    #[test]
    fn only_a_gpu_failure_falls_back_to_the_cpu() {
        assert!(load_falls_back_to_cpu(&load_error("gpu_error", false), false));
        assert!(load_falls_back_to_cpu(&load_error("gpu_out_of_memory", false), false));
        assert!(load_falls_back_to_cpu(&load_error("internal_error", true), false), "a death");
        for code in [
            "out_of_memory",
            "disk_full",
            "unsupported_model",
            "invalid_request",
            "internal_error",
            "busy",
            "server_binary_missing",
        ] {
            assert!(!load_falls_back_to_cpu(&load_error(code, false), false), "{code}");
        }
    }

    #[test]
    fn a_load_that_asked_for_the_cpu_has_nothing_to_fall_back_to() {
        assert!(!load_falls_back_to_cpu(&load_error("gpu_error", false), true));
        assert!(!load_falls_back_to_cpu(&load_error("internal_error", true), true));
    }

    #[test]
    fn a_missing_engine_says_where_and_what_else_is_gone() {
        let dir = std::env::temp_dir().join("Vibe");
        let message = engine_missing_message(&dir, true);
        assert!(message.contains(&dir.display().to_string()));
        assert!(message.contains("ffmpeg is still there"));
        assert!(engine_missing_message(&dir, false).contains("ffmpeg is missing too"));
    }

    #[test]
    fn coded_errors_keep_their_code_through_a_report() {
        let missing = eyre::Report::new(ServerApiError {
            code: SERVER_BINARY_MISSING.to_string(),
            message: "gone".to_string(),
        });
        let error = command_error(missing.wrap_err("failed to respawn server"));
        assert_eq!(error.code, "server_binary_missing");
        assert_eq!(error.message, "gone");

        let load = command_error(eyre::Report::new(load_error("out_of_memory", false)));
        assert_eq!(load.code, "out_of_memory");

        let other = command_error(eyre::eyre!("inner").wrap_err("outer"));
        assert_eq!(other.code, "internal_error");
        assert_eq!(other.message, "outer: inner");
    }
}
