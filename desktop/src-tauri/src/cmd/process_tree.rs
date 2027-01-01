//! Child processes that start children of their own. yt-dlp unpacks itself and runs as a child of
//! the process Vibe started, and some streams are fetched by an ffmpeg below that one, so killing
//! only the process Vibe knows leaves the download running.

use std::{
    io,
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Starts `cmd` so that [`wait_or_cancel`] can stop everything it starts. It gets no stdin: in a
/// process group of its own, reading the terminal would suspend it.
pub fn spawn(cmd: &mut Command) -> io::Result<Child> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(cmd, CREATE_NO_WINDOW);
    cmd.stdin(Stdio::null()).spawn()
}

/// Waits for a child from [`spawn`]. `None` when `cancel` was set first: the child and everything
/// it started were killed. Does not depend on output, which a stalled download does not produce.
pub fn wait_or_cancel(child: &mut Child, cancel: &AtomicBool) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if cancel.load(Ordering::Relaxed) {
            kill_tree(child);
            child.wait()?;
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The child must not have been waited for yet, so its id cannot belong to another process.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: a plain system call. The group is the child's own, made in `spawn`.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
        if let Err(error) = cmd.status() {
            tracing::warn!("failed to run taskkill: {error}");
        }
    }
    let _ = child.kill();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        io::Read,
        sync::{mpsc, Arc},
    };

    #[test]
    fn cancel_stops_a_silent_child_and_what_it_started() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 60 & wait"]).stdout(Stdio::piped());
        let mut child = spawn(&mut cmd).unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (closed, all_gone) = mpsc::channel();
        // The pipe closes only when the grandchild, which inherited it, is gone too.
        std::thread::spawn(move || {
            let _ = stdout.read_to_end(&mut Vec::new());
            let _ = closed.send(());
        });

        let cancel = Arc::new(AtomicBool::new(false));
        let later = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            later.store(true, Ordering::Relaxed);
        });
        assert!(wait_or_cancel(&mut child, &cancel).unwrap().is_none());
        all_gone
            .recv_timeout(Duration::from_secs(10))
            .expect("the grandchild survived");
    }

    #[test]
    fn a_finished_child_reports_its_status() {
        let mut child = spawn(Command::new("sh").args(["-c", "exit 3"])).unwrap();
        let status = wait_or_cancel(&mut child, &AtomicBool::new(false)).unwrap().unwrap();
        assert_eq!(status.code(), Some(3));
    }
}
