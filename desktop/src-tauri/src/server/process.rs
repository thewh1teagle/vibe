use super::exit::{death_detail, describe_exit, exit_hint, is_illegal_instruction, is_killed, DeathPhase};
use super::{LoadError, ReadySignal, ServerProcess, StderrTail};
use crate::cmd::config::CpuVariant;
use eyre::{bail, Context, ContextCompat, Result};
use std::io::BufRead;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A sidecar that hangs before printing its ready line used to block the calling
/// thread forever; fail with a clear error instead.
const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// `try_wait` can see the child gone before the reader thread has drained the
/// pipe, so death paths wait this long for the collector to reach EOF.
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
const STDERR_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How long a death report waits for a child whose output already broke to become reapable.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// Nothing on a connection can go idle longer than this before we throw it away.
/// Shorter than any idle close on the server side, so a request is never handed a
/// socket the server has already dropped.
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TCP_KEEPALIVE: Duration = Duration::from_secs(15);

fn stderr_snapshot(stderr: &Arc<Mutex<StderrTail>>) -> String {
    stderr.lock().map(|tail| tail.snapshot()).unwrap_or_default()
}

fn stderr_finished(stderr: &Arc<Mutex<StderrTail>>) -> bool {
    // A poisoned mutex means the collector thread panicked: no more output is
    // coming, so treat it as finished rather than waiting out the timeout.
    stderr.lock().map(|tail| tail.is_finished()).unwrap_or(true)
}

/// Blocking counterpart of [`ServerProcess::stderr_after_exit`], for the spawn path
/// (which is not async).
fn wait_for_stderr_blocking(stderr: &Arc<Mutex<StderrTail>>) -> String {
    let deadline = Instant::now() + STDERR_DRAIN_TIMEOUT;
    while !stderr_finished(stderr) && Instant::now() < deadline {
        std::thread::sleep(STDERR_POLL_INTERVAL);
    }
    stderr_snapshot(stderr)
}

fn build_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .tcp_keepalive(TCP_KEEPALIVE)
        // Deliberately no blanket request `timeout`: a transcription streams for
        // as long as the audio takes, and a whole-request deadline would cut off
        // exactly the long jobs that matter most.
        .build()
        .context("failed to build server http client")
}

/// Where the sidecar runs and where its temp files go.
///
/// ggml's backend loader scans the working directory (and `GGML_BACKEND_PATH`) for `ggml-*`
/// shared libraries and loads them, so the child starts in the folder holding its own binary
/// rather than wherever the app was launched from. Every path the app sends it (models, audio)
/// is absolute, so nothing depends on the inherited directory.
///
/// The temp files the sidecar makes (converted audio) follow the platform temp variables; point
/// them at the staging folder so a crash leaves them where the launch sweep finds them.
///
/// The app hands the sidecar audio by path instead of uploading it (a 4 GB file used to be copied
/// through a loopback socket into a temp file first). The server only reads a local path for a
/// parent that says so, which is what `VIBE_SERVER_ALLOW_LOCAL_PATH` is.
fn confine_child(cmd: &mut Command, binary_path: &Path, staging: &Path) {
    // A relative program path would be resolved against the new directory on unix, so only an
    // absolute one (which is all `resolve_server_binary` returns) moves the child.
    if let Some(dir) = binary_path.parent().filter(|_| binary_path.is_absolute()) {
        cmd.current_dir(dir);
    }
    cmd.env_remove("GGML_BACKEND_PATH");
    cmd.env("VIBE_SERVER_ALLOW_LOCAL_PATH", "1");
    #[cfg(unix)]
    cmd.env("TMPDIR", staging);
    #[cfg(windows)]
    cmd.env("TEMP", staging).env("TMP", staging);
}

impl ServerProcess {
    pub fn spawn(
        binary_path: &Path,
        ffmpeg_path: Option<&Path>,
        unload_timeout_minutes: u32,
        cpu_variant: CpuVariant,
    ) -> Result<Self> {
        tracing::debug!(
            "spawning server at {} (cpu variant {})",
            binary_path.display(),
            cpu_variant.as_str()
        );
        let unload_timeout = if unload_timeout_minutes == 0 {
            "0".to_string()
        } else {
            format!("{unload_timeout_minutes}m")
        };
        let mut cmd = Command::new(binary_path);
        cmd.args(["serve", "--port", "0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("VIBE_SERVER_UNLOAD_TIMEOUT", unload_timeout)
            // ggml_print_backtrace forks gdb/lldb on abort, which can hang the
            // dying child and produces nothing useful in a shipped build.
            .env("GGML_NO_BACKTRACE", "1");
        // Whatever server logs at warn/error is our only window into a crash, so ask
        // for it — without clobbering a level the user set deliberately.
        if std::env::var_os("RUST_LOG").is_none() {
            cmd.env("RUST_LOG", "warn");
        }

        if let Some(ffmpeg) = ffmpeg_path {
            tracing::debug!("setting VIBE_SERVER_FFMPEG_PATH={}", ffmpeg.display());
            cmd.env("VIBE_SERVER_FFMPEG_PATH", ffmpeg);
        }
        if let Some(value) = cpu_variant.env_value() {
            cmd.env("VIBE_SERVER_CPU_VARIANT", value);
        }
        confine_child(&mut cmd, binary_path, &crate::ffmpeg::get_vibe_temp_folder());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }

        let mut child = cmd.spawn().context("failed to spawn server binary")?;
        let stderr = child.stderr.take();
        let stdout = child.stdout.take().context("failed to get server stdout")?;

        // Start the collector before the handshake. Reading the pipe inline here
        // instead would leave the collector with nothing to read for the rest of
        // the process's life, so every later crash would report empty stderr.
        let stderr_buf = Arc::new(Mutex::new(StderrTail::default()));
        if let Some(stderr) = stderr {
            let buf_clone = stderr_buf.clone();
            std::thread::spawn(move || {
                let mut reader = std::io::BufReader::new(stderr);
                let mut line = String::new();
                loop {
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            tracing::debug!("vibe-server stderr: {}", line.trim());
                            if let Ok(mut buf) = buf_clone.lock() {
                                buf.push(&line);
                            }
                            line.clear();
                        }
                        // Invalid UTF-8 used to end this loop silently; say so
                        // instead, otherwise the tail looks merely empty.
                        Err(error) => {
                            if let Ok(mut buf) = buf_clone.lock() {
                                buf.finish(Some(error.to_string()));
                            }
                            return;
                        }
                    }
                }
                if let Ok(mut buf) = buf_clone.lock() {
                    buf.finish(None);
                }
            });
        } else if let Ok(mut buf) = stderr_buf.lock() {
            buf.finish(None);
        }

        // The ready line is read on its own thread so the wait can be bounded; the
        // same thread goes on to drain stdout for the rest of the run.
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            let first = reader.read_line(&mut line).map(|_| std::mem::take(&mut line));
            if ready_tx.send(first).is_err() {
                return;
            }
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                tracing::trace!("vibe-server stdout: {}", line.trim());
                line.clear();
            }
        });

        let line = match ready_rx.recv_timeout(READY_TIMEOUT) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                let detail = kill_and_describe(&mut child, &stderr_buf, EXIT_GRACE);
                bail!("failed to read server ready signal: {error}{detail}");
            }
            Err(_) => {
                // Still running after a minute: there is no exit to wait for.
                let detail = kill_and_describe(&mut child, &stderr_buf, Duration::ZERO);
                bail!(
                    "timed out after {}s waiting for server to report it was ready{detail}",
                    READY_TIMEOUT.as_secs()
                );
            }
        };
        // An empty first line means stdout hit EOF: the child is already gone.
        if line.trim().is_empty() {
            let detail = kill_and_describe(&mut child, &stderr_buf, EXIT_GRACE);
            bail!("vibe-server exited before reporting it was ready{detail}");
        }

        let signal: ReadySignal = match serde_json::from_str(line.trim()) {
            Ok(signal) => signal,
            Err(error) => {
                let detail = kill_and_describe(&mut child, &stderr_buf, Duration::ZERO);
                bail!("failed to parse server ready signal: {error}{detail}");
            }
        };
        tracing::debug!("vibe-server ready on port {}", signal.port);

        Ok(Self {
            port: signal.port,
            unload_timeout_minutes,
            cpu_variant,
            child,
            exit_status: None,
            client: build_client()?,
            stderr_buf,
            loaded_model: None,
        })
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn client(&self) -> reqwest::Client {
        self.client.clone()
    }

    /// `try_wait` reports the status exactly once and then forgets it, so the
    /// result is cached: every later death report can still name the exit code
    /// and the signal.
    pub fn exit_status(&mut self) -> Option<ExitStatus> {
        if self.exit_status.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit_status = Some(status);
            }
        }
        self.exit_status
    }

    pub fn is_alive(&mut self) -> bool {
        self.exit_status().is_none()
    }

    pub fn unload_timeout_minutes(&self) -> u32 {
        self.unload_timeout_minutes
    }

    pub fn cpu_variant(&self) -> CpuVariant {
        self.cpu_variant
    }

    pub fn loaded_model(&self) -> Option<&super::LoadedModel> {
        self.loaded_model.as_ref()
    }

    /// The child is gone and died on an instruction this CPU cannot run.
    pub fn died_with_illegal_instruction(&mut self) -> bool {
        self.exit_status().is_some_and(is_illegal_instruction)
    }

    /// Stopped by the system rather than by a fault of its own.
    pub fn was_killed(&mut self) -> bool {
        self.exit_status().is_some_and(is_killed)
    }

    /// Bounded wait for the collector to reach EOF before snapshotting: the child
    /// being reaped does not mean its output has been read yet.
    async fn stderr_after_exit(&self) -> String {
        let deadline = Instant::now() + STDERR_DRAIN_TIMEOUT;
        while !stderr_finished(&self.stderr_buf) && Instant::now() < deadline {
            tokio::time::sleep(STDERR_POLL_INTERVAL).await;
        }
        stderr_snapshot(&self.stderr_buf)
    }

    pub fn recent_stderr(&self) -> String {
        stderr_snapshot(&self.stderr_buf)
    }

    /// `Some(message)` when the child is gone, describing how it died and what it
    /// last printed. `None` while it is still running.
    ///
    /// A broken response stream reaches the caller a few milliseconds before the
    /// child is reapable, so a short wait here is what turns "error decoding
    /// response body" into the exit code and the stderr that explain it.
    pub async fn death_report(&mut self, context: &str, phase: DeathPhase) -> Option<String> {
        let deadline = Instant::now() + EXIT_GRACE;
        let status = loop {
            if let Some(status) = self.exit_status() {
                break status;
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(STDERR_POLL_INTERVAL).await;
        };
        let stderr = self.stderr_after_exit().await;
        let detail = death_detail(Some(&describe_exit(status)), exit_hint(status, phase), &stderr);
        Some(format!("{context}{detail}"))
    }

    /// Whether the server answers a load that allows the GPU with the CPU copy it already holds.
    /// It does for the same model and device, until its unload timeout drops the copy.
    async fn keeps_cpu_copy(&self, path: &str, gpu_device: Option<i32>) -> bool {
        let same_on_cpu = self.loaded_model.as_ref().is_some_and(|model| {
            // The server reads a missing device as -1.
            !model.gpu && model.path == path && model.gpu_device.unwrap_or(-1) == gpu_device.unwrap_or(-1)
        });
        if !same_on_cpu {
            return false;
        }
        let ready = self.client.get(format!("{}/ready", self.base_url())).send().await;
        ready.is_ok_and(|response| response.status().is_success())
    }

    /// Load a model. The error says what the server answered (its code decides whether a CPU
    /// fallback makes sense) or that the process died under the load.
    pub async fn load_model(&mut self, path: &str, gpu_device: Option<i32>, no_gpu: bool) -> Result<(), LoadError> {
        const DIED: &str = "vibe-server process died during model loading";
        let url = format!("{}/v1/models/load", self.base_url());
        let mut body = serde_json::json!({"path": path});
        if let Some(device) = gpu_device {
            body["gpu_device"] = serde_json::json!(device);
        }
        if no_gpu {
            body["no_gpu"] = serde_json::json!(true);
        }
        let gpu = !no_gpu && !self.keeps_cpu_copy(path, gpu_device).await;

        let phase = if no_gpu {
            DeathPhase::LoadingOnCpu
        } else {
            DeathPhase::Loading
        };
        let mut last_error = None;
        for attempt in 0..3 {
            if attempt > 0 {
                if let Some(report) = self.death_report(DIED, phase).await {
                    return Err(LoadError::died(report));
                }
                tracing::debug!("retrying load_model (attempt {})", attempt + 1);
                tokio::time::sleep(std::time::Duration::from_millis(500 * (1 << attempt))).await;
            }
            match self.client.post(&url).json(&body).send().await {
                Ok(response) if response.status().is_success() => {
                    tracing::debug!("vibe-server model loaded: {path}");
                    self.loaded_model = Some(super::LoadedModel {
                        path: path.to_string(),
                        gpu_device,
                        gpu,
                    });
                    return Ok(());
                }
                Ok(response) => {
                    let body = response.text().await.unwrap_or_default();
                    return Err(LoadError::from_response_body(&body));
                }
                Err(error) => last_error = Some(error),
            }
        }

        if let Some(report) = self.death_report(DIED, phase).await {
            return Err(LoadError::died(report));
        }
        let mut message = format!(
            "failed to send load_model request to server after 3 attempts: {}",
            last_error.map(|error| error.to_string()).unwrap_or_default()
        );
        let stderr = self.recent_stderr();
        if !stderr.is_empty() {
            message.push_str(&format!("\n\nvibe-server stderr: {stderr}"));
        }
        Err(LoadError {
            code: "internal_error".to_string(),
            message,
            died: false,
        })
    }

    pub fn kill(&mut self) {
        tracing::debug!("killing server process");
        if self.exit_status().is_some() {
            return;
        }
        let _ = self.child.kill();
        if let Ok(status) = self.child.wait() {
            self.exit_status = Some(status);
        }
    }
}

/// Give up on a child that never handed us a usable ready line, and describe how
/// it went: its exit status if it died on its own, plus whatever it printed. The
/// status is only worth reporting when it was not us who ended it.
///
/// `exit_grace` is how long to wait for a child whose output already ended to become
/// reapable. On Windows the pipe closes a moment before the process object is signalled, so a
/// single `try_wait` at EOF saw "still running", killed it, and lost the one fact that explains
/// the failure (0xC0000135, 0xC0000005, ...). Zero for a child that is known to be still running.
fn kill_and_describe(child: &mut Child, stderr_buf: &Arc<Mutex<StderrTail>>, exit_grace: Duration) -> String {
    let status = match wait_for_exit(child, exit_grace) {
        Some(status) => Some(status),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    };
    let stderr = wait_for_stderr_blocking(stderr_buf);
    let exit = status.map(describe_exit);
    let hint = status.and_then(|status| exit_hint(status, DeathPhase::Loading));
    death_detail(exit.as_deref(), hint, &stderr)
}

/// The child's exit status if it ends within `grace`.
fn wait_for_exit(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(STDERR_POLL_INTERVAL);
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod confine_tests {
    use super::confine_child;
    use std::ffi::OsStr;
    use std::path::Path;
    use std::process::Command;

    fn env<'a>(cmd: &'a Command, key: &str) -> Option<Option<&'a OsStr>> {
        cmd.get_envs()
            .find(|(name, _)| *name == OsStr::new(key))
            .map(|(_, value)| value)
    }

    #[test]
    fn the_sidecar_runs_from_its_own_folder_with_staged_temp_files() {
        let binary = std::env::temp_dir().join("bin").join("vibe-server");
        let staging = std::env::temp_dir().join("staging");
        let mut cmd = Command::new(&binary);
        confine_child(&mut cmd, &binary, &staging);
        assert_eq!(cmd.get_current_dir(), binary.parent());
        assert_eq!(env(&cmd, "GGML_BACKEND_PATH"), Some(None), "removed, not inherited");
        #[cfg(unix)]
        assert_eq!(env(&cmd, "TMPDIR"), Some(Some(staging.as_os_str())));
        #[cfg(windows)]
        {
            assert_eq!(env(&cmd, "TEMP"), Some(Some(staging.as_os_str())));
            assert_eq!(env(&cmd, "TMP"), Some(Some(staging.as_os_str())));
        }
    }

    #[test]
    fn the_sidecar_is_allowed_to_read_local_paths() {
        let binary = std::env::temp_dir().join("bin").join("vibe-server");
        let mut cmd = Command::new(&binary);
        confine_child(&mut cmd, &binary, &std::env::temp_dir());
        assert_eq!(env(&cmd, "VIBE_SERVER_ALLOW_LOCAL_PATH"), Some(Some(OsStr::new("1"))));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_exits_after_closing_its_output_still_reports_its_status() {
        use super::{kill_and_describe, wait_for_exit, StderrTail};
        use std::process::Stdio;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        // Closes stdout first and exits a little later, like a Windows process whose pipe
        // reaches EOF before the process object is signalled.
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exec 1>&-; sleep 0.3; exit 7"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let finished = Arc::new(Mutex::new(StderrTail::default()));
        finished.lock().unwrap().finish(None);
        let detail = kill_and_describe(&mut child, &finished, Duration::from_secs(5));
        assert_eq!(detail, " (exited with code 7)");

        // With no grace (the timeout path) a running child is killed and has no status to report.
        let mut running = Command::new("/bin/sh").args(["-c", "sleep 30"]).spawn().unwrap();
        assert!(wait_for_exit(&mut running, Duration::ZERO).is_none());
        assert_eq!(kill_and_describe(&mut running, &finished, Duration::ZERO), "");
    }

    #[test]
    fn a_relative_binary_keeps_the_inherited_directory() {
        let mut cmd = Command::new("vibe-server");
        confine_child(&mut cmd, Path::new("vibe-server"), Path::new("/staging"));
        assert_eq!(cmd.get_current_dir(), None);
    }
}

#[cfg(all(test, unix))]
mod load_tests {
    use super::{build_client, ServerProcess, StderrTail};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// A server that accepts every load, and is ready for as long as `holds_model` says.
    fn server(holds_model: Arc<AtomicBool>) -> ServerProcess {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut request = [0u8; 4096];
                let length = stream.read(&mut request).unwrap_or(0);
                let unloaded = request[..length].starts_with(b"GET /ready") && !holds_model.load(Ordering::Relaxed);
                let status = if unloaded { "503 Service Unavailable" } else { "200 OK" };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });
        ServerProcess {
            port,
            unload_timeout_minutes: 5,
            cpu_variant: crate::cmd::config::CpuVariant::Auto,
            child: Command::new("/bin/sh").args(["-c", "exec sleep 30"]).spawn().unwrap(),
            exit_status: None,
            client: build_client().unwrap(),
            stderr_buf: Arc::new(Mutex::new(StderrTail::default())),
            loaded_model: None,
        }
    }

    #[tokio::test]
    async fn a_cpu_copy_the_server_kept_is_not_called_gpu() {
        let holds_model = Arc::new(AtomicBool::new(true));
        let mut server = server(holds_model.clone());
        let mut loads_on_gpu = async |path: &str, device: Option<i32>, no_gpu: bool| {
            server.load_model(path, device, no_gpu).await.unwrap();
            server.loaded_model().unwrap().gpu
        };
        assert!(loads_on_gpu("/m/a.bin", None, false).await);
        assert!(!loads_on_gpu("/m/a.bin", None, true).await, "the fallback");
        assert!(!loads_on_gpu("/m/a.bin", None, false).await, "the next run");
        assert!(!loads_on_gpu("/m/a.bin", Some(-1), false).await, "and every later one");
        assert!(loads_on_gpu("/m/b.bin", None, false).await, "another model is loaded anew");

        assert!(!loads_on_gpu("/m/b.bin", None, true).await);
        holds_model.store(false, Ordering::Relaxed);
        assert!(loads_on_gpu("/m/b.bin", None, false).await, "the copy was unloaded");
    }
}
