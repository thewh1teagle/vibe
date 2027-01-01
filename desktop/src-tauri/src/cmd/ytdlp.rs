use crate::ffmpeg::{get_vibe_temp_folder, recording_ffmpeg_path};
use eyre::{eyre, Context, ContextCompat, Result};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::error::LogError;

use super::download::{download_client, download_to_partial, DownloadIntegrity, DownloadOutcome};

use super::{js_runtime, process_tree};
use crate::error::CommandResult;
use std::process::{ChildStderr, ChildStdout, Command, Stdio};

pub(super) fn get_binary_name() -> &'static str {
    if cfg!(windows) {
        if cfg!(target_arch = "aarch64") {
            "yt-dlp_arm64.exe"
        } else {
            "yt-dlp.exe"
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "aarch64") {
            "yt-dlp_linux_aarch64"
        } else {
            "yt-dlp_linux"
        }
    } else {
        "yt-dlp_macos"
    }
}

#[tauri::command]
pub async fn get_latest_ytdlp_version() -> CommandResult<String> {
    // A failed link waits for this answer, so a blocked GitHub must not hold it up for long.
    let client = reqwest::Client::builder()
        .user_agent("vibe-app")
        .timeout(Duration::from_secs(10))
        .build()?;
    let resp = client
        .get("https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest")
        .send()
        .await?
        .error_for_status()?;
    let json: Value = resp.json().await?;
    let tag = json["tag_name"]
        .as_str()
        .context("missing tag_name in latest release response")?
        .to_string();
    Ok(tag)
}

#[tauri::command]
pub fn get_temp_path(ext: String) -> String {
    let mut base_path = get_vibe_temp_folder();
    let extension = ext.trim_start_matches('.');
    let extension =
        if !extension.is_empty() && extension.len() <= 10 && extension.chars().all(|character| character.is_ascii_alphanumeric())
        {
            extension.to_ascii_lowercase()
        } else {
            "m4a".to_string()
        };

    base_path.push(format!(
        "{}-{}.{}",
        crate::ffmpeg::get_local_time(),
        crate::ffmpeg::random_string(10),
        extension
    ));
    base_path.to_string_lossy().to_string()
}

/// Only a plain http(s) link may reach yt-dlp. Anything else — `--exec=...`, `-a file`, `file://` —
/// would be read as an option or a local resource. Returns the normalized URL.
fn validate_media_url(url: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| eyre!("Not a valid http or https link: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none_or(str::is_empty) {
        return Err(eyre!("Not a valid http or https link: {url}"));
    }
    Ok(parsed.to_string())
}

/// yt-dlp writes wherever `-o` says, so the output must be a file directly in the staging folder.
fn validate_out_path(out_path: &str, staging: &Path) -> Result<PathBuf> {
    let path = Path::new(out_path);
    if !path.is_absolute() || path.components().any(|component| matches!(component, Component::ParentDir)) {
        return Err(eyre!("Download path {out_path} is not inside the staging folder"));
    }
    let file_name = path.file_name().context("Download path has no file name")?;
    let parent = path.parent().context("Download path has no parent folder")?;
    let parent = std::fs::canonicalize(parent).context(format!("Failed to resolve {}", parent.display()))?;
    let staging = std::fs::canonicalize(staging).context("Failed to resolve the staging folder")?;
    if parent != staging {
        return Err(eyre!("Download path {out_path} is not inside the staging folder"));
    }
    Ok(parent.join(file_name))
}

/// yt-dlp release tags are dates, `2025.01.15`, sometimes with one more numeric segment.
pub(super) fn validate_version_tag(version: &str) -> Result<()> {
    let parts: Vec<&str> = version.split('.').collect();
    let digits =
        |part: &str, min: usize, max: usize| (min..=max).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit());
    let valid = matches!(parts.len(), 3 | 4)
        && digits(parts[0], 4, 4)
        && digits(parts[1], 2, 2)
        && digits(parts[2], 2, 2)
        && parts.get(3).is_none_or(|extra| digits(extra, 1, 10));
    if !valid {
        return Err(eyre!("Invalid yt-dlp version: {version}"));
    }
    Ok(())
}

/// Finds the hash for `asset` in a release's `SHA2-256SUMS` (`<hex>  <name>` per line, `sha256sum`
/// format). Missing or conflicting entries are an error: the binary is never installed unverified.
fn parse_sha256_sums(sums: &str, asset: &str) -> Result<String> {
    let mut found: Option<String> = None;
    for line in sums.lines() {
        let mut fields = line.split_whitespace();
        let (Some(hash), Some(name), None) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        if name.trim_start_matches('*') != asset {
            continue;
        }
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(eyre!("Malformed checksum for {asset} in SHA2-256SUMS"));
        }
        let hash = hash.to_ascii_lowercase();
        if found.as_ref().is_some_and(|previous| *previous != hash) {
            return Err(eyre!("Conflicting checksums for {asset} in SHA2-256SUMS"));
        }
        found = Some(hash);
    }
    found.ok_or_else(|| eyre!("No checksum for {asset} in SHA2-256SUMS"))
}

/// Install the given yt-dlp release into the app data folder. The URL, asset and destination are
/// fixed here; the webview only picks the tag. The binary is checked against the release's own
/// `SHA2-256SUMS` before it replaces the installed one.
#[tauri::command]
pub async fn download_ytdlp(app_handle: AppHandle, version: String) -> CommandResult<()> {
    validate_version_tag(&version)?;
    let asset = get_binary_name();
    let base = format!("https://github.com/yt-dlp/yt-dlp/releases/download/{version}");

    let sums = download_client()?
        .get(format!("{base}/SHA2-256SUMS"))
        .send()
        .await?
        .error_for_status()
        .context("Failed to download SHA2-256SUMS for yt-dlp")?
        .text()
        .await?;
    let sha256 = parse_sha256_sums(&sums, asset)?;

    let folder = app_handle.path().app_local_data_dir().context("Can't get data directory")?;
    std::fs::create_dir_all(&folder).context("Failed to create the data directory")?;
    let integrity = DownloadIntegrity {
        size: None,
        sha256: Some(sha256),
    };
    match download_to_partial(
        &app_handle,
        &[format!("{base}/{asset}")],
        &folder.join(asset),
        &integrity,
        false,
    )
    .await?
    {
        DownloadOutcome::Completed => Ok(()),
        DownloadOutcome::Cancelled => Err(eyre!("Download cancelled").into()),
    }
}

/// What yt-dlp is asked to do: fetch one file with the audio in it to `source`, and nothing else.
/// Its own `-x` is not used: it reads the codec by parsing ffprobe or ffmpeg output, and reports
/// every problem there (no audio track, an ffmpeg that does not start) as a missing ffprobe, which
/// Vibe does not ship. `--fixup never` because the repairs want ffprobe too, and [`convert_audio`]
/// rewrites the file anyway. Without `js_runtime` yt-dlp looks for a Deno on the PATH by itself.
fn download_args(tools: &Tools, source: &Path, url: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "--progress-template",
        "{\"progress\": \"%(progress.percent)s\", \"total_bytes\": \"%(progress.total_bytes)s\", \"progress_str\": \"%(progress._percent_str)s\"}\n",
        "--no-playlist",
        "--no-update",
        "--ignore-config",
        "--fixup",
        "never",
        // AAC first: it goes into the .m4a as it is.
        "-f",
        "bestaudio[ext=m4a]/bestaudio/best",
        // Some streams are fetched through ffmpeg.
        "--ffmpeg-location",
    ]
    .map(String::from)
    .to_vec();
    args.extend([
        tools.ffmpeg.to_string_lossy().into_owned(),
        "-o".to_string(),
        // `-o` is a template, where a literal percent sign is doubled.
        source.to_string_lossy().replace('%', "%%"),
    ]);
    if let Some(js_runtime) = &tools.js_runtime {
        args.extend(["--js-runtimes".to_string(), format!("deno:{}", js_runtime.display())]);
        // The streams YouTube gives this client answer 403 now and then. Only with a runtime: it is
        // the one client yt-dlp has without. https://github.com/yt-dlp/yt-dlp/issues/18323
        if tools.skip_visionos {
            args.extend(["--extractor-args", "youtube:player_client=default,-visionos"].map(String::from));
        }
    }
    args.extend([
        // Everything after `--` is a URL, never an option.
        "--".to_string(),
        url.to_string(),
    ]);
    args
}

/// Reads a child's stderr while it runs, so that a chatty one cannot fill the pipe and hang.
fn drain_stderr(stderr: Option<ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).trim().to_string()
    })
}

/// Put the audio track of `source` into the .m4a at `out`: copied when it is a codec .m4a can hold
/// (AAC), else encoded. Returns early, with no error, when `cancel` is set.
fn convert_audio(ffmpeg: &Path, source: &Path, out: &Path, cancel: &AtomicBool) -> Result<()> {
    let mut failure = String::new();
    for codec in ["copy", "aac"] {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-i"])
            .arg(source)
            .args(["-map", "0:a:0", "-c:a", codec, "-f", "ipod"])
            .arg(out)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        let mut child = process_tree::spawn(&mut cmd).context(format!("Failed to start {}", ffmpeg.display()))?;
        let stderr = drain_stderr(child.stderr.take());
        let Some(status) = process_tree::wait_or_cancel(&mut child, cancel)? else {
            return Ok(());
        };
        let stderr = stderr.join().unwrap_or_default();
        if status.success() {
            return Ok(());
        }
        if stderr.contains("matches no streams") {
            // The webview recognizes this sentence (`linkFailureMessage`).
            return Err(eyre!("The link has no audio track"));
        }
        failure = format!("{status}: {stderr}");
    }
    Err(eyre!("Failed to convert the downloaded audio ({failure})"))
}

fn remove_staged(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("failed to remove {}: {error}", path.display());
            false
        }
        _ => true,
    }
}

/// Remove what yt-dlp fetched or was fetching: `source` itself, and what it keeps beside it until the
/// download is complete (`.part`, `.ytdl`, `.part-Frag3`). The name is random, so all of it is ours.
/// On Windows a file can stay locked for a moment after the process that wrote it was killed: worth
/// a few tries.
fn remove_source(source: &Path) {
    let (Some(dir), Some(name)) = (source.parent(), source.file_name().and_then(|name| name.to_str())) else {
        return;
    };
    let is_ours = |file: &std::ffi::OsStr| {
        let rest = file.to_str().and_then(|file| file.strip_prefix(name));
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    for _ in 0..10 {
        let mut all_removed = true;
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if is_ours(&entry.file_name()) {
                all_removed &= remove_staged(&entry.path());
            }
        }
        if all_removed {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Passes yt-dlp's progress lines on to the webview until its output ends.
fn report_progress(stdout: ChildStdout, progress: impl Fn(f32)) {
    // yt-dlp can print bytes that are not UTF-8 (a title in the platform's code page on
    // Windows), and `lines()` would stop at the first one.
    for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if !line.starts_with("{\"progress") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let percentage = value["progress_str"].as_str().unwrap_or_default().replace('%', "");
        if let Ok(percentage) = percentage.trim().parse::<f32>() {
            progress(percentage);
        }
    }
}

#[tauri::command]
pub async fn download_audio(
    app_handle: AppHandle,
    url: String,
    out_path: String,
    ytdlp_version: Option<String>,
    skip_visionos: bool,
) -> CommandResult<()> {
    tracing::debug!("download audio {}", url);
    let url = validate_media_url(&url)?;
    let out_path = validate_out_path(&out_path, &get_vibe_temp_folder())?;
    let folder = app_handle.path().app_local_data_dir().context("Can't get data directory")?;
    let path = folder.join(get_binary_name());
    tracing::debug!("path is {}", path.display());
    let ffmpeg_path = recording_ffmpeg_path(&app_handle).context("ffmpeg was not found")?;

    let cancel_flag = std::sync::Arc::new(AtomicBool::new(false));
    let cancel_flag_c = cancel_flag.clone();
    app_handle.once("ytdlp-cancel", move |_| {
        cancel_flag_c.store(true, Ordering::Relaxed);
    });

    let tools = Tools {
        ytdlp: &path,
        ffmpeg: &ffmpeg_path,
        // Once it is there, for every link: a page of another site may hold a YouTube video.
        js_runtime: js_runtime::installed(&folder).filter(|_| js_runtime::is_supported_by(ytdlp_version.as_deref())),
        skip_visionos,
    };
    fetch_audio(&tools, &url, &out_path, &cancel_flag, move |percentage| {
        app_handle
            .emit("ytdlp-progress", percentage)
            .context("failed to emit")
            .log_error();
    })?;
    Ok(())
}

/// The programs a link is downloaded with.
pub(super) struct Tools<'a> {
    pub ytdlp: &'a Path,
    pub ffmpeg: &'a Path,
    pub js_runtime: Option<PathBuf>,
    pub skip_visionos: bool,
}

/// Downloads the audio of `url` to the .m4a at `out_path`. Returns with no error, and no file, when
/// `cancel` is set.
pub(super) fn fetch_audio(
    tools: &Tools,
    url: &str,
    out_path: &Path,
    cancel: &AtomicBool,
    on_progress: impl Fn(f32) + Clone + Send + 'static,
) -> Result<()> {
    match run_ytdlp(tools, url, out_path, cancel, on_progress.clone()) {
        // The recorded version was wrong, and this yt-dlp is too old for the option.
        Err(error) if tools.js_runtime.is_some() && error.to_string().contains("no such option: --js-runtimes") => {
            let tools = Tools {
                js_runtime: None,
                ..*tools
            };
            run_ytdlp(&tools, url, out_path, cancel, on_progress)
        }
        result => result,
    }
}

fn run_ytdlp(
    tools: &Tools,
    url: &str,
    out_path: &Path,
    cancel: &AtomicBool,
    on_progress: impl Fn(f32) + Send + 'static,
) -> Result<()> {
    // What yt-dlp fetched, before it becomes the .m4a. Swept like any staged file if Vibe dies here.
    let source = out_path.with_extension("source");

    // Set permission
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(tools.ytdlp)?;
        let mut perm = meta.permissions();
        // chmod +x
        perm.set_mode(0o755);
        std::fs::set_permissions(tools.ytdlp, perm)?;
    }

    let mut cmd = Command::new(tools.ytdlp);
    cmd.args(download_args(tools, &source, url))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if tools.js_runtime.is_some() {
        // yt-dlp hands these on to Deno. Its cache would otherwise go to the user's own Deno folder.
        cmd.env("DENO_DIR", out_path.with_file_name("deno-cache"))
            .env("DENO_NO_UPDATE_CHECK", "1");
    }

    let mut child = process_tree::spawn(&mut cmd)?;
    let stderr = drain_stderr(child.stderr.take());
    let progress = child
        .stdout
        .take()
        .map(|stdout| std::thread::spawn(move || report_progress(stdout, on_progress)));

    let Some(ret) = process_tree::wait_or_cancel(&mut child, cancel)? else {
        remove_source(&source);
        return Ok(());
    };
    // Its last lines belong to this link, not to the next one.
    if let Some(progress) = progress {
        let _ = progress.join();
    }
    if !ret.success() {
        let stderr = stderr.join().unwrap_or_default();
        tracing::error!("yt-dlp failed ({ret}): {stderr}");
        remove_source(&source);
        return Err(eyre!("Failed to download audio: {stderr}"));
    }

    let converted = convert_audio(tools.ffmpeg, &source, out_path, cancel);
    remove_source(&source);
    if converted.is_err() || cancel.load(Ordering::Relaxed) {
        remove_staged(out_path);
    }
    converted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn download_paths_are_always_staged_in_vibe_temp() {
        let path = PathBuf::from(get_temp_path("m4a".to_string()));

        assert_eq!(path.parent(), Some(get_vibe_temp_folder().as_path()));
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("m4a"));
    }

    #[test]
    fn concurrent_downloads_receive_distinct_safe_paths() {
        let first = get_temp_path("../wav".to_string());
        let second = get_temp_path("../wav".to_string());

        assert_ne!(first, second);
        assert_eq!(PathBuf::from(first).extension().and_then(|ext| ext.to_str()), Some("m4a"));
    }

    #[test]
    fn media_urls_must_be_http_or_https() {
        assert!(validate_media_url("http://example.com/watch?v=1").is_ok());
        assert!(validate_media_url("https://www.youtube.com/watch?v=abc").is_ok());
        for bad in [
            "--exec=touch /tmp/x",
            "-a",
            "file:///etc/passwd",
            "",
            "ftp://example.com/a",
            "https://",
            "example.com",
        ] {
            assert!(validate_media_url(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn out_path_must_sit_directly_in_the_staging_folder() {
        let staging = get_vibe_temp_folder();
        assert!(validate_out_path(&get_temp_path("m4a".to_string()), &staging).is_ok());
        let escape = staging.join("..").join("evil.m4a");
        assert!(validate_out_path(&escape.to_string_lossy(), &staging).is_err());
        let elsewhere = std::env::current_dir().unwrap().join("evil.m4a");
        assert!(validate_out_path(&elsewhere.to_string_lossy(), &staging).is_err());
        assert!(validate_out_path("evil.m4a", &staging).is_err());
        assert!(validate_out_path("", &staging).is_err());
    }

    #[test]
    fn yt_dlp_only_downloads_and_never_needs_ffprobe() {
        let url = "https://example.com/watch?v=1";
        let source = Path::new("/tmp/100% me/a.source");
        let mut tools = Tools {
            ytdlp: Path::new("/app/yt-dlp"),
            ffmpeg: Path::new("/app/ffmpeg"),
            js_runtime: None,
            skip_visionos: true,
        };
        let plain = download_args(&tools, source, url);
        let args = plain.clone();
        assert!(
            !args.contains(&"--extractor-args".to_string()),
            "no client is left without a runtime"
        );
        assert!(!args.contains(&"--js-runtimes".to_string()));
        assert!(!args
            .iter()
            .any(|arg| ["-x", "--extract-audio", "--audio-format"].contains(&arg.as_str())));
        let after = |flag: &str| args[args.iter().position(|arg| arg == flag).unwrap() + 1].as_str();
        assert_eq!(after("--fixup"), "never");
        assert_eq!(after("--ffmpeg-location"), "/app/ffmpeg");
        assert_eq!(after("-o"), "/tmp/100%% me/a.source");
        assert_eq!(args[args.len() - 2..], ["--", url]);

        tools.js_runtime = Some(PathBuf::from("/data/some one/deno-1.2.3"));
        let args = download_args(&tools, source, url);
        let option = args.iter().position(|arg| arg == "--js-runtimes").unwrap();
        assert_eq!(args[option + 1], "deno:/data/some one/deno-1.2.3");
        // It must not come between another option and its value.
        let mut without = args.clone();
        assert_eq!(args[option + 2], "--extractor-args");
        without.drain(option..option + 4);
        assert_eq!(without, plain);
        assert_eq!(args[args.len() - 2..], ["--", url]);
    }

    #[test]
    fn an_unfinished_download_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("vibe-ytdlp-part-{}", crate::ffmpeg::random_string(12)));
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "a.source",
            "a.source.part",
            "a.source.ytdl",
            "a.source.part-Frag3",
            "a.m4a",
            "b.source.part",
        ] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        remove_source(&dir.join("a.source"));
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(left, ["a.m4a", "b.source.part"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Runs when an ffmpeg is installed: the codecs sites serve, and a video without sound.
    #[test]
    fn downloads_become_m4a_without_ffprobe() {
        let Some(ffmpeg) = crate::ffmpeg::find_ffmpeg_path() else {
            eprintln!("skipped: no ffmpeg on this machine");
            return;
        };
        let dir = std::env::temp_dir().join(format!("vibe-ytdlp-test-{}", crate::ffmpeg::random_string(12)));
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, input: &str, format: &[&str]| {
            let path = dir.join(name);
            let made = Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i", input])
                .args(format)
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success(), "could not make {name}");
            path
        };
        let tone = "sine=440:duration=1";
        let running = AtomicBool::new(false);
        let out = dir.join("out.m4a");
        for (name, format) in [
            ("aac.source", ["-c:a", "aac", "-f", "mpegts"]),
            ("flac.source", ["-c:a", "flac", "-f", "matroska"]),
        ] {
            let source = make(name, tone, &format);
            convert_audio(&ffmpeg, &source, &out, &running).unwrap();
            let header = std::fs::read(&out).unwrap();
            assert_eq!(&header[4..11], b"ftypM4A", "{name}");
            std::fs::remove_file(&out).unwrap();
        }

        let silent = make(
            "silent.source",
            "testsrc=duration=1:size=64x64",
            &["-c:v", "mpeg4", "-f", "mp4"],
        );
        let error = convert_audio(&ffmpeg, &silent, &out, &running).unwrap_err().to_string();
        assert_eq!(error, "The link has no audio track");

        let garbage = dir.join("garbage.source");
        std::fs::write(&garbage, "<html>not media</html>").unwrap();
        let error = convert_audio(&ffmpeg, &garbage, &out, &running).unwrap_err().to_string();
        assert!(error.contains("Invalid data"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The stand-in knows no `--js-runtimes`, like a yt-dlp from before November 2025.
    #[cfg(unix)]
    #[test]
    fn an_old_ytdlp_still_gets_the_link_without_the_runtime() {
        let dir = std::env::temp_dir().join(format!("vibe-ytdlp-old-{}", crate::ffmpeg::random_string(12)));
        std::fs::create_dir_all(&dir).unwrap();
        let ytdlp = dir.join("yt-dlp");
        let script = "#!/bin/sh\ncase \"$*\" in *--js-runtimes*) echo 'no such option: --js-runtimes' >&2; exit 2;; esac\n\
            echo 'ERROR: tried without' >&2; exit 1\n";
        std::fs::write(&ytdlp, script).unwrap();
        let tools = Tools {
            ytdlp: &ytdlp,
            ffmpeg: Path::new("/app/ffmpeg"),
            js_runtime: Some(dir.join("deno")),
            skip_visionos: false,
        };
        let out = dir.join("a.m4a");
        let error = fetch_audio(&tools, "https://example.com", &out, &AtomicBool::new(false), |_| {}).unwrap_err();
        assert!(error.to_string().contains("tried without"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn version_tags_are_strict_dates() {
        for good in ["2025.01.15", "2026.08.19", "2025.01.15.232714"] {
            assert!(validate_version_tag(good).is_ok(), "{good} should be accepted");
        }
        for bad in [
            "",
            "latest",
            "2025.1.15",
            "2025.01.15.",
            "../2025.01.15",
            "2025.01.15/../x",
            "2025.01.15.1.2",
            "v2025.01.15",
        ] {
            assert!(validate_version_tag(bad).is_err(), "{bad} should be rejected");
        }
    }

    // Excerpt of the real SHA2-256SUMS from the 2026.08.19 release.
    const SUMS: &str = "1fa6733c37ea6fb51c99ad8fe785e7b7e5f3246c9b980230329d4fb72ed8d4d6  yt-dlp
66674953fe251b89f4d08c5f0e35e0728679bd67ab3d7d05c0562af101dd3e7a  yt-dlp.exe
05b438997bafc3affdfda9d041353c9d73e04dc842207254b655b0887c4445b0  yt-dlp_arm64.exe
58162f9bfdc27458ea47bfcb311cf47028f17d8154a8bf7d689861d46399230a  yt-dlp_linux
b16e4dab368a816cd05d477d698a605a6ae87ccee1c8ffd38fa21d7254141fcc  yt-dlp_linux_aarch64
0f192b7ec147ab6288885d6351d9ab67367640029b4377576ef46dd79cf7b202  yt-dlp_macos
07e54b0865303c864006925913bce2604f8ee8cc6f18699bac9c309f9328a6d8  yt-dlp_macos.zip
";

    #[test]
    fn sha256_sums_find_the_exact_asset() {
        assert_eq!(
            parse_sha256_sums(SUMS, "yt-dlp_macos").unwrap(),
            "0f192b7ec147ab6288885d6351d9ab67367640029b4377576ef46dd79cf7b202"
        );
        assert_eq!(
            parse_sha256_sums(SUMS, "yt-dlp.exe").unwrap(),
            "66674953fe251b89f4d08c5f0e35e0728679bd67ab3d7d05c0562af101dd3e7a"
        );
        assert!(parse_sha256_sums(SUMS, get_binary_name()).is_ok());
        assert!(parse_sha256_sums(SUMS, "yt-dlp_musllinux").is_err());
        assert!(parse_sha256_sums("", "yt-dlp_macos").is_err());
        assert!(parse_sha256_sums("<html>Not Found</html>", "yt-dlp_macos").is_err());
        assert_eq!(
            parse_sha256_sums(&format!("{} *yt-dlp_macos", "AB".repeat(32)), "yt-dlp_macos").unwrap(),
            "ab".repeat(32)
        );
        assert!(parse_sha256_sums("abc  yt-dlp_macos", "yt-dlp_macos").is_err());
        let conflicting = format!("{}  yt-dlp_macos\n{}  yt-dlp_macos", "a".repeat(64), "b".repeat(64));
        assert!(parse_sha256_sums(&conflicting, "yt-dlp_macos").is_err());
    }
}
