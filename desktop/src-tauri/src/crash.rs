//! What the app does when it goes down by itself: a panic or a crash signal.
//!
//! Both leave a marker file, which the next launch reads to say "Vibe crashed last time" and to
//! offer a report; the panic's message and backtrace go to the log file, where a bug report
//! finds them. Nothing here talks to the user while the process is dying: no dialog, no browser.

use crate::ffmpeg::get_vibe_temp_folder;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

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
        // The abort that follows a panic in a release build reaches the crash handler too; the
        // marker already says more than a signal number would.
        PANIC_MARKER_WRITTEN.store(true, Ordering::SeqCst);
        previous(info);
    }));
}

/// Set by the panic hook once its marker is on disk.
static PANIC_MARKER_WRITTEN: AtomicBool = AtomicBool::new(false);
/// The marker's path, resolved when the handler is attached: the crash callback must not work
/// it out (that takes locks, allocates, and may create folders).
static CRASH_MARKER_PATH: OnceLock<PathBuf> = OnceLock::new();

/// Text put together on the stack: formatting into it never allocates.
struct StackText {
    bytes: [u8; 96],
    len: usize,
}

impl StackText {
    fn new() -> Self {
        Self { bytes: [0; 96], len: 0 }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl std::fmt::Write for StackText {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let room = self.bytes.len() - self.len;
        let take = text.len().min(room);
        self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// All the crash callback does: one small file at a path worked out beforehand, written with
/// plain `open`/`write` calls. No lock is taken, nothing is logged, and nothing is shown.
fn write_crash_marker(path: &Path, reason: &[u8]) {
    if let Ok(mut file) = std::fs::File::create(path) {
        let _ = file.write_all(reason);
    }
}

/// Keeps the crash handler attached for as long as the app runs. Dropping the handler detaches
/// it, which is what happened at the end of `setup()` before this was held in managed state.
pub struct CrashGuard(#[allow(dead_code)] crash_handler::CrashHandler);

// The handler is a token for process-wide state (signal or exception handlers) with no data
// reachable through it; it is only ever kept and dropped.
unsafe impl Send for CrashGuard {}
unsafe impl Sync for CrashGuard {}

/// Catch crashes that are not panics (a segfault in a native library, an abort) and leave the
/// marker with the exception code for the next launch, which is where the user is told and
/// offered to report it.
///
/// The callback runs in crash context: on a signal stack on Linux, and on macOS with every other
/// thread of the process suspended, any of which may hold the allocator's, the logger's or any
/// other lock. So it only formats a few integers on the stack and writes the marker file. It
/// does not log, lock, show a dialog or open a browser.
pub fn attach_crash_handler() -> Option<CrashGuard> {
    // Resolved (and the staging folder created) now, in a normal context.
    let _ = CRASH_MARKER_PATH.set(marker_path());
    let attached = crash_handler::CrashHandler::attach(unsafe {
        crash_handler::make_crash_event(move |cc: &crash_handler::CrashContext| {
            use std::fmt::Write as _;
            let mut reason = StackText::new();
            #[cfg(windows)]
            let _ = write!(reason, "crash: {:#x}", cc.exception_code);
            #[cfg(target_os = "macos")]
            let _ = match cc.exception {
                Some(exception) => write!(
                    reason,
                    "crash: exception {} code {:#x} subcode {:#x}",
                    exception.kind,
                    exception.code,
                    exception.subcode.unwrap_or(0)
                ),
                None => write!(reason, "crash: unknown exception"),
            };
            #[cfg(target_os = "linux")]
            let _ = write!(reason, "crash: signal {} code {}", cc.siginfo.ssi_signo, cc.siginfo.ssi_code);

            if !PANIC_MARKER_WRITTEN.load(Ordering::SeqCst) {
                if let Some(path) = CRASH_MARKER_PATH.get() {
                    write_crash_marker(path, reason.as_bytes());
                }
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

        // What the crash callback writes: text formatted on the stack, cut off rather than grown.
        use std::fmt::Write as _;
        let mut reason = StackText::new();
        write!(reason, "crash: exception {} code {:#x}", 1, 0xdead_u64).unwrap();
        write_crash_marker(&marker, reason.as_bytes());
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "crash: exception 1 code 0xdead");
        write!(reason, "{}", "x".repeat(500)).unwrap();
        assert_eq!(reason.as_bytes().len(), 96);

        // A second crash replaces the one kept from before.
        write_marker(&marker, "crash: 11");
        acknowledge_in(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(SEEN_MARKER_FILE)).unwrap(), "crash: 11");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
