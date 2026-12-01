//! What the app does when it goes down by itself: a panic or a crash signal.
//!
//! Both leave a marker file, which the next launch reads to say "Vibe crashed last time", and
//! the panic's message and backtrace go to the log file, where a bug report finds them.

use crate::diagnostics::get_issue_url;
use crate::ffmpeg::get_vibe_temp_folder;
use std::path::{Path, PathBuf};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

const MARKER_FILE: &str = "crash.txt";
const SEEN_MARKER_FILE: &str = "crash.1.txt";

/// Where a dying app leaves word for the next launch.
pub fn marker_path() -> PathBuf {
    get_vibe_temp_folder().join(MARKER_FILE)
}

fn write_marker(path: &Path, reason: &str) {
    // Best effort, from a process that is already going down.
    let _ = std::fs::write(path, reason);
}

/// Whether the previous run left a crash marker.
pub fn crashed_recently() -> bool {
    marker_path().exists()
}

/// Put the marker aside once the user has been told, keeping the last one for a bug report.
pub fn acknowledge() -> std::io::Result<()> {
    acknowledge_in(&get_vibe_temp_folder())
}

fn acknowledge_in(dir: &Path) -> std::io::Result<()> {
    std::fs::rename(dir.join(MARKER_FILE), dir.join(SEEN_MARKER_FILE))
}

/// One line for the marker and the log: where and what.
fn panic_summary(location: Option<(&str, u32)>, message: &str) -> String {
    match location {
        Some((file, line)) => format!("panic at {file}:{line}: {message}"),
        None => format!("panic: {message}"),
    }
}

fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic payload".to_string())
}

/// Log every panic with its backtrace and leave the crash marker. The release build aborts on a
/// panic, so without this the only trace of one was a window that disappeared. The previous hook
/// (the default one, printing to stderr) still runs afterwards.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map(|location| (location.file(), location.line()));
        let summary = panic_summary(location, &panic_message(info));
        // Captured whatever RUST_BACKTRACE says: this is the one place it is always wanted.
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!("{summary}\n{backtrace}");
        write_marker(&marker_path(), &summary);
        previous(info);
    }));
}

/// Keeps the crash handler attached for as long as the app runs. Dropping the handler detaches
/// it, which is what happened at the end of `setup()` before this was held in managed state.
pub struct CrashGuard(#[allow(dead_code)] crash_handler::CrashHandler);

// The handler is a token for process-wide state (signal or exception handlers) with no data
// reachable through it; it is only ever kept and dropped.
unsafe impl Send for CrashGuard {}
unsafe impl Sync for CrashGuard {}

/// Catch crashes that are not panics (a segfault in a native library, an abort): log the code,
/// leave the marker, and offer to report it.
pub fn attach_crash_handler() -> Option<CrashGuard> {
    let attached = crash_handler::CrashHandler::attach(unsafe {
        crash_handler::make_crash_event(move |cc: &crash_handler::CrashContext| {
            #[cfg(windows)]
            let info = format!("{:#x}", cc.exception_code);
            #[cfg(target_os = "macos")]
            let info = format!("{:?}", cc.exception);
            #[cfg(target_os = "linux")]
            let info = format!("{:?}", cc.siginfo);

            tracing::error!("Crash exception code: {info}");
            write_marker(&marker_path(), &format!("crash: {info}"));

            if let Some(app_handle) = crate::setup::STATIC_APP.lock().expect("lock").as_ref() {
                app_handle
                    .dialog()
                    .message("App crashed with error. Please register to Github and then click report.")
                    .kind(tauri_plugin_dialog::MessageDialogKind::Error)
                    .title("Vibe Crashed")
                    .buttons(MessageDialogButtons::OkCustom("Report".into()))
                    .show(|_| {});
                let _ = tauri_plugin_opener::open_url(get_issue_url(info), None::<&str>);
            }

            crash_handler::CrashEventResult::Handled(true)
        })
    });
    match attached {
        Ok(handler) => Some(CrashGuard(handler)),
        Err(error) => {
            tracing::warn!("could not attach the crash handler: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_summarised_with_its_place() {
        assert_eq!(
            panic_summary(Some(("src/cmd/audio.rs", 42)), "index out of bounds"),
            "panic at src/cmd/audio.rs:42: index out of bounds"
        );
        assert_eq!(panic_summary(None, "boom"), "panic: boom");
    }

    #[test]
    fn a_marker_is_found_once_and_then_put_aside() {
        let dir = std::env::temp_dir().join(format!("vibe-crash-test-{}", crate::ffmpeg::random_string(10)));
        std::fs::create_dir(&dir).unwrap();
        let marker = dir.join(MARKER_FILE);
        assert!(acknowledge_in(&dir).is_err(), "nothing to acknowledge");

        write_marker(&marker, "panic: boom");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "panic: boom");
        acknowledge_in(&dir).unwrap();
        assert!(!marker.exists());
        assert_eq!(std::fs::read_to_string(dir.join(SEEN_MARKER_FILE)).unwrap(), "panic: boom");

        // A second crash replaces the one kept from before.
        write_marker(&marker, "crash: 11");
        acknowledge_in(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(SEEN_MARKER_FILE)).unwrap(), "crash: 11");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
