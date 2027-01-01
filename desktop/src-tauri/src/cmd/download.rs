use crate::error::LogError;
use eyre::{bail, eyre, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tauri::{Emitter, Listener, Manager};

use super::app::get_models_folder;
use super::download_transfer::{
    discard_partial, meta_path, transfer, DiskFull, RetryPolicy, Transfer, TransferEnd, TransferError,
};
use super::model_paths::resolve_model_destination;
use super::ui::set_progress_bar;
use super::CommandError;
use crate::error::CommandResult;

/// GGML weights (`.bin`) start with `0x67676d6c` written little endian, so the first four bytes on
/// disk read `lmgg`. GGUF weights (`.gguf`) spell their magic out.
const GGML_MAGIC: &[u8; 4] = b"lmgg";
const GGUF_MAGIC: &[u8; 4] = b"GGUF";

/// The smallest model Vibe downloads is the Silero VAD at ~865 KiB. Anything below this is a
/// truncated stream or an HTML error page saved under a model name, never a model.
const MIN_MODEL_SIZE: u64 = 256 * 1024;

/// A locked destination (antivirus, or a server process still holding the previous model open)
/// usually clears within a second, so retry the swap before giving up.
const PUBLISH_ATTEMPTS: u32 = 5;
const PUBLISH_RETRY_DELAY: Duration = Duration::from_millis(200);

/// A `.part` nobody came back for in this long is swept. Younger ones are downloads to continue.
const PARTIAL_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The code `download_model` fails with when the connection kept dropping and the retries ran
/// out. The `.part` is kept, so asking again continues where this stopped.
pub const DOWNLOAD_INTERRUPTED: &str = "download_interrupted";

/// The code `download_model` fails with when the drive has no room for the rest of the file. The
/// `.part` is kept as well.
pub const DISK_FULL: &str = "disk_full";

/// Why a download did not finish.
#[derive(Debug)]
pub(super) enum DownloadFailure {
    /// The network gave out; trying again later continues the same file.
    Interrupted(String),
    /// No room on the drive holding this folder.
    DiskFull(DiskFull, PathBuf),
    Other(eyre::Report),
}

impl std::fmt::Display for DownloadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Interrupted(reason) => write!(f, "The connection was lost while downloading: {reason}"),
            Self::DiskFull(full, folder) => {
                write!(f, "Not enough disk space in {}: ", folder.display())?;
                if let Some(needed) = full.needed {
                    write!(f, "the download still needs {needed} bytes, ")?;
                }
                write!(f, "{} bytes are free", full.available)
            }
            Self::Other(report) => write!(f, "{report:#}"),
        }
    }
}

impl std::error::Error for DownloadFailure {}

impl From<eyre::Report> for DownloadFailure {
    fn from(report: eyre::Report) -> Self {
        Self::Other(report)
    }
}

/// What `download_model` hands the webview on failure. An interrupted download is
/// `{ code: "download_interrupted", message }`, for the inline "Connection lost — Retry"; a full
/// disk is `{ code: "disk_full", message, needed, available, folder }`, sizes in bytes; every other
/// failure is the plain text it has always been, which the existing handling reads.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum DownloadError {
    Interrupted(CommandError),
    DiskFull {
        code: &'static str,
        message: String,
        needed: Option<u64>,
        available: u64,
        folder: PathBuf,
    },
    Other(crate::error::Error),
}

impl DownloadError {
    fn from_failure(failure: DownloadFailure) -> Self {
        match failure {
            DownloadFailure::Interrupted(_) => Self::Interrupted(CommandError {
                code: DOWNLOAD_INTERRUPTED.to_string(),
                message: failure.to_string(),
            }),
            DownloadFailure::DiskFull(full, ref folder) => Self::DiskFull {
                code: DISK_FULL,
                message: failure.to_string(),
                needed: full.needed,
                available: full.available,
                folder: folder.clone(),
            },
            DownloadFailure::Other(report) => Self::Other(report.into()),
        }
    }
}

/// What a failed download is called in analytics. The webview gets a code only for an interruption.
fn failure_code(failure: &DownloadFailure) -> &'static str {
    let out_of_space = |report: &eyre::Report| {
        let mut causes = report.chain().filter_map(|cause| cause.downcast_ref::<std::io::Error>());
        causes.any(crate::recorder::io::is_disk_full)
    };
    match failure {
        DownloadFailure::Interrupted(_) => DOWNLOAD_INTERRUPTED,
        DownloadFailure::Other(report) if !out_of_space(report) => "internal_error",
        // A full disk, however it is reported.
        _ => "disk_full",
    }
}

impl<E: Into<eyre::Report>> From<E> for DownloadError {
    fn from(error: E) -> Self {
        Self::Other(crate::error::Error::from(error.into()))
    }
}

/// The `.part` files being written right now, so the sweep of leftovers never takes one from
/// under its download and two downloads never write the same one.
static ACTIVE_PARTS: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Holds a `.part` for one download; released when dropped.
#[derive(Debug)]
pub(super) struct ActivePart(PathBuf);

impl ActivePart {
    pub(super) fn claim(partial: &Path) -> Result<Self> {
        let mut active = ACTIVE_PARTS.lock().map_err(|_| eyre!("download registry poisoned"))?;
        if !active.get_or_insert_with(HashSet::new).insert(partial.to_path_buf()) {
            bail!("This file is already being downloaded");
        }
        Ok(Self(partial.to_path_buf()))
    }

    fn is_active(partial: &Path) -> bool {
        ACTIVE_PARTS
            .lock()
            .ok()
            .is_some_and(|active| active.as_ref().is_some_and(|set| set.contains(partial)))
    }
}

impl Drop for ActivePart {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE_PARTS.lock() {
            if let Some(set) = active.as_mut() {
                set.remove(&self.0);
            }
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DownloadModelResult {
    Completed { path: String },
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DownloadOutcome {
    Completed,
    Cancelled,
}

/// What the catalog claims the finished file should be. Entries the user supplies themselves (the
/// settings URL field, the `vibe://download/?url=` deep link) carry none of this, so every field is
/// optional and verification degrades to the size and magic-byte checks.
#[derive(Debug, Default, Deserialize)]
pub struct DownloadIntegrity {
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// Result of inspecting a model file already on disk. `reason` is the human readable explanation
/// shown to the user when the file turns out to be truncated or corrupt.
#[derive(Debug, Serialize)]
pub struct ModelFileCheck {
    pub path: String,
    pub valid: bool,
    pub size: u64,
    pub reason: Option<String>,
}

fn partial_path(path: &Path) -> PathBuf {
    let mut partial = path.as_os_str().to_os_string();
    partial.push(".part");
    PathBuf::from(partial)
}

pub(super) fn remove_if_exists(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context(format!("Failed to remove file {}", path.display())),
    }
}

/// Only `.bin` and `.gguf` downloads are model weights. Everything else that goes through this
/// module (yt-dlp, the legacy ONNX embedding/segmentation models) has no magic we can rely on.
fn is_model_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("bin") | Some("gguf")
    )
}

fn read_magic(path: &Path) -> Result<[u8; 4]> {
    let mut file = std::fs::File::open(path).context(format!("Failed to open {}", path.display()))?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)
        .context(format!("Failed to read the header of {}", path.display()))?;
    Ok(magic)
}

pub(super) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path).context(format!("Failed to open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .context(format!("Failed to read {} while hashing", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

/// Minimum size plus GGML/GGUF magic. This is what stands between a truncated download (or an HTML
/// error page) and a file the app hands to server as if it were a model.
pub fn validate_model_file(path: &Path) -> Result<()> {
    let size = std::fs::metadata(path)
        .context(format!("Failed to read the size of {}", path.display()))?
        .len();
    if size < MIN_MODEL_SIZE {
        bail!(
            "The model file {} is only {} bytes, so it is incomplete or corrupt",
            path.display(),
            size
        );
    }
    let magic = read_magic(path)?;
    if &magic != GGML_MAGIC && &magic != GGUF_MAGIC {
        bail!(
            "The model file {} does not start with the GGML or GGUF magic ({:02x?}), so it is corrupt or not a model",
            path.display(),
            magic
        );
    }
    Ok(())
}

/// Everything we can check once the bytes are on disk: the catalog size, the model magic and the
/// catalog hash. Called before the file is renamed into place, and again on a `.part` left behind
/// by a run that downloaded successfully but could not publish.
fn verify_finished_download(partial: &Path, destination: &Path, integrity: &DownloadIntegrity) -> Result<()> {
    let size = std::fs::metadata(partial)
        .context(format!("Failed to read the size of {}", partial.display()))?
        .len();
    if size == 0 {
        bail!("The download of {} is empty", destination.display());
    }
    if let Some(expected) = integrity.size {
        if size != expected {
            bail!("Incomplete download: expected {} bytes, the file holds {}", expected, size);
        }
    }
    if is_model_path(destination) {
        validate_model_file(partial)?;
    }
    if let Some(expected) = &integrity.sha256 {
        let actual = sha256_file(partial)?;
        if !actual.eq_ignore_ascii_case(expected) {
            bail!("Corrupt download: expected sha256 {}, got {}", expected, actual);
        }
    }
    Ok(())
}

fn try_publish(partial: &Path, destination: &Path) -> Result<()> {
    if !destination.exists() {
        return std::fs::rename(partial, destination).context(format!("Failed to move download to {}", destination.display()));
    }

    let mut backup = destination.as_os_str().to_os_string();
    backup.push(".backup");
    let backup = PathBuf::from(backup);
    remove_if_exists(&backup)?;
    std::fs::rename(destination, &backup).context(format!(
        "Failed to prepare existing file {} for replacement",
        destination.display()
    ))?;

    match std::fs::rename(partial, destination) {
        Ok(()) => {
            remove_if_exists(&backup)?;
            Ok(())
        }
        Err(error) => {
            if let Err(restore_error) = std::fs::rename(&backup, destination) {
                return Err(error).context(format!(
                    "Failed to publish {} and failed to restore the previous file: {}",
                    destination.display(),
                    restore_error
                ));
            }
            Err(error).context(format!("Failed to replace file {}", destination.display()))
        }
    }
}

/// Swap the finished `.part` in, retrying while the destination is locked. On Windows antivirus or
/// a running server can hold the old model open for a moment; the caller keeps the `.part` when this
/// still fails, so the next attempt publishes it instead of downloading the file again.
pub(super) fn publish_download(partial: &Path, destination: &Path) -> Result<()> {
    let mut attempt = 1;
    loop {
        match try_publish(partial, destination) {
            Ok(()) => return Ok(()),
            Err(error) if attempt < PUBLISH_ATTEMPTS => {
                tracing::warn!("publish attempt {attempt} for {} failed: {error:?}", destination.display());
                attempt += 1;
                std::thread::sleep(PUBLISH_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}

/// Client for every download in this module. Redirects are followed (Hugging Face and GitHub both
/// bounce to a CDN) but only to `https`, so a redirect can never downgrade the transfer to plain HTTP.
pub(super) fn download_client() -> reqwest::Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.url().scheme() != "https" {
            attempt.error("refusing to follow a redirect to a non-https URL")
        } else if attempt.previous().len() >= 10 {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder().redirect(policy).build()
}

/// Whether a `.part` found before downloading is worth the full verification: it has the size
/// the catalog names, or there is no size and only the hash can tell. With neither, any truncated
/// model would pass (the magic is at the front), so it goes through the transfer instead, where
/// the server says whether bytes are missing.
fn leftover_may_be_complete(len: u64, integrity: &DownloadIntegrity) -> bool {
    match integrity.size {
        Some(expected) => len == expected,
        None => len > 0 && integrity.sha256.is_some(),
    }
}

/// Whether an `abort_download` event stops the download to `destination`. Its payload may name one
/// file, for a cancel that must leave other downloads alone; without a name it stops every download.
fn abort_is_for(payload: &str, destination: &Path) -> bool {
    match serde_json::from_str::<Option<String>>(payload) {
        Ok(Some(filename)) => destination.file_name().is_some_and(|name| name == filename.as_str()),
        _ => true,
    }
}

/// Download `urls[0]` (or, when it fails, the mirrors after it) to `destination`, through a
/// `.part` next to it that survives a dropped connection and a restart of the app.
pub(super) async fn download_to_partial(
    app_handle: &tauri::AppHandle,
    urls: &[String],
    destination: &Path,
    integrity: &DownloadIntegrity,
    show_system_progress: bool,
) -> std::result::Result<DownloadOutcome, DownloadFailure> {
    let partial = partial_path(destination);
    let _active = ActivePart::claim(&partial)?;

    // A previous run may have finished and verified the download but failed to swap it in. Those
    // bytes are still good, so try publishing them before spending another download.
    let leftover = std::fs::metadata(&partial).map(|metadata| metadata.len()).ok();
    if let Some(len) = leftover.filter(|len| leftover_may_be_complete(*len, integrity)) {
        match verify_finished_download(&partial, destination, integrity) {
            Ok(()) => {
                tracing::info!("publishing the leftover download of {}", destination.display());
                publish_download(&partial, destination)?;
                discard_partial(&partial);
                return Ok(DownloadOutcome::Completed);
            }
            // The right size and the wrong content: nothing to continue.
            Err(error) if integrity.size == Some(len) => {
                tracing::warn!("discarding the leftover download of {}: {error:?}", destination.display());
                discard_partial(&partial);
            }
            Err(_) => tracing::info!("continuing the unfinished download of {}", destination.display()),
        }
    }

    let abort = Arc::new(AtomicBool::new(false));
    let abort_listener = abort.clone();
    let app_handle_listener = app_handle.clone();
    let listener_destination = destination.to_path_buf();
    let listener_id = app_handle.listen("abort_download", move |event| {
        if !abort_is_for(event.payload(), &listener_destination) {
            return;
        }
        if show_system_progress {
            set_progress_bar(&app_handle_listener, None).log_error();
        }
        abort_listener.store(true, Ordering::Relaxed);
    });

    let callback_limit: u64 = 1024 * 1024 * 2;
    let mut reported: Option<u64> = None;
    let mut progress = |downloaded: u64, total: u64| {
        // The first call of a response always goes out: a resumed download starts at its offset.
        let due = reported.is_none_or(|last| downloaded < last || downloaded >= last + callback_limit || downloaded == total);
        if total == 0 || !due {
            return;
        }
        reported = Some(downloaded);
        let percentage = (downloaded as f64 / total as f64) * 100.0;
        if show_system_progress {
            set_progress_bar(app_handle, Some(percentage)).log_error();
        }
        if let Some(window) = app_handle.get_webview_window("main") {
            window.emit("download_progress", (downloaded, total)).log_error();
        }
    };

    let result = match download_client() {
        Ok(client) => fill_and_verify(&client, urls, &partial, destination, integrity, &abort, &mut progress).await,
        Err(error) => Err(DownloadFailure::Other(error.into())),
    };

    app_handle.unlisten(listener_id);
    if show_system_progress {
        set_progress_bar(app_handle, None).log_error();
    }
    if result? == DownloadOutcome::Cancelled {
        return Ok(DownloadOutcome::Cancelled);
    }

    // From here the file is complete and verified, so a failure can only be a locked destination.
    // Leave the `.part` in place for the next attempt rather than throwing the download away.
    publish_download(&partial, destination)?;
    discard_partial(&partial);
    Ok(DownloadOutcome::Completed)
}

/// Transfer, then verify. What happens to the `.part` is decided here: kept when the network
/// gave out or the disk is full (the next try continues it), removed on cancel and when the content is wrong.
pub(super) async fn fill_and_verify(
    client: &reqwest::Client,
    urls: &[String],
    partial: &Path,
    destination: &Path,
    integrity: &DownloadIntegrity,
    abort: &AtomicBool,
    progress: &mut (dyn FnMut(u64, u64) + Send),
) -> std::result::Result<DownloadOutcome, DownloadFailure> {
    let policy = RetryPolicy::default();
    let mut from_zero = false;
    loop {
        let job = Transfer {
            urls,
            partial,
            expected_size: integrity.size,
            hash_checked: integrity.sha256.is_some(),
            from_zero,
            free_space: crate::disk_space::free_space,
        };
        match transfer(client, &job, &policy, abort, &mut *progress).await {
            Ok(TransferEnd::Cancelled) => {
                discard_partial(partial);
                return Ok(DownloadOutcome::Cancelled);
            }
            Err(TransferError::Interrupted(reason)) => return Err(DownloadFailure::Interrupted(reason)),
            Err(TransferError::DiskFull(full)) => {
                let folder = partial.parent().unwrap_or(partial).to_path_buf();
                return Err(DownloadFailure::DiskFull(full, folder));
            }
            Err(TransferError::Failed(report)) => return Err(DownloadFailure::Other(report)),
            Ok(TransferEnd::Completed { resumed }) => match verify_finished_download(partial, destination, integrity) {
                Ok(()) => return Ok(DownloadOutcome::Completed),
                // Pieces from two connections that do not add up to the file: the piece from
                // before may be the bad one, so one fresh download decides.
                Err(error) if resumed && !from_zero => {
                    tracing::warn!("the resumed download did not verify ({error:#}); downloading it again from the start");
                    from_zero = true;
                }
                Err(error) => {
                    discard_partial(partial);
                    return Err(DownloadFailure::Other(error));
                }
            },
        }
    }
}

#[tauri::command]
pub async fn download_model(
    app_handle: tauri::AppHandle,
    url: String,
    path: String,
    integrity: Option<DownloadIntegrity>,
    // Other places serving the same file, tried when `url` fails. Optional: older callers send none.
    mirrors: Option<Vec<String>>,
) -> std::result::Result<DownloadModelResult, DownloadError> {
    tracing::debug!("Download model invoked! with path {}", path);

    let mut urls = Vec::new();
    for candidate in std::iter::once(url).chain(mirrors.unwrap_or_default()) {
        let parsed = reqwest::Url::parse(&candidate).context("Invalid model URL")?;
        if parsed.scheme() != "https" {
            return Err(eyre!("Model downloads must use https, got {}", parsed.scheme()).into());
        }
        if !urls.contains(&parsed.to_string()) {
            urls.push(parsed.to_string());
        }
    }
    let models_folder = get_models_folder(app_handle.clone()).map_err(DownloadError::Other)?;
    let destination = resolve_model_destination(&models_folder, Path::new(&path))?;

    let integrity = integrity.unwrap_or_default();
    // A mirror is only as good as the check on what it served: without a hash, stay with the URL.
    if integrity.sha256.is_none() {
        urls.truncate(1);
    }
    let outcome = download_to_partial(&app_handle, &urls, &destination, &integrity, true)
        .await
        .inspect_err(|failure| {
            crate::analytics::track_event_handle_with_props(
                &app_handle,
                crate::analytics::events::MODEL_DOWNLOAD_FAILED,
                Some(serde_json::json!({
                    "error_code": failure_code(failure),
                    "error_message": failure.to_string(),
                    "model_name": crate::analytics::run::model_name(&path),
                })),
            );
        })
        .map_err(DownloadError::from_failure)?;
    match outcome {
        DownloadOutcome::Completed => Ok(DownloadModelResult::Completed { path }),
        DownloadOutcome::Cancelled => Ok(DownloadModelResult::Cancelled),
    }
}

/// Validate model files that are already installed. Legacy downloads (before the `.part` scheme)
/// wrote straight to the final name, so a truncated file from back then is still sitting in the
/// models folder looking perfectly installed.
#[tauri::command]
pub fn check_model_files(paths: Vec<String>) -> CommandResult<Vec<ModelFileCheck>> {
    Ok(check_model_files_in(paths))
}

/// Read-only: existence, size and the 4 magic bytes. Not confined to the models folder, because the
/// selected model may legitimately live elsewhere (an older folder, a hand-edited config).
fn check_model_files_in(paths: Vec<String>) -> Vec<ModelFileCheck> {
    paths
        .into_iter()
        .map(|path| {
            let size = std::fs::metadata(&path).map(|metadata| metadata.len()).unwrap_or(0);
            match validate_model_file(Path::new(&path)) {
                Ok(()) => ModelFileCheck {
                    path,
                    valid: true,
                    size,
                    reason: None,
                },
                Err(error) => ModelFileCheck {
                    path,
                    valid: false,
                    size,
                    reason: Some(error.to_string()),
                },
            }
        })
        .collect()
}

/// Delete `*.part` files nobody came back for. A partial download is resumed by the next attempt,
/// so only the ones older than a week go, and never the one a download is writing right now.
/// Only the models folder itself is swept.
#[tauri::command]
pub fn cleanup_partial_downloads(app_handle: tauri::AppHandle, folder: String) -> CommandResult<Vec<String>> {
    let models_folder = get_models_folder(app_handle)?;
    cleanup_partial_downloads_in(&models_folder, folder, PARTIAL_MAX_AGE, SystemTime::now())
}

fn cleanup_partial_downloads_in(
    models_folder: &Path,
    folder: String,
    max_age: Duration,
    now: SystemTime,
) -> CommandResult<Vec<String>> {
    let mut removed = Vec::new();
    let canonical = match std::fs::canonicalize(&folder) {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(removed),
        Err(error) => {
            return Err(error)
                .context(format!("Failed to read the models folder {folder}"))
                .map_err(Into::into)
        }
    };
    let expected = std::fs::canonicalize(models_folder).context("Failed to resolve the models folder")?;
    if canonical != expected {
        return Err(eyre!("{folder} is not the models folder").into());
    }
    let entries = match std::fs::read_dir(&canonical) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(removed),
        Err(error) => {
            return Err(error)
                .context(format!("Failed to read the models folder {folder}"))
                .map_err(Into::into)
        }
    };
    let cutoff = now.checked_sub(max_age).unwrap_or(SystemTime::UNIX_EPOCH);
    let has_extension = |path: &Path, wanted: &str| path.extension().and_then(|extension| extension.to_str()) == Some(wanted);

    let paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    for path in paths.iter().filter(|path| has_extension(path, "part")) {
        // The folder may be reached through a link; downloads register the path they were given.
        let active =
            ActivePart::is_active(path) || ActivePart::is_active(&models_folder.join(path.file_name().unwrap_or_default()));
        let old = std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified < cutoff);
        if active || !old {
            continue;
        }
        match std::fs::remove_file(path) {
            Ok(()) => removed.push(path.to_string_lossy().to_string()),
            Err(error) => tracing::warn!("failed to remove the stale download {}: {error}", path.display()),
        }
    }
    // `<name>.part.meta` is only of use next to its `.part`.
    for path in paths.iter().filter(|path| has_extension(path, "meta")) {
        let part = path.with_extension("");
        if has_extension(&part, "part") && !part.exists() && meta_path(&part) == *path {
            std::fs::remove_file(path).log_error();
        }
    }

    Ok(removed)
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
