//! Housekeeping that runs once at launch: old logs, stale staged media, updater leftovers.

use crate::error::LogError;
use crate::ffmpeg::get_vibe_temp_folder;
use eyre::{eyre, Result};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Keep the newest week of logs. Every launch used to delete all of them but today's, so the log
/// of yesterday's crash was gone by the time someone asked for it (#1774).
pub fn remove_old_logs(app: &tauri::AppHandle) -> Result<()> {
    let logs_folder = crate::cmd::app::get_logs_folder(app.to_owned()).map_err(crate::error::Error::into_report)?;
    tracing::debug!("clean old logs in {}", logs_folder.display());
    for path in crate::logging::remove_expired_logs(&logs_folder, chrono::Local::now().date_naive()) {
        tracing::debug!("cleaned old log {}", path.display());
    }
    Ok(())
}

/// Staged files older than this are swept at launch. A recording whose transcription failed is
/// the only copy, so anything newer survives a restart.
const STAGING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Audio and video are kept this long wherever the sweep finds them. A recording the user made
/// is not scratch data: it must not vanish because the app was restarted the next day.
const MEDIA_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const MEDIA_EXTENSIONS: [&str; 9] = ["wav", "mp3", "m4a", "ogg", "opus", "flac", "webm", "mp4", "mov"];

/// The recorder's own folder (`<app_local_data_dir>/recordings`). Nothing here sweeps that
/// folder; the name is refused as well, in case a sweep is ever pointed at its parent.
const RECORDINGS_FOLDER_NAME: &str = "recordings";

/// How deep a folder is searched for media before it is removed whole.
const MEDIA_SEARCH_DEPTH: u32 = 4;

fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| MEDIA_EXTENSIONS.iter().any(|media| extension.eq_ignore_ascii_case(media)))
}

/// A file the app or its sidecar staged for its own use, told by its name. These are copies or
/// downloads, never the only copy of something the user made, so the 30-day guard is not for
/// them and they go after a day like any other scratch file:
///
/// - `vibe-XXXXXX.wav`: the sidecar's converted audio (`tempfile` with the prefix `vibe-`);
/// - `vibe-upload-*`: an upload the sidecar received;
/// - `YYYY-MM-DD HH-MM-SS-<10 characters>.<ext>`: yt-dlp media (`cmd::ytdlp::get_temp_path`).
fn is_app_temp_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let alphanumeric = |text: &str, len: usize| text.len() == len && text.bytes().all(|b| b.is_ascii_alphanumeric());
    if name.starts_with("vibe-upload-") {
        return true;
    }
    if let Some(random) = name.strip_prefix("vibe-").and_then(|rest| rest.strip_suffix(".wav")) {
        return alphanumeric(random, 6);
    }
    // `2026-12-01 14-32-05-AbCdEf0123.m4a`
    let Some((stem, _extension)) = name.rsplit_once('.') else {
        return false;
    };
    let bytes = stem.as_bytes();
    bytes.len() == 30
        && bytes[..19]
            .iter()
            .zip(b"dddd-dd-dd dd-dd-dd")
            .all(|(byte, shape)| match shape {
                b'd' => byte.is_ascii_digit(),
                separator => byte == separator,
            })
        && bytes[19] == b'-'
        && alphanumeric(&stem[20..], 10)
}

/// A media file last written less than 30 days before `now`: never swept. A file dated in the
/// future (the clock was set back) counts as new. The app's own staged copies are not meant.
fn is_recent_media(path: &Path, modified: SystemTime, now: SystemTime) -> bool {
    is_media_file(path) && !is_app_temp_file(path) && now.duration_since(modified).map_or(true, |age| age < MEDIA_MAX_AGE)
}

/// Whether `dir` holds recent media anywhere inside. Links are not followed. A folder that cannot
/// be read, or is deeper than the search goes, counts as holding some: when in doubt, keep.
fn holds_recent_media(dir: &Path, now: SystemTime, depth: u32) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else { continue };
        if metadata.file_type().is_dir() {
            if depth == 0 || holds_recent_media(&path, now, depth - 1) {
                return true;
            }
        } else if metadata.file_type().is_file()
            && metadata
                .modified()
                .is_ok_and(|modified| is_recent_media(&path, modified, now))
        {
            return true;
        }
    }
    false
}

/// Whether the sweep must leave this entry alone whatever its age.
fn is_protected(path: &Path, metadata: &std::fs::Metadata, now: SystemTime) -> bool {
    if path.file_name().is_some_and(|name| name == RECORDINGS_FOLDER_NAME) {
        return true;
    }
    if metadata.file_type().is_dir() {
        return holds_recent_media(path, now, MEDIA_SEARCH_DEPTH);
    }
    metadata.file_type().is_file() && metadata.modified().is_ok_and(|modified| is_recent_media(path, modified, now))
}

pub fn sweep_staging() -> Result<()> {
    let now = SystemTime::now();
    remove_legacy_temp_folders(now)?;
    remove_stale_staged_files(&get_vibe_temp_folder(), STAGING_MAX_AGE, now);
    Ok(())
}

/// Older builds staged files in a predictable `$TMP/vibe_temp_<date>`. Nothing writes there any
/// more, so everything in them goes — except recent audio, which may be a recording nobody has
/// saved anywhere else.
fn remove_legacy_temp_folders(now: SystemTime) -> Result<()> {
    let temp_dir = std::env::temp_dir();
    let temp_dir = temp_dir.to_str().unwrap_or_default();
    // Remove suffix
    let temp_dir = temp_dir.strip_suffix('/').unwrap_or(temp_dir);
    let temp_dir = temp_dir.strip_suffix('\\').unwrap_or(temp_dir);
    let pattern = format!("{}/vibe_temp*", glob::Pattern::escape(temp_dir));
    tracing::debug!("searching legacy temp folders in {}", pattern);
    for path in glob::glob(&pattern)? {
        let path = path?;
        // In shared /tmp the name may belong to someone else's symlink; never follow it.
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_dir() {
            continue;
        }
        remove_legacy_folder(&path, now);
    }
    Ok(())
}

/// Empty a legacy folder of everything but recent media, and remove it once nothing is left.
fn remove_legacy_folder(dir: &Path, now: SystemTime) {
    tracing::debug!("Clean legacy folder {}", dir.display());
    if !holds_recent_media(dir, now, MEDIA_SEARCH_DEPTH) {
        std::fs::remove_dir_all(dir)
            .map_err(|e| eyre!("failed to delete {}: {:?}", dir.display(), e))
            .log_error();
        return;
    }
    // Every entry counts as old here: only the media guard keeps anything.
    remove_stale_staged_files(dir, Duration::ZERO, now + Duration::from_secs(1));
}

/// Delete the staging folder's direct entries last modified before `now - max_age`, except recent
/// media (and folders holding some). Symlinks are removed as links, never followed;
/// `remove_dir_all` does not follow links inside a folder.
fn remove_stale_staged_files(dir: &Path, max_age: Duration, now: SystemTime) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!("cannot read staging folder {}: {error}", dir.display());
            return;
        }
    };
    let cutoff = now.checked_sub(max_age).unwrap_or(SystemTime::UNIX_EPOCH);
    for entry in entries.flatten() {
        let path = entry.path();
        // DirEntry metadata does not traverse symlinks.
        let Ok(metadata) = entry.metadata() else { continue };
        let Ok(modified) = metadata.modified() else { continue };
        if modified >= cutoff {
            continue;
        }
        if is_protected(&path, &metadata, now) {
            tracing::debug!("Keeping recent media {}", path.display());
            continue;
        }
        tracing::debug!("Clean old staged file {}", path.display());
        let result = if metadata.file_type().is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        result
            .map_err(|e| eyre!("failed to delete {}: {:?}", path.display(), e))
            .log_error();
    }
}

pub fn remove_updater_leftovers() -> Result<()> {
    let current_temp_dir = get_vibe_temp_folder();
    let temp_dir = std::env::temp_dir();
    let temp_dir = temp_dir.to_str().unwrap_or_default();
    // Remove suffix
    let temp_dir = temp_dir.strip_suffix('/').unwrap_or(temp_dir);
    let temp_dir = temp_dir.strip_suffix('\\').unwrap_or(temp_dir);
    let pattern = format!("{}/vibe*-updater*", temp_dir);
    tracing::debug!("searching old files in {}", pattern);
    for path in glob::glob(&pattern)? {
        let path = path?;
        if path == current_temp_dir {
            tracing::debug!("Skip deletion of {}", current_temp_dir.display());
            continue;
        }
        if path.is_dir() {
            tracing::debug!("Clean old folder {}", path.display());
            std::fs::remove_dir_all(&path)
                .map_err(|e| eyre!("failed to delete {}: {:?}", path.display(), e))
                .log_error();
        } else {
            tracing::debug!("Skipping non-directory path {}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vibe-startup-cleanup-test-{}", crate::ffmpeg::random_string(12)));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn write_aged(path: &Path, now: SystemTime, age: Duration) {
        std::fs::write(path, b"x").unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(now - age).unwrap();
    }

    #[test]
    fn staging_sweep_keeps_files_younger_than_the_limit() {
        let dir = scratch();
        let hour = Duration::from_secs(60 * 60);
        // Judge from two days ahead so the folder created just now also counts as old (std cannot
        // set a directory's mtime everywhere); file times are set relative to the same instant.
        let now = SystemTime::now() + 48 * hour;
        let old = dir.join("old.json");
        let fresh = dir.join("fresh.json");
        let almost = dir.join("almost-a-day.json");
        write_aged(&old, now, 25 * hour);
        write_aged(&fresh, now, Duration::from_secs(60));
        write_aged(&almost, now, 23 * hour);
        let old_dir = dir.join("old-folder");
        std::fs::create_dir(&old_dir).unwrap();

        remove_stale_staged_files(&dir, STAGING_MAX_AGE, now);

        assert!(!old.exists());
        assert!(!old_dir.exists());
        assert!(fresh.exists());
        assert!(almost.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn staging_sweep_never_follows_symlinks() {
        let dir = scratch();
        let outside = scratch();
        let victim = outside.join("keep.txt");
        std::fs::write(&victim, b"x").unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        // Everything in the folder counts as old at this instant.
        remove_stale_staged_files(&dir, STAGING_MAX_AGE, SystemTime::now() + Duration::from_secs(72 * 60 * 60));

        assert!(std::fs::symlink_metadata(&link).is_err(), "the link itself is swept");
        assert!(victim.exists(), "its target is untouched");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn media_is_told_by_its_extension() {
        for name in [
            "a.wav", "a.MP3", "a.m4a", "a.ogg", "a.opus", "a.flac", "a.webm", "a.mp4", "a.MOV",
        ] {
            assert!(is_media_file(Path::new(name)), "{name}");
        }
        for name in ["a.txt", "a.json", "wav", "a.wav.part", "a", "crash.txt"] {
            assert!(!is_media_file(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn media_younger_than_thirty_days_is_recent() {
        let now = SystemTime::now();
        let wav = Path::new("recording.wav");
        assert!(is_recent_media(wav, now, now));
        assert!(is_recent_media(wav, now - 29 * DAY, now));
        assert!(!is_recent_media(wav, now - 31 * DAY, now));
        assert!(is_recent_media(wav, now + DAY, now), "dated in the future");
        assert!(!is_recent_media(Path::new("notes.txt"), now, now));
    }

    #[test]
    fn the_apps_own_staged_media_is_told_by_its_name() {
        let ytdlp = crate::cmd::ytdlp::get_temp_path("m4a".to_string());
        assert!(is_app_temp_file(Path::new(&ytdlp)), "{ytdlp}");
        for name in [
            "vibe-a1B2c3.wav",
            "vibe-upload-x7Kq2P",
            "vibe-upload-x7Kq2P.mp3",
            "2026-12-01 14-32-05-AbCdEf0123.m4a",
            "2026-12-01 14-32-05-AbCdEf0123.webm",
        ] {
            assert!(is_app_temp_file(Path::new(name)), "{name}");
        }
        // Recordings: the user's name, the start time, the random name of older builds.
        for name in [
            "Weekly sync.wav",
            "2026-12-01 14-32-05.wav",
            "2026-11-30 meeting.wav",
            "AbCdEf0123.wav",
            "vibe-meeting-notes.wav",
            "vibe-a1B2c3.mp3",
            "mic-0001.wav",
            "mixed.wav",
            "2026-12-01 14-32-05-my recording.wav",
        ] {
            assert!(!is_app_temp_file(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn the_apps_own_staged_media_goes_after_a_day() {
        let dir = scratch();
        let now = SystemTime::now() + 2 * DAY;
        let converted = dir.join("vibe-a1B2c3.wav");
        let upload = dir.join("vibe-upload-x7Kq2P.wav");
        let download = dir.join("2026-12-01 14-32-05-AbCdEf0123.m4a");
        let fresh = dir.join("vibe-Zz9Yy8.wav");
        let recording = dir.join("2026-12-01 14-32-05.wav");
        for path in [&converted, &upload, &download, &recording] {
            write_aged(path, now, 3 * DAY);
        }
        write_aged(&fresh, now, Duration::from_secs(60 * 60));

        remove_stale_staged_files(&dir, STAGING_MAX_AGE, now);

        assert!(!converted.exists() && !upload.exists() && !download.exists());
        assert!(fresh.exists(), "in use: younger than a day");
        assert!(recording.exists(), "a recording keeps its thirty days");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_staging_sweep_never_takes_a_recent_recording() {
        let dir = scratch();
        let now = SystemTime::now() + 2 * DAY;
        let recording = dir.join("2026-11-30 meeting.wav");
        let video = dir.join("clip.MP4");
        let ancient = dir.join("ancient.wav");
        let scratch_file = dir.join("converted.json");
        write_aged(&recording, now, 3 * DAY);
        write_aged(&video, now, 29 * DAY);
        write_aged(&ancient, now, 31 * DAY);
        write_aged(&scratch_file, now, 3 * DAY);
        // A session folder with a recording inside stays whole; one without goes.
        let session = dir.join("session");
        std::fs::create_dir(&session).unwrap();
        write_aged(&session.join("mic-0001.wav"), now, 2 * DAY);
        write_aged(&session.join("session.json"), now, 2 * DAY);
        let empty_session = dir.join("leftovers");
        std::fs::create_dir(&empty_session).unwrap();
        write_aged(&empty_session.join("notes.txt"), now, 2 * DAY);
        // Whatever it holds, however old.
        let recordings = dir.join("recordings");
        std::fs::create_dir(&recordings).unwrap();
        write_aged(&recordings.join("old.txt"), now, 400 * DAY);

        remove_stale_staged_files(&dir, STAGING_MAX_AGE, now);

        assert!(recording.exists());
        assert!(video.exists());
        assert!(!ancient.exists(), "a month-old staged file is scratch again");
        assert!(!scratch_file.exists());
        assert!(session.join("mic-0001.wav").exists());
        assert!(session.join("session.json").exists(), "the folder is kept whole");
        assert!(!empty_session.exists());
        assert!(recordings.join("old.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_legacy_folder_goes_unless_it_holds_a_recent_recording() {
        let now = SystemTime::now();
        let plain = scratch();
        write_aged(&plain.join("converted.txt"), now, Duration::from_secs(60));
        write_aged(&plain.join("old.wav"), now, 45 * DAY);
        remove_legacy_folder(&plain, now);
        assert!(!plain.exists(), "today's scratch files go with the folder");

        let with_recording = scratch();
        let recording = with_recording.join("today.wav");
        write_aged(&recording, now, Duration::from_secs(60));
        write_aged(&with_recording.join("converted.txt"), now, Duration::from_secs(60));
        remove_legacy_folder(&with_recording, now);
        assert!(recording.exists(), "a recording made today survives the sweep");
        assert!(!with_recording.join("converted.txt").exists());
        std::fs::remove_dir_all(&with_recording).unwrap();
    }
}
