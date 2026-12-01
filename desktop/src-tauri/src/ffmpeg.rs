use chrono::Local;
use eyre::{bail, ContextCompat, Result};
use rand::distr::Alphanumeric;
use rand::Rng;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use which::which;

pub fn get_local_time() -> String {
    let now = Local::now();
    now.format("%Y-%m-%d %H-%M-%S").to_string()
}

pub fn random_string(length: usize) -> String {
    rand::rng().sample_iter(&Alphanumeric).take(length).map(char::from).collect()
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(not(windows))]
const EXECUTABLE_NAME: &str = "ffmpeg";

#[cfg(windows)]
const EXECUTABLE_NAME: &str = "ffmpeg.exe";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// The app's own scratch folder: recordings, converted audio, downloads and the sidecar's temp
/// copies land here. Resolved once per process by [`init_staging_dir`] (or the fallback) and
/// re-checked on every call, since the folder can be removed while the app runs.
static STAGING_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Used only when the staging folder cannot be made private; unique per process.
static EMERGENCY_DIR: OnceLock<PathBuf> = OnceLock::new();

const STAGING_FOLDER_NAME: &str = "staging";
/// Matches `identifier` in tauri.conf.json, so the fallback lands where `app_cache_dir` does.
const APP_IDENTIFIER: &str = "github.com.thewh1teagle.vibe";
/// Set once the folder passed the full check; later calls only confirm it is still a directory.
static STAGING_VERIFIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Resolve the staging folder under the app cache dir. Call once, early in setup, before
/// anything reads [`get_vibe_temp_folder`].
pub fn init_staging_dir(app: &tauri::AppHandle) {
    use tauri::Manager;
    let dir = match app.path().app_cache_dir() {
        Ok(cache) => cache.join(STAGING_FOLDER_NAME),
        Err(error) => {
            tracing::error!("no app cache dir, using the fallback staging folder: {error}");
            fallback_staging_dir()
        }
    };
    if STAGING_DIR.set(dir.clone()).is_err() && STAGING_DIR.get() != Some(&dir) {
        tracing::warn!(
            "staging folder was used before it was initialised; keeping {:?}",
            STAGING_DIR.get()
        );
    }
}

/// Where temp files go. Keeps its historical name and signature; callers have no AppHandle.
pub fn get_vibe_temp_folder() -> PathBuf {
    use std::sync::atomic::Ordering;
    let dir = STAGING_DIR.get_or_init(fallback_staging_dir);
    let still_there = || std::fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.file_type().is_dir());
    if STAGING_VERIFIED.load(Ordering::Acquire) && still_there() {
        return dir.clone();
    }
    match ensure_private_dir(dir).inspect(|()| STAGING_VERIFIED.store(true, Ordering::Release)) {
        Ok(()) => dir.clone(),
        Err(error) => {
            tracing::error!("staging folder {} is unusable: {error}", dir.display());
            emergency_dir()
        }
    }
}

/// Without an AppHandle (unit tests, early CLI paths) mirror what Tauri's `app_cache_dir`
/// resolves to, from the environment: still per user, never a guessable name in shared /tmp.
fn fallback_staging_dir() -> PathBuf {
    user_cache_dir()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(APP_IDENTIFIER).join(STAGING_FOLDER_NAME))
        .unwrap_or_else(emergency_dir)
}

fn user_cache_dir() -> Option<PathBuf> {
    let env = |key: &str| std::env::var_os(key).filter(|value| !value.is_empty()).map(PathBuf::from);
    #[cfg(windows)]
    return env("LOCALAPPDATA");
    #[cfg(target_os = "macos")]
    return env("HOME").map(|home| home.join("Library").join("Caches"));
    #[cfg(all(unix, not(target_os = "macos")))]
    return env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|home| home.join(".cache")));
}

/// A fresh, randomly named private folder under temp, created once per process. Creating it
/// with `create_dir` (not `_all`) fails if anything already sits at that name.
fn emergency_dir() -> PathBuf {
    EMERGENCY_DIR
        .get_or_init(|| {
            for _ in 0..8 {
                let dir = std::env::temp_dir().join(format!("vibe-staging-{}", random_string(16)));
                if create_private_dir(&dir).is_ok() {
                    return dir;
                }
            }
            tracing::error!("could not create a private staging folder; using the temp dir");
            std::env::temp_dir()
        })
        .clone()
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dir)
}

/// Create the folder if needed and make sure it is a real directory (not a symlink) that only
/// the current user can enter.
fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match create_private_dir(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let metadata = std::fs::symlink_metadata(dir)?;
    if !metadata.file_type().is_dir() {
        return Err(Error::other("not a directory (or a symlink)"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // chmod succeeds only for the owner (or root), so it doubles as the ownership check
        // without a getuid binding, and it tightens a folder an older build left open.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let metadata = std::fs::symlink_metadata(dir)?;
        if !metadata.file_type().is_dir() || metadata.mode() & 0o077 != 0 {
            return Err(Error::other("folder is not private to this user"));
        }
    }
    Ok(())
}

pub fn find_ffmpeg_path() -> Option<PathBuf> {
    if let Ok(path) = which(EXECUTABLE_NAME) {
        return Some(path);
    }

    let cwd = std::env::current_dir().ok()?;
    let ffmpeg_in_cwd = cwd.join(EXECUTABLE_NAME);
    if ffmpeg_in_cwd.is_file() && ffmpeg_in_cwd.exists() {
        return Some(ffmpeg_in_cwd);
    }

    if let Ok(exe_path) = std::env::current_exe() {
        let exe_folder = exe_path.parent()?;
        let ffmpeg_in_exe_folder = exe_folder.join(EXECUTABLE_NAME);
        if ffmpeg_in_exe_folder.exists() {
            return Some(ffmpeg_in_exe_folder);
        }
        #[cfg(target_os = "macos")]
        {
            let resources_folder = exe_folder.join("../Resources");
            let ffmpeg_in_resources = resources_folder.join(EXECUTABLE_NAME);
            if ffmpeg_in_resources.exists() {
                return Some(ffmpeg_in_resources);
            }
        }
    }

    None
}

/// The ffmpeg the recorder uses: the bundled one first (the same file the engine is given), then
/// whatever `find_ffmpeg_path` turns up. A recording must not depend on the user's PATH.
pub fn recording_ffmpeg_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    crate::cmd::server_cmd::resolve_ffmpeg_path(app).or_else(find_ffmpeg_path)
}

/// One recorded source for [`render_mix`]: its segment files in order, and how long after the
/// session start its first sample was captured.
pub struct MixSource {
    pub segments: Vec<PathBuf>,
    pub delay_ms: u64,
}

/// The ffmpeg arguments that turn recorded sources into one 16 kHz mono 16-bit WAV at `out`.
///
/// Each source's segments are concatenated, the source is delayed to its place on the session
/// clock, and the sources are summed. amix averages by default, which costs 6 dB on a two-input
/// mix; sum instead (`normalize=0`) and cap the peaks, since a loud microphone over a loud
/// meeting can clip. Any number of sources works; one source is only converted.
fn mix_args(sources: &[MixSource], out: &Path) -> Result<Vec<String>> {
    if sources.is_empty() || sources.iter().any(|source| source.segments.is_empty()) {
        bail!("nothing to mix");
    }
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-y", "-loglevel", "error"]
        .map(String::from)
        .to_vec();
    let mut graph = Vec::new();
    let mut mixed_inputs = String::new();
    let mut input = 0usize;
    for (index, source) in sources.iter().enumerate() {
        let mut label = String::new();
        for segment in &source.segments {
            args.extend(["-i".to_string(), segment.to_str().context("tostr")?.to_string()]);
            label.push_str(&format!("[{input}:a]"));
            input += 1;
        }
        if source.segments.len() > 1 {
            graph.push(format!("{label}concat=n={}:v=0:a=1[c{index}]", source.segments.len()));
            label = format!("[c{index}]");
        }
        if source.delay_ms > 0 {
            graph.push(format!("{label}adelay=delays={}:all=1[d{index}]", source.delay_ms));
            label = format!("[d{index}]");
        }
        mixed_inputs.push_str(&label);
    }
    graph.push(if sources.len() > 1 {
        format!(
            "{mixed_inputs}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.97[out]",
            sources.len()
        )
    } else {
        format!("{mixed_inputs}anull[out]")
    });
    args.extend([
        "-filter_complex".to_string(),
        graph.join(";"),
        "-map".to_string(),
        "[out]".to_string(),
    ]);
    args.extend(["-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le", "-f", "wav"].map(String::from));
    args.push(out.to_str().context("tostr")?.to_string());
    Ok(args)
}

/// The end of ffmpeg's stderr: with `-loglevel error` that is the reason it failed.
fn stderr_tail(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    let start = text.char_indices().rev().nth(1499).map_or(0, |(index, _)| index);
    text[start..].to_string()
}

/// Mix (or just convert) recorded sources into `out`. stderr is drained while ffmpeg runs, so a
/// chatty failure cannot fill the pipe and hang; its tail is logged and returned on failure.
pub fn render_mix(ffmpeg_path: &Path, sources: &[MixSource], out: &Path) -> Result<()> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(mix_args(sources, out)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    tracing::debug!("cmd: {:?}", cmd);

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    // `output` reads the pipe to the end concurrently with the child, then waits for it.
    let output = cmd.output()?;
    if !output.status.success() {
        let tail = stderr_tail(&output.stderr);
        tracing::error!("ffmpeg failed ({}): {tail}", output.status);
        bail!("ffmpeg failed ({}): {tail}", output.status);
    }
    if !out.exists() {
        bail!("ffmpeg reported success but wrote no output");
    }
    Ok(())
}

#[cfg(test)]
mod mix_tests {
    use super::*;

    fn source(segments: &[&str], delay_ms: u64) -> MixSource {
        MixSource {
            segments: segments.iter().map(PathBuf::from).collect(),
            delay_ms,
        }
    }

    fn graph(sources: &[MixSource]) -> String {
        let args = mix_args(sources, Path::new("out.wav.part")).unwrap();
        let at = args.iter().position(|arg| arg == "-filter_complex").unwrap();
        args[at + 1].clone()
    }

    #[test]
    fn two_sources_are_summed_and_limited() {
        let mixed = graph(&[source(&["mic-0001.wav"], 0), source(&["system-0001.wav"], 240)]);
        assert_eq!(
            mixed,
            "[1:a]adelay=delays=240:all=1[d1];[0:a][d1]amix=inputs=2:duration=longest:dropout_transition=0:normalize=0,alimiter=limit=0.97[out]"
        );
    }

    #[test]
    fn segments_are_joined_per_source() {
        let mixed = graph(&[
            source(&["mic-0001.wav", "mic-0002.wav", "mic-0003.wav"], 0),
            source(&["system-0001.wav"], 0),
        ]);
        assert!(mixed.starts_with("[0:a][1:a][2:a]concat=n=3:v=0:a=1[c0];"), "{mixed}");
        assert!(mixed.contains("[c0][3:a]amix=inputs=2"), "{mixed}");
    }

    #[test]
    fn one_source_is_only_converted_and_many_do_not_panic() {
        assert_eq!(graph(&[source(&["mic-0001.wav"], 0)]), "[0:a]anull[out]");
        let many: Vec<MixSource> = (0..5).map(|_| source(&["a.wav", "b.wav"], 10)).collect();
        assert!(graph(&many).contains("amix=inputs=5"));
        assert!(mix_args(&[], Path::new("out")).is_err());
        assert!(mix_args(&[source(&[], 0)], Path::new("out")).is_err());
    }

    #[test]
    fn the_output_is_what_the_engine_expects() {
        let args = mix_args(&[source(&["mic-0001.wav"], 0)], Path::new("mixed.wav.part")).unwrap();
        let tail: Vec<&str> = args.iter().rev().take(9).rev().map(String::as_str).collect();
        assert_eq!(
            tail,
            ["-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le", "-f", "wav", "mixed.wav.part"]
        );
    }

    #[test]
    fn only_the_end_of_a_long_error_is_kept() {
        let long = format!("{}the real reason", "x".repeat(5000));
        let tail = stderr_tail(long.as_bytes());
        assert_eq!(tail.chars().count(), 1500);
        assert!(tail.ends_with("the real reason"));
        assert_eq!(stderr_tail(b"  short \n"), "short");
    }

    /// The real thing, when an ffmpeg is installed: two sources at different rates, one delayed.
    #[test]
    fn ffmpeg_mixes_real_files() {
        let Some(ffmpeg) = find_ffmpeg_path() else {
            eprintln!("skipped: no ffmpeg on this machine");
            return;
        };
        let dir = std::env::temp_dir().join(format!("vibe-mix-test-{}", random_string(12)));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, rate: u32, seconds: u32| {
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let path = dir.join(name);
            let mut writer = hound::WavWriter::create(&path, spec).unwrap();
            for i in 0..rate * seconds {
                writer.write_sample(((i as f32 * 0.05).sin() * 8000.0) as i16).unwrap();
            }
            writer.finalize().unwrap();
            path
        };
        let mic = vec![write("mic-0001.wav", 44_100, 1), write("mic-0002.wav", 44_100, 1)];
        let system = vec![write("system-0001.wav", 48_000, 1)];
        let out = dir.join("mixed.wav.part");
        let sources = [
            MixSource {
                segments: mic,
                delay_ms: 0,
            },
            MixSource {
                segments: system,
                delay_ms: 1500,
            },
        ];
        render_mix(&ffmpeg, &sources, &out).unwrap();
        let reader = hound::WavReader::open(&out).unwrap();
        assert_eq!((reader.spec().sample_rate, reader.spec().channels), (16_000, 1));
        // The delayed second-long source ends at 2.5 s, past the two-second microphone.
        let seconds = reader.duration() as f32 / 16_000.0;
        assert!((seconds - 2.5).abs() < 0.1, "{seconds}");

        let missing = [MixSource {
            segments: vec![dir.join("absent.wav")],
            delay_ms: 0,
        }];
        let error = render_mix(&ffmpeg, &missing, &out).unwrap_err().to_string();
        assert!(error.contains("absent.wav"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod staging_tests {
    use super::*;

    #[test]
    fn the_staging_folder_is_stable_and_private() {
        let first = get_vibe_temp_folder();
        assert_eq!(first, get_vibe_temp_folder());
        assert!(first.is_dir());
        assert!(!first.file_name().unwrap().to_string_lossy().starts_with("vibe_temp"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(std::fs::symlink_metadata(&first).unwrap().mode() & 0o777, 0o700);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_or_open_staging_folder_is_refused_or_tightened() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = std::env::temp_dir().join(format!("vibe-staging-test-{}", random_string(12)));
        std::fs::create_dir(&root).unwrap();
        let target = root.join("elsewhere");
        std::fs::create_dir(&target).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ensure_private_dir(&link).is_err());

        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        ensure_private_dir(&open).unwrap();
        assert_eq!(std::fs::metadata(&open).unwrap().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
