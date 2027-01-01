//! Deno, which yt-dlp runs YouTube's JavaScript challenges with. Without a runtime YouTube links
//! lose formats, and some fail. It is downloaded once, next to yt-dlp, and only after a YouTube link
//! failed without it (`downloadWithFallback` in the webview): a link that works never waits for it.
//!
//! yt-dlp needs Deno 2.3.0 or newer, and starts it without file or network access. The challenge
//! scripts themselves (yt-dlp-ejs) are inside the official yt-dlp executables Vibe downloads, so
//! nothing else is fetched: <https://github.com/yt-dlp/yt-dlp/wiki/EJS>.

use super::download::{publish_download, remove_if_exists, sha256_file, ActivePart};
use super::download_transfer::{discard_partial, transfer, RetryPolicy, Transfer, TransferEnd, TransferError};
use crate::error::{CommandResult, LogError};
use eyre::{bail, eyre, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Listener, Manager};

/// To update: change this and every hash in [`BUILDS`]. Installed copies of other versions are
/// removed once the new one is in place.
const VERSION: &str = "2.9.10";

/// The executable is about 84 MB on a Mac with Apple silicon. Nothing larger than this is ever written.
const MAX_BINARY_SIZE: u64 = 300 * 1024 * 1024;

/// One official build.
struct Build {
    os: &'static str,
    arch: &'static str,
    target: &'static str,
    zip_size: u64,
    zip_sha256: &'static str,
    /// Of the executable inside the zip: what an installed copy is checked against before use.
    binary_sha256: &'static str,
}

/// From the `deno-<target>.zip.sha256sum` and `deno-<target>.sha256sum` files of
/// <https://github.com/denoland/deno/releases/tag/v2.9.10>; the sizes are those of its assets.
const BUILDS: [Build; 6] = [
    Build {
        os: "macos",
        arch: "aarch64",
        target: "aarch64-apple-darwin",
        zip_size: 39_611_127,
        zip_sha256: "ca251cc3a3e5372d6e3e45fe897f618b85b810996d23397d5c07c2581e7d0b85",
        binary_sha256: "90b73e204e819c4acdc3ee8be3cbff1730c42a64789dbd0914b6f92523d81c4d",
    },
    Build {
        os: "macos",
        arch: "x86_64",
        target: "x86_64-apple-darwin",
        zip_size: 44_117_220,
        zip_sha256: "23cf3f22b41bed39eb3b417f75420125241a6813f82d2e13c582b3d7da54f26c",
        binary_sha256: "3ad871be538d91ea5fcba987fe85baaff15e2ebbe02726d392e1395a7fae2949",
    },
    Build {
        os: "linux",
        arch: "aarch64",
        target: "aarch64-unknown-linux-gnu",
        zip_size: 40_843_093,
        zip_sha256: "1bd35139f9c0834e9b79d251584109cbe645954262f6378de313dae527d98e2c",
        binary_sha256: "a72e11920836981a83b020911a006e95c6c61c68bbb5314f48a48c3312b9fba5",
    },
    Build {
        os: "linux",
        arch: "x86_64",
        target: "x86_64-unknown-linux-gnu",
        zip_size: 43_006_120,
        zip_sha256: "8ce63c0f2940d01c56d01c24669876398f2308ace98791f0648e882e09cb2b63",
        binary_sha256: "33a65bff89cc744cdd766078f37b5076e0b1f3b1b3b0c18d1ef1c0025c0638c2",
    },
    Build {
        os: "windows",
        arch: "x86_64",
        target: "x86_64-pc-windows-msvc",
        zip_size: 44_231_544,
        zip_sha256: "a450f28de01bcad49005eb4a1963883e871c19a0a1f642292882e5d079f3482d",
        binary_sha256: "428008ea031e5de664a50d321e1f628bde45d6d40d333e861868b1af412340b2",
    },
    Build {
        os: "windows",
        arch: "aarch64",
        target: "aarch64-pc-windows-msvc",
        zip_size: 41_973_695,
        zip_sha256: "e596785f62cff5b634258f31b09bb13dc4ed5d545e8a6daad387d48821ca009f",
        binary_sha256: "377266a4225d335da3593aff6297df767cd2e8f8d731b0eb6a6c264d9329daae",
    },
];

impl Build {
    fn current() -> Option<&'static Build> {
        BUILDS
            .iter()
            .find(|build| build.os == std::env::consts::OS && build.arch == std::env::consts::ARCH)
    }

    fn url(&self) -> String {
        format!(
            "https://github.com/denoland/deno/releases/download/v{VERSION}/deno-{}.zip",
            self.target
        )
    }

    fn exe_suffix(&self) -> &'static str {
        if self.os == "windows" {
            ".exe"
        } else {
            ""
        }
    }

    /// The version is in the name, so that a newer Vibe does not take an older copy for its own.
    fn installed_path(&self, folder: &Path) -> PathBuf {
        folder.join(format!("deno-{VERSION}{}", self.exe_suffix()))
    }
}

/// Less patient than a model download: the link can be tried without the runtime, and the user is
/// waiting for it.
fn retry_policy() -> RetryPolicy {
    RetryPolicy {
        max_failures: 3,
        base_delay: Duration::from_secs(1),
        max_delay: Duration::from_secs(3),
        connect_timeout: Duration::from_secs(10),
        read_timeout: Duration::from_secs(20),
    }
}

/// Whether this yt-dlp knows `--js-runtimes`. An older one refuses to start with it, so an unknown
/// version counts as too old.
pub(super) fn is_supported_by(ytdlp_version: Option<&str>) -> bool {
    // Release tags are zero-padded dates, so they sort as text.
    ytdlp_version.is_some_and(|version| super::ytdlp::validate_version_tag(version).is_ok() && version >= "2025.11.12")
}

/// The installed runtime, if it is there and is the official one. A damaged copy is never started;
/// the next [`ensure`] replaces it.
pub(super) fn installed(folder: &Path) -> Option<PathBuf> {
    Build::current().and_then(|build| installed_build(folder, build))
}

fn installed_build(folder: &Path, build: &Build) -> Option<PathBuf> {
    let path = build.installed_path(folder);
    let stamp = file_stamp(&path)?;
    let verified = folder.join(format!("deno-{VERSION}.verified"));
    // Hashing reads the whole file, so it is done once, and again only when the file changed. Who
    // could forge this record could as well replace yt-dlp beside it.
    if std::fs::read_to_string(&verified).is_ok_and(|known| known == stamp) {
        return Some(path);
    }
    match sha256_file(&path) {
        Ok(hash) if hash == build.binary_sha256 => {
            std::fs::write(&verified, stamp).log_error();
            Some(path)
        }
        Ok(_) => {
            tracing::warn!("{} is damaged", path.display());
            None
        }
        Err(error) => {
            tracing::warn!("cannot read {}: {error:#}", path.display());
            None
        }
    }
}

/// Size and modification time; `None` when there is no such file.
fn file_stamp(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok().filter(|metadata| metadata.is_file())?;
    let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{} {}", metadata.len(), modified.as_nanos()))
}

/// Makes sure the runtime is in `folder`. `None` when cancelled.
async fn ensure(
    folder: &Path,
    build: &Build,
    urls: &[String],
    cancel: &AtomicBool,
    progress: &mut (dyn FnMut(u64, u64) + Send),
) -> Result<Option<PathBuf>> {
    let path = build.installed_path(folder);
    let partial = folder.join(format!("deno-{VERSION}.zip.part"));
    let _active = ActivePart::claim(&partial)?;
    if let Some(path) = installed_build(folder, build) {
        return Ok(Some(path));
    }
    std::fs::create_dir_all(folder).context("Failed to create the data directory")?;

    if !fetch_zip(&partial, build, urls, cancel, progress).await? {
        return Ok(None);
    }
    // The zip stays when this fails (a full disk, a locked file), so the next try starts from here.
    unpack(&partial, build, &path)?;
    discard_partial(&partial);
    // Just checked while it was written.
    if let Some(stamp) = file_stamp(&path) {
        std::fs::write(folder.join(format!("deno-{VERSION}.verified")), stamp).log_error();
    }
    remove_other_versions(folder, &path);
    Ok(Some(path))
}

/// Fills `partial` with the verified zip, continuing what an earlier try left. `false` when cancelled.
async fn fetch_zip(
    partial: &Path,
    build: &Build,
    urls: &[String],
    cancel: &AtomicBool,
    progress: &mut (dyn FnMut(u64, u64) + Send),
) -> Result<bool> {
    let client = super::download::download_client()?;
    // What was on disk may be damaged without being short: then one fresh download decides.
    let mut from_zero = false;
    loop {
        let had_bytes = !from_zero && std::fs::metadata(partial).is_ok_and(|metadata| metadata.len() > 0);
        let job = Transfer {
            urls,
            partial,
            expected_size: Some(build.zip_size),
            hash_checked: true,
            from_zero,
            free_space: crate::disk_space::free_space,
        };
        match transfer(&client, &job, &retry_policy(), cancel, &mut *progress).await {
            Ok(TransferEnd::Completed { .. }) => {}
            Ok(TransferEnd::Cancelled) => {
                discard_partial(partial);
                return Ok(false);
            }
            Err(TransferError::Interrupted(reason)) => bail!("The connection was lost: {reason}"),
            Err(TransferError::DiskFull(full)) => bail!("Not enough disk space: {} bytes are free", full.available),
            Err(TransferError::Failed(report)) => return Err(report),
        }
        let hash = sha256_file(partial)?;
        if hash == build.zip_sha256 {
            return Ok(true);
        }
        discard_partial(partial);
        if !had_bytes {
            bail!("Corrupt download: expected sha256 {}, got {hash}", build.zip_sha256);
        }
        from_zero = true;
    }
}

/// Puts the executable from `zip` at `path`, by way of a file beside it, so that `path` is always
/// either absent or complete.
fn unpack(zip: &Path, build: &Build, path: &Path) -> Result<()> {
    let unfinished = path.with_file_name(format!("deno-{VERSION}.new"));
    // From a run that was killed here.
    remove_if_exists(&unfinished)?;
    let result = extract_binary(zip, build, &unfinished).and_then(|()| publish_download(&unfinished, path));
    if result.is_err() {
        remove_if_exists(&unfinished).log_error();
    }
    result
}

/// Writes the one expected entry of `zip` to `out`. No name in the archive decides where anything
/// is written, and nothing but the expected bytes passes.
fn extract_binary(zip: &Path, build: &Build, out: &Path) -> Result<()> {
    let name = format!("deno{}", build.exe_suffix());
    let file = File::open(zip).context(format!("Failed to open {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("Failed to read the Deno archive")?;
    let entry = archive
        .by_name(&name)
        .context(format!("There is no {name} in the Deno archive"))?;
    let size = entry.size();
    if !entry.is_file() || size > MAX_BINARY_SIZE {
        bail!("{name} in the Deno archive is not the expected file ({size} bytes)");
    }
    if let Some(free) = out
        .parent()
        .and_then(crate::disk_space::free_space)
        .filter(|free| *free < size)
    {
        bail!("Not enough disk space: {size} bytes are needed, {free} are free");
    }

    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
    let mut file = options.open(out).context(format!("Failed to create {}", out.display()))?;
    // The size in the header is only a claim.
    let mut entry = entry.take(MAX_BINARY_SIZE + 1);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut written = 0u64;
    loop {
        let read = entry.read(&mut buffer).context("Failed to unpack Deno")?;
        if read == 0 {
            break;
        }
        written += read as u64;
        if written > MAX_BINARY_SIZE {
            bail!("{name} in the Deno archive is too large");
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .context(format!("Failed to write {}", out.display()))?;
    }
    let hash = hex::encode(hasher.finalize());
    if hash != build.binary_sha256 {
        bail!(
            "Unexpected Deno executable: expected sha256 {}, got {hash}",
            build.binary_sha256
        );
    }
    file.sync_all().context(format!("Failed to write {}", out.display()))
}

/// `deno-2.9.10`, `deno-2.9.10.exe`, `deno-2.9.10.zip.part` and so on: names only this file makes.
fn is_runtime_file(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("deno-") else {
        return false;
    };
    let version = ["", ".exe", ".new", ".verified", ".zip.part", ".exe.backup", ".backup"]
        .iter()
        .filter_map(|suffix| rest.strip_suffix(suffix))
        .find(|version| version.split('.').count() == 3);
    version.is_some_and(|version| {
        version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

fn remove_other_versions(folder: &Path, current: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let verified = path
            .file_name()
            .is_some_and(|name| name == format!("deno-{VERSION}.verified").as_str());
        if path != current && !verified && entry.file_name().to_str().is_some_and(is_runtime_file) {
            remove_if_exists(&path).log_error();
        }
    }
}

/// Called when a YouTube link failed in a way a runtime may fix: downloads it unless it is there.
/// `false` when it cannot be used (no build for this system, a yt-dlp that is too old) or the user
/// cancelled. Progress goes out as `js-runtime-progress` (percent); `ytdlp-cancel` stops it.
#[tauri::command]
pub async fn prepare_js_runtime(app_handle: AppHandle, ytdlp_version: Option<String>) -> CommandResult<bool> {
    if !is_supported_by(ytdlp_version.as_deref()) {
        tracing::info!("yt-dlp {ytdlp_version:?} cannot use a JavaScript runtime");
        return Ok(false);
    }
    let Some(build) = Build::current() else {
        tracing::info!("there is no Deno for this system, so YouTube links go without it");
        return Ok(false);
    };
    let folder = app_handle.path().app_local_data_dir().context("Can't get data directory")?;

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_listener = cancel.clone();
    let listener = app_handle.listen("ytdlp-cancel", move |_| cancel_listener.store(true, Ordering::Relaxed));
    let mut reported = None;
    let mut progress = |downloaded: u64, total: u64| {
        let percent = (downloaded * 100).checked_div(total);
        if percent.is_some() && percent != reported {
            reported = percent;
            app_handle.emit("js-runtime-progress", percent).log_error();
        }
    };
    let result = ensure(&folder, build, &[build.url()], &cancel, &mut progress).await;
    app_handle.unlisten(listener);
    if let Err(error) = &result {
        tracing::warn!("no JavaScript runtime for yt-dlp: {error:#}");
    }
    result
        .map(|path| path.is_some())
        .map_err(|error| eyre!("Failed to install Deno {VERSION}: {error:#}").into())
}

#[cfg(test)]
#[path = "js_runtime_tests.rs"]
mod tests;
