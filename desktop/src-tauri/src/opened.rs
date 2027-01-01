//! Files and `vibe://` links the system hands to the app: "Open with Vibe", a file on the command
//! line, a link on a web page. They arrive as arguments of this process, as arguments of a second
//! instance, or (macOS) as an event, sometimes before the page can listen. All of them wait here
//! until the page takes them, and each is taken once.

use std::path::Path;
use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, Url};

use crate::error::LogError;

/// Tells the page there is something to take.
const OPENED_EVENT: &str = "opened";

// Keep in sync with lib/config.ts; media.test.ts compares the two.
const MEDIA_EXTENSIONS: [&str; 18] = [
    "mp4", "mkv", "avi", "mov", "wmv", "webm", "mxf", "mp3", "wav", "aac", "flac", "oga", "ogg", "opic", "opus", "m4a", "m4b",
    "wma",
];

#[derive(Default)]
pub struct Opened(Mutex<Vec<String>>);

fn has_scheme(argument: &str, scheme: &str) -> bool {
    argument
        .get(..scheme.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
}

fn is_link(argument: &str) -> bool {
    has_scheme(argument, "vibe://")
}

/// A `vibe://` link or the path of a media file. Judged by the name alone: a file that has since
/// moved must still bring up the app, which can say so, and no CLI command looks like either.
pub fn is_openable(argument: &str) -> bool {
    if is_link(argument) {
        return true;
    }
    if argument.starts_with('-') || (argument.contains("://") && !has_scheme(argument, "file://")) {
        return false;
    }
    Path::new(argument)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| MEDIA_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(extension)))
}

/// A link as it is, a file as an absolute path; relative ones belong to the folder they were typed in.
fn resolve(argument: &str, cwd: &Path) -> Option<String> {
    if !is_openable(argument) {
        return None;
    }
    if is_link(argument) {
        return Some(argument.to_string());
    }
    let path = if has_scheme(argument, "file://") {
        Url::parse(argument).ok()?.to_file_path().ok()?
    } else {
        cwd.join(argument)
    };
    Some(path.to_string_lossy().into_owned())
}

/// Keep what `arguments` ask to open and tell the page, if it is there yet.
pub fn add(app: &AppHandle, arguments: impl IntoIterator<Item = String>, cwd: &Path) {
    let opened: Vec<String> = arguments.into_iter().filter_map(|argument| resolve(&argument, cwd)).collect();
    if opened.is_empty() {
        return;
    }
    app.state::<Opened>().0.lock().unwrap().extend(opened);
    app.emit_to("main", OPENED_EVENT, ()).log_error();
}

#[tauri::command]
pub fn take_opened(opened: tauri::State<'_, Opened>) -> Vec<String> {
    std::mem::take(&mut *opened.0.lock().unwrap())
}

#[cfg(test)]
mod tests {
    use super::{is_openable, resolve};
    use std::path::Path;

    #[test]
    fn media_files_and_app_links_open_the_app() {
        for argument in [
            "/Users/a b/interview.mp3",
            "C:\\Users\\a b\\call 17.8.2026.MOV",
            "recording.opus",
            "file:///home/a/talk%201.m4a",
            "vibe://download/?url=https://huggingface.co/a/b.bin",
        ] {
            assert!(is_openable(argument), "{argument}");
        }
    }

    #[test]
    fn commands_flags_and_other_files_do_not() {
        for argument in [
            "transcribe",
            "serve",
            "pull",
            "devices",
            "help",
            "--help",
            "-V",
            "--verbose",
            "--prompt=a.mp3",
            "model.bin",
            "notes.txt",
            "mp3",
            "https://example.com/a.mp3",
            "",
        ] {
            assert!(!is_openable(argument), "{argument}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn files_become_absolute_paths() {
        let cwd = Path::new("/home/a");
        assert_eq!(resolve("talk.mp3", cwd).as_deref(), Some("/home/a/talk.mp3"));
        assert_eq!(resolve("/b/100%.mp3", cwd).as_deref(), Some("/b/100%.mp3"));
        assert_eq!(resolve("file:///b/talk%201.mp3", cwd).as_deref(), Some("/b/talk 1.mp3"));
        // "שיחה 50%.mp3", the way Finder and Linux file managers hand it over.
        assert_eq!(
            resolve("file:///b/%D7%A9%D7%99%D7%97%D7%94%2050%25.mp3", cwd).as_deref(),
            Some("/b/שיחה 50%.mp3")
        );
        assert_eq!(
            resolve("vibe://download/?url=x", cwd).as_deref(),
            Some("vibe://download/?url=x")
        );
        assert_eq!(resolve("transcribe", cwd), None);
    }
}
