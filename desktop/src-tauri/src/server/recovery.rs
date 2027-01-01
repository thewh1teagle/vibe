//! What to try after the engine died: the same model again on the CPU, then on a lower build of the
//! engine's CPU backend.
//!
//! A crash in a graphics driver or in native code takes the whole sidecar down, and on the affected
//! machine it does so every time. Every step here starts a fresh process, and the walk always ends:
//! each step either gives up the GPU, uses up the one repeat, or moves to a lower build. Only the
//! x86_64 engine has lower builds.

use super::exit::short_exit;
use super::{LoadError, ServerProcess};
use crate::cmd::config::CpuVariant;
use eyre::Result;

/// How a model is being run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    pub no_gpu: bool,
    pub cpu_variant: CpuVariant,
}

impl Setup {
    /// For logs and error messages: `gpu/auto`, `cpu/baseline`.
    pub fn label(self) -> String {
        let device = if self.no_gpu { "cpu" } else { "gpu" };
        format!("{device}/{}", self.cpu_variant.as_str())
    }
}

/// How an attempt failed, as far as the next step depends on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Failure {
    /// The process crashed. One the system killed (the Linux OOM killer) did not.
    pub died: bool,
    /// It died on an instruction the CPU cannot run, which another try cannot change.
    pub illegal_instruction: bool,
    /// The server answered that the GPU is what failed.
    pub gpu_error: bool,
    /// It ran out of memory, which no build of the CPU backend can change.
    pub out_of_memory: bool,
}

/// Walks the setups to try for one model load or one transcription.
#[derive(Debug)]
pub struct Recovery {
    current: Setup,
    /// Whether the engine has more than one build of its CPU backend.
    has_builds: bool,
    /// Crashes seen with the GPU off. One with the GPU on is blamed on the GPU.
    cpu_crashes: u32,
}

impl Recovery {
    pub fn new(setup: Setup) -> Self {
        Self::with_builds(setup, cfg!(target_arch = "x86_64"))
    }

    pub(crate) fn with_builds(setup: Setup, has_builds: bool) -> Self {
        Self {
            current: setup,
            has_builds,
            cpu_crashes: 0,
        }
    }

    pub fn current(&self) -> Setup {
        self.current
    }

    fn lower_build(&self) -> Option<CpuVariant> {
        self.current.cpu_variant.lower().first().copied().filter(|_| self.has_builds)
    }

    /// The setup to try after `failure`, or `None` when nothing is left that could go better.
    ///
    /// The lower CPU builds are many times slower, so a crash that is not an illegal instruction has
    /// to happen twice on the CPU before the first step down.
    pub fn next(&mut self, failure: Failure) -> Option<Setup> {
        if failure.died && failure.illegal_instruction {
            if let Some(lower) = self.lower_build() {
                self.current.cpu_variant = lower;
                return Some(self.current);
            }
        }
        if !self.current.no_gpu {
            if !failure.died && !failure.gpu_error {
                return None;
            }
            self.current.no_gpu = true;
            return Some(self.current);
        }
        if !failure.died || failure.illegal_instruction || failure.out_of_memory {
            return None;
        }
        let lower = self.lower_build()?;
        self.cpu_crashes += 1;
        if self.cpu_crashes > 1 {
            self.current.cpu_variant = lower;
        }
        Some(self.current)
    }
}

/// Whether the dying engine said it could not get memory: Rust's allocator aborting, or ggml
/// failing to allocate a buffer and crashing on the missing one (an access violation on Windows).
pub fn is_out_of_memory(message: &str) -> bool {
    (message.contains("memory allocation of") && message.contains("bytes failed"))
        || (message.contains("failed to allocate") && message.contains("buffer of size"))
}

/// A load that worked, and what it took.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loaded {
    pub setup: Setup,
    /// The GPU is what failed: the same CPU build loaded the model without it.
    pub gpu_failed: bool,
    /// It also crashed the engine or its driver, rather than only running out of memory.
    pub gpu_crashed: bool,
}

/// Load `path`, starting over in a fresh process on the next setup of `recovery` for as long as the
/// failure leaves one to try. `process` holds the running engine and is replaced by every restart; `spawn` starts
/// one; `on_step` hears about each step before it is taken.
pub async fn load_with_recovery(
    process: &mut Option<ServerProcess>,
    mut recovery: Recovery,
    path: &str,
    gpu_device: Option<i32>,
    spawn: impl Fn(CpuVariant) -> Result<ServerProcess>,
    on_step: impl Fn(&LoadError, Setup),
) -> Result<Loaded> {
    let mut attempts: Vec<String> = Vec::new();
    // The last failure seen with the GPU allowed: whether it was a crash or a GPU error.
    let mut gpu_failure: Option<(CpuVariant, bool)> = None;
    loop {
        let current = recovery.current();
        if process.is_none() {
            *process = Some(spawn(current.cpu_variant)?);
        }
        let Some(server) = process.as_mut() else {
            eyre::bail!("the engine did not start");
        };
        let mut error = match server.load_model(path, gpu_device, current.no_gpu).await {
            Ok(()) => {
                let same_build = gpu_failure.filter(|(variant, _)| current.no_gpu && *variant == current.cpu_variant);
                return Ok(Loaded {
                    setup: current,
                    gpu_failed: same_build.is_some(),
                    gpu_crashed: same_build.is_some_and(|(_, crashed)| crashed),
                });
            }
            Err(error) => error,
        };
        let out_of_memory = is_out_of_memory(&error.message);
        let failure = Failure {
            died: error.died && !server.was_killed(),
            illegal_instruction: error.died && server.died_with_illegal_instruction(),
            gpu_error: matches!(error.code.as_str(), "gpu_error" | "gpu_out_of_memory"),
            out_of_memory,
        };
        let outcome = match server.exit_status() {
            Some(status) => short_exit(status),
            None => error.code.clone(),
        };
        attempts.push(format!("{} {outcome}", current.label()));
        if !current.no_gpu {
            gpu_failure = Some((current.cpu_variant, !out_of_memory && error.code != "gpu_out_of_memory"));
        }
        let Some(next) = recovery.next(failure) else {
            if attempts.len() > 1 {
                // Last, because telemetry keeps the end of a message.
                error.message.push_str(&format!("\n\nTried: {}", attempts.join(", ")));
            }
            return Err(eyre::Report::new(error));
        };
        on_step(&error, next);
        // Dropping the old process kills it if it is still there.
        *process = None;
    }
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
