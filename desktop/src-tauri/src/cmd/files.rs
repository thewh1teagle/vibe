use crate::error::CommandResult;
use eyre::{ContextCompat, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

#[tauri::command]
pub async fn glob_files(folder: String, patterns: Vec<String>, recursive: bool) -> Vec<String> {
    let mut files = Vec::new();

    let search_pattern = if recursive {
        format!("{}/**/*", folder)
    } else {
        format!("{}/*", folder)
    };

    match glob::glob(&search_pattern) {
        Ok(paths) => {
            for entry in paths.filter_map(Result::ok) {
                if entry.is_file() && has_matching_extension(&entry, &patterns) {
                    if let Ok(path_str) = entry.into_os_string().into_string() {
                        files.push(path_str);
                    }
                }
            }
        }
        Err(e) => {
            eprintln!("Failed to read pattern {}: {}", search_pattern, e);
        }
    }

    files
}

/// Recorders and phones write `.MP3` and `.MOV`, so the extension is matched without regard to
/// case — otherwise those files vanish from every folder scan. Patterns may carry a leading dot.
fn has_matching_extension(path: &Path, patterns: &[String]) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };

    patterns
        .iter()
        .any(|pattern| pattern.trim_start_matches('.').eq_ignore_ascii_case(extension))
}

/// How long a folder may take to answer before it counts as gone.
const FOLDER_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether a folder is there right now. Asking about a share that lost its connection can hang for
/// a minute, so the question runs off the main thread and no answer in time means no.
#[tauri::command]
pub async fn is_folder_available(path: PathBuf) -> bool {
    answers_in_time(FOLDER_CHECK_TIMEOUT, move || path.is_dir()).await
}

async fn answers_in_time(limit: std::time::Duration, check: impl FnOnce() -> bool + Send + 'static) -> bool {
    matches!(
        tokio::time::timeout(limit, tokio::task::spawn_blocking(check)).await,
        Ok(Ok(true))
    )
}

/// The given paths where nothing is found: moved, deleted, or on a drive that is not connected (the
/// system answers the same for all three). A file Vibe may not read is not one of them: it fails
/// later with its own error.
#[tauri::command]
pub async fn missing_files(paths: Vec<String>) -> Vec<String> {
    paths.into_iter().filter(|path| is_missing(Path::new(path))).collect()
}

fn is_missing(path: &Path) -> bool {
    matches!(std::fs::metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

#[tauri::command]
pub fn get_path_dst(src: String, suffix: String) -> CommandResult<String> {
    let src = PathBuf::from(src);
    let src_filename = src.file_name().context("filename")?.to_str().context("stostr")?;
    let src_name = src
        .file_stem()
        .map(|name| name.to_str().context("tosstr"))
        .unwrap_or(Ok(src_filename))?;

    let parent = src.parent().context("parent")?;
    let mut dst_path = parent.join(format!("{}{}", src_name, suffix));

    let mut counter = 1;
    while dst_path.exists() {
        dst_path = parent.join(format!("{} ({}){}", src_name, counter, suffix));
        counter += 1;
    }
    Ok(dst_path.to_str().context("tostr")?.into())
}

pub(crate) fn sanitize_filename_stem(input: &str) -> String {
    input
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect::<String>()
        .trim_matches([' ', '.'])
        .to_string()
}

#[tauri::command]
pub fn get_save_path(src_path: PathBuf, target_ext: &str) -> CommandResult<Value> {
    let stem = src_path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let mut new_path = src_path.clone();
    new_path.set_file_name(stem);
    new_path.set_extension(target_ext);
    let new_filename = new_path.file_name().map(|s| s.to_str()).unwrap_or(Some("Untitled"));
    let new_path = new_path.to_str().context("to_str")?;
    let named_path = json!({"name": new_filename, "path": new_path});
    Ok(named_path)
}

#[tauri::command]
pub fn get_argv() -> Vec<String> {
    std::env::args().collect()
}

#[tauri::command]
pub fn get_default_projects_path(app_handle: AppHandle) -> CommandResult<String> {
    let path = app_handle
        .path()
        .document_dir()
        .map_err(|e| eyre::eyre!("{e:?}"))?
        .join(crate::config::DOCUMENTS_SUBFOLDER);
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn open_path(path: PathBuf) -> CommandResult<()> {
    showfile::show_path_in_file_manager(path);
    Ok(())
}

#[tauri::command]
pub fn get_ffmpeg_path() -> String {
    crate::ffmpeg::find_ffmpeg_path()
        .map(|p| p.to_str().unwrap().to_string())
        .unwrap_or_default()
}

/// Media picker that accepts files *and* folders in one dialog.
///
/// Only macOS' open panel can offer both at once (`NSOpenPanel` takes two independent flags); the
/// dialog plugin — and the cross-platform picker it wraps — is one or the other. Elsewhere this
/// returns `None` so the caller falls back to the plugin's file dialog.
#[tauri::command]
pub async fn pick_media_paths(app_handle: AppHandle, extensions: Vec<String>) -> CommandResult<Option<Vec<String>>> {
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        app_handle.run_on_main_thread(move || {
            let _ = sender.send(macos_open_panel(&extensions));
        })?;
        Ok(receiver.await?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Nothing to open here; the caller falls back to the plugin dialog.
        let _ = (app_handle, extensions);
        Ok(None)
    }
}

/// `None` when the user cancelled. Must run on the main thread — AppKit panels are modal there.
#[cfg(target_os = "macos")]
fn macos_open_panel(extensions: &[String]) -> Option<Vec<String>> {
    use objc2::rc::Retained;
    use objc2_app_kit::NSOpenPanel;
    use objc2_foundation::{MainThreadMarker, NSArray, NSString};

    const NS_MODAL_RESPONSE_OK: isize = 1;

    let mtm = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(true);

    // The filter applies to files only; folders stay selectable whatever it says.
    if !extensions.is_empty() {
        let types: Vec<Retained<NSString>> = extensions.iter().map(|extension| NSString::from_str(extension)).collect();
        let refs: Vec<&NSString> = types.iter().map(|value| value.as_ref()).collect();
        // Deprecated in favour of UTTypes, but still honoured and it keeps the extension list simple.
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_slice(&refs)));
    }

    if panel.runModal() != NS_MODAL_RESPONSE_OK {
        return None;
    }

    let mut paths = Vec::new();
    for url in panel.URLs().iter() {
        if let Some(path) = url.path() {
            paths.push(path.to_string());
        }
    }
    Some(paths)
}

#[cfg(test)]
mod tests {
    use super::{answers_in_time, has_matching_extension, is_folder_available, is_missing};
    use std::path::Path;
    use std::time::Duration;

    #[tokio::test]
    async fn only_a_folder_that_exists_is_available() {
        let folder = std::env::temp_dir();
        assert!(is_folder_available(folder.clone()).await);
        assert!(!is_folder_available(folder.join("vibe-no-such-folder")).await);
    }

    #[tokio::test]
    async fn a_folder_that_does_not_answer_counts_as_gone() {
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        // Stands in for a dead network share: it only answers once the caller has given up.
        let check = move || {
            let _ = blocked.recv();
            true
        };
        assert!(!answers_in_time(Duration::from_millis(20), check).await);
        drop(release);
    }

    #[test]
    fn matches_the_extension_whatever_its_case() {
        let patterns = vec!["mp3".to_string(), "mov".to_string()];
        assert!(has_matching_extension(Path::new("/tmp/interview.mp3"), &patterns));
        assert!(has_matching_extension(Path::new("/tmp/interview.MP3"), &patterns));
        assert!(has_matching_extension(Path::new("/tmp/call 17.8.2026.MOV"), &patterns));
    }

    #[test]
    fn ignores_names_that_only_end_with_the_pattern() {
        let patterns = vec!["mp3".to_string()];
        assert!(!has_matching_extension(Path::new("/tmp/notesmp3"), &patterns));
        assert!(!has_matching_extension(Path::new("/tmp/notes.pdf"), &patterns));
    }

    fn test_folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("vibe-files-{name}-{}", crate::ffmpeg::random_string(10)));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn only_a_file_that_is_gone_counts_as_missing() {
        let folder = test_folder("missing");
        let file = folder.join("a.wav");
        assert!(is_missing(&file));
        std::fs::write(&file, b"x").unwrap();
        assert!(!is_missing(&file));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_behind_a_closed_folder_is_not_missing() {
        use std::os::unix::fs::PermissionsExt;
        let closed = test_folder("closed");
        let file = closed.join("a.wav");
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let missing = is_missing(&file);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&closed).unwrap();
        assert!(!missing);
    }
}
