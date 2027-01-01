//! Which processes are capturing from a microphone right now, read from the Windows audio engine.

use crate::ProcessInfo;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// Balances a successful `CoInitializeEx`. A thread already in another apartment refuses it and
/// can use COM as it is, so there is nothing to undo then.
struct Com(bool);

impl Com {
    fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(crate) fn capturing_processes() -> Vec<ProcessInfo> {
    // Polled about twice a second, so a failure is said once until it works again.
    static FAILING: AtomicBool = AtomicBool::new(false);

    let _com = Com::enter();
    let mut pids = match active_capture_pids() {
        Ok(pids) => {
            FAILING.store(false, Ordering::Relaxed);
            pids
        }
        Err(error) => {
            if !FAILING.swap(true, Ordering::Relaxed) {
                tracing::warn!("cannot read the microphone audio sessions: {error}");
            }
            return Vec::new();
        }
    };
    pids.sort_unstable();
    pids.dedup();
    pids.into_iter().map(process_info).collect()
}

fn active_capture_pids() -> windows::core::Result<Vec<u32>> {
    let enumerator: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }?;
    let mut pids = Vec::new();
    let mut any_read = false;
    let mut failure = None;
    for index in 0..unsafe { devices.GetCount() }? {
        match unsafe { devices.Item(index) }.and_then(|device| add_active_pids(&device, &mut pids)) {
            Ok(()) => any_read = true,
            Err(error) => failure = Some(error),
        }
    }
    // One unreadable microphone must not hide the others, but if none can be read, say so.
    match failure {
        Some(error) if !any_read => Err(error),
        _ => Ok(pids),
    }
}

fn add_active_pids(device: &IMMDevice, pids: &mut Vec<u32>) -> windows::core::Result<()> {
    let manager: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None) }?;
    let sessions = unsafe { manager.GetSessionEnumerator() }?;
    for index in 0..unsafe { sessions.GetCount() }? {
        let Ok(session) = unsafe { sessions.GetSession(index) }.and_then(|session| session.cast::<IAudioSessionControl2>())
        else {
            continue;
        };
        // A session outlives its stream; only an active one is capturing.
        if unsafe { session.GetState() } != Ok(AudioSessionStateActive) {
            continue;
        }
        if let Ok(pid) = unsafe { session.GetProcessId() } {
            if pid != 0 {
                pids.push(pid);
            }
        }
    }
    Ok(())
}

fn process_info(pid: u32) -> ProcessInfo {
    let executable = image_path(pid);
    let name = executable
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .map_or_else(|| format!("pid {pid}"), str::to_string);
    ProcessInfo {
        pid: Some(pid),
        name,
        executable,
        bundle_id: None,
    }
}

fn image_path(pid: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0_u16; 1024];
    let mut length = buffer.len() as u32;
    let read = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length) };
    let _ = unsafe { CloseHandle(process) };
    read.ok()?;
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}
