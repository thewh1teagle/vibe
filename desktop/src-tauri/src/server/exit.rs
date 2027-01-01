//! How the sidecar died, in words: the exit status, a hint for the exit codes we can explain, and
//! the message built from them.

use std::process::ExitStatus;

/// What the child was doing when it died. A hint that is right while the engine starts or loads a
/// model (a broken runtime) would send someone the wrong way for a crash mid-transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathPhase {
    /// Starting up or loading a model.
    Loading,
    /// Loading a model with the GPU off, so a graphics driver is not the explanation.
    LoadingOnCpu,
    Transcribing,
}

/// How the child died, in the most diagnostic terms the platform offers. On Unix
/// the termination signal is the single most useful bit (SIGKILL is the OOM
/// killer or a sandbox, SIGABRT/SIGILL is ggml giving up), and it is only
/// reachable through `ExitStatusExt`.
pub(super) fn describe_exit(status: ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let core = if status.core_dumped() { ", core dumped" } else { "" };
            return match signal_name(signal) {
                Some(name) => format!("killed by signal {signal} ({name}{core})"),
                None => format!("killed by signal {signal}{core}"),
            };
        }
    }
    match status.code() {
        Some(code) => describe_exit_code(code),
        None => format!("exited: {status}"),
    }
}

/// The exit in a few characters, for a list of attempts: `0xC0000005`, `signal 11`, `code 1`.
pub(super) fn short_exit(status: ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    match status.code() {
        Some(code) if (code as u32) >= 0xC000_0000 => format!("0x{:08X}", code as u32),
        Some(code) => format!("code {code}"),
        None => "exited".to_string(),
    }
}

/// Windows reports a crash as an NTSTATUS in the exit code; printed as a signed decimal it is
/// unsearchable, so those also get their hex form.
fn describe_exit_code(code: i32) -> String {
    if (code as u32) >= 0xC000_0000 {
        format!("exited with code {code} (0x{:08X})", code as u32)
    } else {
        format!("exited with code {code}")
    }
}

const ILLEGAL_INSTRUCTION_HINT: &str = "The server stopped on a CPU instruction this machine cannot run. It picks an AVX2, AVX or SSE4.2 build of its CPU backend at startup from what the CPU reports, so this usually means the CPU advertises an instruction set it cannot execute (a Hackintosh with spoofed CPUID does this), or is older than SSE4.2 (before about 2009). Choose a lower CPU instruction set in Settings → Advanced.";

const ACCESS_VIOLATION_HINT: &str = "The transcription engine crashed while starting (access violation). This is usually an outdated Microsoft Visual C++ runtime or a graphics driver problem: update the Microsoft Visual C++ runtime (https://aka.ms/vs/17/release/vc_redist.x64.exe) and restart the computer, or turn on \"Transcribe on CPU\" in Settings.";

const CPU_ACCESS_VIOLATION_HINT: &str = "The transcription engine crashed while loading the model on the CPU (access violation), so the graphics card is not the cause. Update the Microsoft Visual C++ runtime (https://aka.ms/vs/17/release/vc_redist.x64.exe) and restart the computer. If it still crashes, please report it with the details below.";

const RUNTIME_MISSING_HINT: &str = "The transcription engine could not start: the Microsoft Visual C++ runtime is missing or outdated. Install it from https://aka.ms/vs/17/release/vc_redist.x64.exe, restart the computer and try again.";

const STATUS_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
/// The loader's failures: a DLL is not there, an entry point is not in the DLL that is there, or a
/// DLL refused to initialize. An old `MSVCP140.dll`/`VCRUNTIME140.dll` produces all three.
const STATUS_DLL_NOT_FOUND: u32 = 0xC000_0135;
const STATUS_ENTRYPOINT_NOT_FOUND: u32 = 0xC000_0139;
const STATUS_DLL_INIT_FAILED: u32 = 0xC000_0142;

/// SIGILL on unix; STATUS_ILLEGAL_INSTRUCTION, surfaced as the exit code, on Windows.
pub fn is_illegal_instruction(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if status.signal() == Some(4) {
            return true;
        }
    }
    status.code().is_some_and(|code| code as u32 == STATUS_ILLEGAL_INSTRUCTION)
}

/// SIGKILL: on Linux nearly always the OOM killer, which leaves no output. No other setup of the
/// engine needs less memory, so there is no point in trying one.
pub fn is_killed(status: ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal() == Some(9)
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        false
    }
}

/// What to tell the user about a Windows crash code. Unix exit codes stop at 255, so none of
/// these can match there and the function needs no platform gate (which also lets it be tested
/// everywhere).
pub(super) fn exit_code_hint(code: i32, phase: DeathPhase) -> Option<&'static str> {
    match code as u32 {
        STATUS_ILLEGAL_INSTRUCTION => Some(ILLEGAL_INSTRUCTION_HINT),
        STATUS_DLL_NOT_FOUND | STATUS_ENTRYPOINT_NOT_FOUND | STATUS_DLL_INIT_FAILED => Some(RUNTIME_MISSING_HINT),
        STATUS_ACCESS_VIOLATION if phase == DeathPhase::Loading => Some(ACCESS_VIOLATION_HINT),
        STATUS_ACCESS_VIOLATION if phase == DeathPhase::LoadingOnCpu => Some(CPU_ACCESS_VIOLATION_HINT),
        _ => None,
    }
}

/// An illegal instruction from a binary that runs everywhere else means the CPU is
/// missing an instruction set the build assumes. Naming it here is what turns these
/// reports from a bare "vibe-server process died" into something identifiable.
pub(super) fn exit_hint(status: ExitStatus, phase: DeathPhase) -> Option<&'static str> {
    if is_illegal_instruction(status) {
        return Some(ILLEGAL_INSTRUCTION_HINT);
    }
    status.code().and_then(|code| exit_code_hint(code, phase))
}

/// The text after `context` in a death report: ` (exit)`, the hint, the stderr tail, and the exit
/// once more on a last line.
///
/// The last line is for telemetry, which keeps only the final 180 characters of an error message:
/// with the exit status only in front, a chatty stderr pushed it out and every crash looked alike.
pub(super) fn death_detail(exit: Option<&str>, hint: Option<&str>, stderr: &str) -> String {
    let mut detail = String::new();
    if let Some(exit) = exit {
        detail.push_str(&format!(" ({exit})"));
    }
    if let Some(hint) = hint {
        detail.push_str(&format!("\n\n{hint}"));
    }
    if !stderr.is_empty() {
        detail.push_str(&format!("\n\nvibe-server stderr: {stderr}"));
    }
    if let Some(exit) = exit {
        if hint.is_some() || !stderr.is_empty() {
            detail.push_str(&format!("\n\nvibe-server {exit}"));
        }
    }
    detail
}

#[cfg(unix)]
fn signal_name(signal: i32) -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    const SIGBUS: i32 = 7;
    #[cfg(not(target_os = "linux"))]
    const SIGBUS: i32 = 10;

    Some(match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        24 => "SIGXCPU",
        25 => "SIGXFSZ",
        signal if signal == SIGBUS => "SIGBUS",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCESS_VIOLATION: i32 = -1073741819;

    #[test]
    fn windows_crash_codes_are_named_in_hex() {
        assert_eq!(
            describe_exit_code(ACCESS_VIOLATION),
            "exited with code -1073741819 (0xC0000005)"
        );
        assert_eq!(describe_exit_code(1), "exited with code 1");
        assert_eq!(describe_exit_code(255), "exited with code 255");
    }

    #[test]
    fn an_access_violation_is_explained_only_while_loading() {
        assert_eq!(ACCESS_VIOLATION as u32, 0xC000_0005);
        let hint = exit_code_hint(ACCESS_VIOLATION, DeathPhase::Loading).unwrap();
        assert!(hint.contains("Visual C++ runtime"));
        assert!(hint.contains("Transcribe on CPU"));
        assert_eq!(exit_code_hint(ACCESS_VIOLATION, DeathPhase::Transcribing), None);
        // Advising the CPU to someone whose CPU load just crashed is a dead end.
        let on_cpu = exit_code_hint(ACCESS_VIOLATION, DeathPhase::LoadingOnCpu).unwrap();
        assert!(!on_cpu.contains("Transcribe on CPU"));
    }

    #[test]
    fn loader_failures_point_at_the_runtime_in_every_phase() {
        for code in [0xC000_0135_u32, 0xC000_0139, 0xC000_0142] {
            for phase in [DeathPhase::Loading, DeathPhase::Transcribing] {
                let hint = exit_code_hint(code as i32, phase).unwrap();
                assert!(hint.contains("Visual C++ runtime is missing or outdated"), "{code:#x}");
            }
        }
    }

    #[test]
    fn ordinary_exit_codes_get_no_hint() {
        for code in [0, 1, 2, 101, 127, 255, -1] {
            assert_eq!(exit_code_hint(code, DeathPhase::Loading), None, "{code}");
        }
        assert!(exit_code_hint(0xC000_001D_u32 as i32, DeathPhase::Transcribing)
            .unwrap()
            .contains("CPU instruction"));
    }

    #[cfg(unix)]
    #[test]
    fn a_sigill_is_an_illegal_instruction() {
        use std::os::unix::process::ExitStatusExt;
        let status = ExitStatus::from_raw(4);
        assert!(is_illegal_instruction(status));
        assert!(exit_hint(status, DeathPhase::Loading).is_some());
        assert!(!is_illegal_instruction(ExitStatus::from_raw(11)));
        assert_eq!(exit_hint(ExitStatus::from_raw(11), DeathPhase::Loading), None);
    }

    /// Mirrors `analytics::truncate_keep_tail`: the last 180 characters are all telemetry keeps.
    fn tail(message: &str) -> String {
        let total = message.chars().count();
        message.chars().skip(total.saturating_sub(180)).collect()
    }

    #[test]
    fn the_exit_status_survives_a_tail_truncation() {
        let exit = describe_exit_code(ACCESS_VIOLATION);
        let stderr = "ggml_vulkan: some very chatty driver line\n".repeat(60);
        let message = format!(
            "vibe-server process died during model loading{}",
            death_detail(
                Some(&exit),
                exit_code_hint(ACCESS_VIOLATION, DeathPhase::Loading),
                stderr.trim()
            )
        );
        assert!(message.starts_with("vibe-server process died during model loading (exited with code -1073741819"));
        let kept = tail(&message);
        assert!(
            kept.ends_with("vibe-server exited with code -1073741819 (0xC0000005)"),
            "{kept}"
        );
        assert!(kept.contains("chatty driver line"), "the stderr tail is still there");
    }

    #[test]
    fn a_bare_death_does_not_repeat_itself() {
        assert_eq!(death_detail(Some("exited with code 1"), None, ""), " (exited with code 1)");
        assert_eq!(death_detail(None, None, ""), "");
        assert_eq!(death_detail(None, None, "boom"), "\n\nvibe-server stderr: boom");
    }
}
