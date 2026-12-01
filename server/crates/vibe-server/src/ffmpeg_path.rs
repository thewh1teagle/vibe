//! Finding the ffmpeg binary the audio conversion runs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::audio::FfmpegError;

/// Where ffmpeg is: the one the desktop app bundles and names in `VIBE_SERVER_FFMPEG_PATH`,
/// then the one next to this executable, then PATH. Only regular files count: a folder
/// named `ffmpeg` on PATH (Scoop's `apps\ffmpeg`) cannot be run.
pub fn find_ffmpeg() -> Result<PathBuf, FfmpegError> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    locate_ffmpeg(
        std::env::var_os("VIBE_SERVER_FFMPEG_PATH"),
        exe_dir.as_deref(),
        std::env::var_os("PATH"),
    )
    .ok_or(FfmpegError::NotFound)
}

const FFMPEG_NAME: &str = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };

fn locate_ffmpeg(env_path: Option<OsString>, exe_dir: Option<&Path>, path_var: Option<OsString>) -> Option<PathBuf> {
    if let Some(path) = env_path.filter(|path| !path.is_empty()).map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
        eprintln!("warning: VIBE_SERVER_FFMPEG_PATH set to {path:?} but it is not a file, continuing search");
    }

    if let Some(candidate) = exe_dir.map(|dir| dir.join(FFMPEG_NAME)) {
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    find_in_path(&path_var?, FFMPEG_NAME)
}

/// The first regular file called `name` in an absolute PATH entry. Empty and relative
/// entries are skipped: they resolve against whatever the working directory happens to be.
fn find_in_path(paths: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) -> PathBuf {
        std::fs::write(path, b"").unwrap();
        path.to_path_buf()
    }

    fn path_var(dirs: &[&Path]) -> Option<OsString> {
        Some(std::env::join_paths(dirs).unwrap())
    }

    /// Scoop puts `scoop\apps\ffmpeg`, a folder, on PATH; running it fails with "Access is
    /// denied". The search must step over it to the real binary further along.
    #[test]
    fn a_directory_named_ffmpeg_on_path_is_skipped() {
        let root = tempfile::tempdir().unwrap();
        let apps = root.path().join("apps");
        std::fs::create_dir_all(apps.join(FFMPEG_NAME)).unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let real = touch(&bin.join(FFMPEG_NAME));
        assert_eq!(locate_ffmpeg(None, None, path_var(&[&apps, &bin])), Some(real));
        assert_eq!(locate_ffmpeg(None, None, path_var(&[&apps])), None);
    }

    #[test]
    fn the_env_var_wins_over_exe_dir_and_path() {
        let root = tempfile::tempdir().unwrap();
        let bundled = touch(&root.path().join("bundled-ffmpeg"));
        let exe_dir = root.path().join("exe");
        std::fs::create_dir(&exe_dir).unwrap();
        let beside = touch(&exe_dir.join(FFMPEG_NAME));
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        touch(&bin.join(FFMPEG_NAME));
        let found = locate_ffmpeg(Some(bundled.clone().into()), Some(&exe_dir), path_var(&[&bin]));
        assert_eq!(found, Some(bundled));
        // Without the variable the binary next to the executable beats PATH.
        assert_eq!(locate_ffmpeg(None, Some(&exe_dir), path_var(&[&bin])), Some(beside));
    }

    #[test]
    fn an_env_var_that_is_not_a_file_is_ignored() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let real = touch(&bin.join(FFMPEG_NAME));
        let folder = root.path().to_path_buf();
        assert_eq!(
            locate_ffmpeg(Some(folder.into()), None, path_var(&[&bin])),
            Some(real.clone())
        );
        let missing = root.path().join("missing");
        assert_eq!(
            locate_ffmpeg(Some(missing.into()), None, path_var(&[&bin])),
            Some(real.clone())
        );
        assert_eq!(locate_ffmpeg(Some(OsString::new()), None, path_var(&[&bin])), Some(real));
    }

    #[test]
    fn relative_path_entries_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        let relative = PathBuf::from("vibe-test-relative-bin");
        assert_eq!(find_in_path(&std::env::join_paths([&relative]).unwrap(), FFMPEG_NAME), None);
        let bin = root.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let real = touch(&bin.join(FFMPEG_NAME));
        let paths = std::env::join_paths([Path::new(""), relative.as_path(), bin.as_path()]).unwrap();
        assert_eq!(find_in_path(&paths, FFMPEG_NAME), Some(real));
    }
}
