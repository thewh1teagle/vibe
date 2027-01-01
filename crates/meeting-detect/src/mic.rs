use crate::MicUsage;

/// Return the strongest microphone-ownership signal available on this OS.
pub(crate) fn current_usage() -> MicUsage {
    platform::current_usage()
}

#[cfg(any(target_os = "linux", test))]
fn process_from_properties(properties: &serde_json::Map<String, serde_json::Value>) -> crate::ProcessInfo {
    let string = |key: &str| properties.get(key).and_then(serde_json::Value::as_str);
    let executable = string("application.process.binary").map(str::to_string);
    let name = string("application.name")
        .or_else(|| string("media.name"))
        .or(executable.as_deref())
        .unwrap_or("microphone client")
        .to_string();
    let pid = properties.get("application.process.id").and_then(|value| {
        value
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .or_else(|| value.as_str().and_then(|pid| pid.parse().ok()))
    });
    crate::ProcessInfo {
        pid,
        name,
        executable,
        bundle_id: None,
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_pactl_json(input: &str) -> Option<MicUsage> {
    let streams = serde_json::from_str::<serde_json::Value>(input).ok()?.as_array()?.clone();
    let mut processes = Vec::new();
    let mut active = false;
    for stream in streams {
        let Some(stream) = stream.as_object() else { continue };
        let is_active = match stream.get("corked").and_then(serde_json::Value::as_bool) {
            Some(corked) => !corked,
            None => stream
                .get("state")
                .and_then(serde_json::Value::as_str)
                .map(|state| state.eq_ignore_ascii_case("running"))
                .unwrap_or(true),
        };
        if !is_active {
            continue;
        }
        active = true;
        if let Some(properties) = stream.get("properties").and_then(serde_json::Value::as_object) {
            let process = process_from_properties(properties);
            if !processes.contains(&process) {
                processes.push(process);
            }
        }
    }
    Some(MicUsage { active, processes })
}

#[cfg(any(target_os = "linux", test))]
fn unquote_pactl_value(value: &str) -> String {
    let value = value.trim();
    value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value)
        .replace("\\\"", "\"")
        .replace("\\\\", "\\")
}

#[cfg(any(target_os = "linux", test))]
fn parse_pactl_text(input: &str) -> Option<MicUsage> {
    let mut saw_stream = false;
    let mut streams: Vec<(bool, serde_json::Map<String, serde_json::Value>)> = Vec::new();
    let mut current: Option<(bool, serde_json::Map<String, serde_json::Value>)> = None;

    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Source Output #") {
            saw_stream = true;
            if let Some(stream) = current.take() {
                streams.push(stream);
            }
            current = Some((true, serde_json::Map::new()));
            continue;
        }
        let Some((active, properties)) = current.as_mut() else {
            continue;
        };
        if let Some(value) = trimmed.strip_prefix("Corked:") {
            *active = !value.trim().eq_ignore_ascii_case("yes");
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if matches!(
            key,
            "application.name" | "application.process.binary" | "application.process.id" | "media.name"
        ) {
            properties.insert(key.to_string(), serde_json::Value::String(unquote_pactl_value(value)));
        }
    }
    if let Some(stream) = current {
        streams.push(stream);
    }
    if !saw_stream {
        return None;
    }

    let mut processes = Vec::new();
    let mut active = false;
    for (stream_active, properties) in streams {
        if !stream_active {
            continue;
        }
        active = true;
        let process = process_from_properties(&properties);
        if !processes.contains(&process) {
            processes.push(process);
        }
    }
    Some(MicUsage { active, processes })
}

#[cfg(any(target_os = "windows", test))]
fn decode_windows_executable_key(key: &str) -> String {
    key.replace('#', "\\")
}

/// The owners both Windows signals name. A consent-store owner is dropped when an audio session
/// already names its executable: the session also knows the pid.
#[cfg(any(target_os = "windows", test))]
fn merge_owners(mut sessions: Vec<crate::ProcessInfo>, consent_store: Vec<crate::ProcessInfo>) -> Vec<crate::ProcessInfo> {
    for owner in consent_store {
        let in_session = sessions.iter().any(|session| match (&session.executable, &owner.executable) {
            (Some(known), Some(executable)) => known.eq_ignore_ascii_case(executable),
            _ => *session == owner,
        });
        if !in_session {
            sessions.push(owner);
        }
    }
    sessions
}

#[cfg(any(target_os = "windows", test))]
fn is_webview_helper(process: &crate::ProcessInfo) -> bool {
    process.name.eq_ignore_ascii_case("msedgewebview2.exe")
}

/// The app a WebView2 helper process works for. Teams captures through one, so its audio session
/// names `msedgewebview2.exe`; the app is the nearest ancestor that is not a helper itself.
/// `parent` returns the parent of a pid.
#[cfg(any(target_os = "windows", test))]
fn webview_host(helper: &crate::ProcessInfo, parent: impl Fn(u32) -> Option<crate::ProcessInfo>) -> Option<crate::ProcessInfo> {
    // The real chain is two or three long. The bound is for a reused pid that closes a loop.
    const MAX_DEPTH: usize = 8;
    let mut pid = helper.pid?;
    for _ in 0..MAX_DEPTH {
        let process = parent(pid)?;
        if !is_webview_helper(&process) {
            return Some(process);
        }
        pid = process.pid?;
    }
    None
}

/// The apps behind the WebView2 helpers that are capturing, kept for as long as each one does:
/// finding them lists every process, and a call is polled twice a second. `None` is a helper whose
/// app was not found, which another look would not change.
#[cfg(any(target_os = "windows", test))]
struct WebviewHosts(Vec<(crate::ProcessInfo, Option<crate::ProcessInfo>)>);

#[cfg(any(target_os = "windows", test))]
impl WebviewHosts {
    const fn new() -> Self {
        Self(Vec::new())
    }

    /// Replace each helper with its app. `find` runs only when there is a helper not seen before.
    fn resolve(
        &mut self,
        processes: &mut [crate::ProcessInfo],
        find: impl FnOnce(&[crate::ProcessInfo]) -> Vec<Option<crate::ProcessInfo>>,
    ) {
        self.0.retain(|(helper, _)| processes.contains(helper));
        let new: Vec<_> = processes
            .iter()
            .filter(|process| is_webview_helper(process) && !self.0.iter().any(|(helper, _)| helper == *process))
            .cloned()
            .collect();
        if !new.is_empty() {
            let hosts = find(&new);
            self.0.extend(new.into_iter().zip(hosts));
        }
        for process in processes {
            if let Some((_, Some(host))) = self.0.iter().find(|(helper, _)| helper == process) {
                *process = host.clone();
            }
        }
    }
}

/// Windows tells who holds the microphone in two places. The privacy consent store in the registry
/// is no longer written on recent Windows 11 builds (seen on 26200 and 26300), so a capture leaves
/// no trace there. The audio engine's capture sessions are documented and carry the pid: they come
/// first, and the consent store only adds what they miss.
#[cfg(target_os = "windows")]
mod platform {
    use crate::{audio_sessions, MicUsage, ProcessInfo};
    use std::path::Path;
    use std::sync::{Mutex, PoisonError};
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};

    static WEBVIEW_HOSTS: Mutex<super::WebviewHosts> = Mutex::new(super::WebviewHosts::new());

    const CONSENT_STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

    fn is_active(key: &RegKey) -> bool {
        matches!(key.get_value::<u64, _>("LastUsedTimeStop"), Ok(0))
    }

    fn nonpackaged_owner(owner_key: &str) -> ProcessInfo {
        let executable = super::decode_windows_executable_key(owner_key);
        let name = Path::new(&executable)
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(owner_key)
            .to_string();
        ProcessInfo {
            pid: None,
            name,
            executable: Some(executable),
            bundle_id: None,
        }
    }

    fn collect_nonpackaged(key: &RegKey, owner: Option<&str>, processes: &mut Vec<ProcessInfo>) {
        if is_active(key) {
            if let Some(owner) = owner {
                let process = nonpackaged_owner(owner);
                if !processes.contains(&process) {
                    processes.push(process);
                }
            }
        }
        for child_name in key.enum_keys().flatten() {
            if let Ok(child) = key.open_subkey(&child_name) {
                collect_nonpackaged(&child, owner.or(Some(&child_name)), processes);
            }
        }
    }

    /// Resolve pids by matching image paths against the process list.
    ///
    /// Enumerating every process is by far the most expensive thing this module does, so it is
    /// confined to the one case that needs the result: matching a browser window title to find
    /// Meet or Cal Video. Zoom and Teams are identified by the consent-store key alone, and an idle machine
    /// never pays for it at all.
    ///
    /// A browser runs its executable once per tab and helper, and only one of those owns the
    /// window, so a browser owner becomes one entry per matching pid.
    fn attach_pids(processes: &mut Vec<ProcessInfo>) {
        let is_browser = |owner: &ProcessInfo| {
            owner.executable.is_some() && crate::process::source(owner) == Some(crate::ProcessKind::Browser)
        };
        if !processes.iter().any(is_browser) {
            return;
        }

        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        for owner in std::mem::take(processes) {
            let expected = owner.executable.as_deref().filter(|_| is_browser(&owner));
            let pids: Vec<u32> = system
                .processes()
                .values()
                .filter_map(|process| {
                    let actual = process.exe()?.to_string_lossy();
                    actual.eq_ignore_ascii_case(expected?).then(|| process.pid().as_u32())
                })
                .collect();
            if pids.is_empty() {
                processes.push(owner);
            } else {
                processes.extend(pids.into_iter().map(|pid| ProcessInfo {
                    pid: Some(pid),
                    ..owner.clone()
                }));
            }
        }
    }

    /// The app each WebView2 helper belongs to. Lists every process.
    fn find_webview_hosts(helpers: &[ProcessInfo]) -> Vec<Option<ProcessInfo>> {
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        let parent = |pid: u32| {
            let parent = system.process(system.process(Pid::from_u32(pid))?.parent()?)?;
            Some(ProcessInfo {
                pid: Some(parent.pid().as_u32()),
                name: parent.name().to_string_lossy().into_owned(),
                executable: parent.exe().map(|path| path.to_string_lossy().into_owned()),
                bundle_id: None,
            })
        };
        helpers.iter().map(|helper| super::webview_host(helper, parent)).collect()
    }

    pub(super) fn current_usage() -> MicUsage {
        let mut sessions = audio_sessions::capturing_processes();
        WEBVIEW_HOSTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .resolve(&mut sessions, find_webview_hosts);
        let mut processes = super::merge_owners(sessions, consent_store_owners());
        attach_pids(&mut processes);
        MicUsage {
            active: !processes.is_empty(),
            processes,
        }
    }

    fn consent_store_owners() -> Vec<ProcessInfo> {
        let Ok(store) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(CONSENT_STORE) else {
            return Vec::new();
        };
        let mut processes = Vec::new();
        for child_name in store.enum_keys().flatten() {
            let Ok(child) = store.open_subkey(&child_name) else {
                continue;
            };
            if child_name.eq_ignore_ascii_case("NonPackaged") {
                collect_nonpackaged(&child, None, &mut processes);
            } else if is_active(&child) {
                processes.push(ProcessInfo {
                    pid: None,
                    name: child_name.clone(),
                    executable: None,
                    bundle_id: Some(child_name),
                });
            }
        }
        processes
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use crate::MicUsage;
    use std::process::Command;

    fn output(args: &[&str]) -> Option<String> {
        let output = Command::new("pactl").args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    pub(super) fn current_usage() -> MicUsage {
        if let Some(usage) = output(&["-f", "json", "list", "source-outputs"])
            .as_deref()
            .and_then(super::parse_pactl_json)
        {
            return usage;
        }
        output(&["list", "source-outputs"])
            .as_deref()
            .and_then(super::parse_pactl_text)
            .unwrap_or_default()
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use crate::MicUsage;
    use coreaudio_sys::{
        kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioHardwarePropertyDefaultInputDevice, kAudioObjectPropertyElementMain,
        kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject, AudioDeviceID, AudioObjectGetPropertyData,
        AudioObjectPropertyAddress,
    };
    use std::{ffi::c_void, mem::size_of, ptr};

    unsafe fn property<T: Copy>(object: u32, selector: u32, value: &mut T) -> bool {
        let address = AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut size = size_of::<T>() as u32;
        unsafe {
            AudioObjectGetPropertyData(object, &address, 0, ptr::null(), &mut size, value as *mut T as *mut c_void) == 0
                && size as usize == size_of::<T>()
        }
    }

    pub(super) fn current_usage() -> MicUsage {
        let mut device: AudioDeviceID = 0;
        if !unsafe {
            property(
                kAudioObjectSystemObject,
                kAudioHardwarePropertyDefaultInputDevice,
                &mut device,
            )
        } || device == 0
        {
            return MicUsage::default();
        }
        let mut running: u32 = 0;
        let active = unsafe { property(device, kAudioDevicePropertyDeviceIsRunningSomewhere, &mut running) } && running != 0;
        MicUsage {
            active,
            processes: Vec::new(),
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod platform {
    use crate::MicUsage;

    pub(super) fn current_usage() -> MicUsage {
        MicUsage::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_active_and_corked_pactl_json_streams() {
        let input = r#"[
          {"corked": false, "properties": {
            "application.name": "Firefox", "application.process.binary": "firefox", "application.process.id": "42"
          }},
          {"corked": true, "properties": {"application.name": "Ignored"}}
        ]"#;
        let usage = parse_pactl_json(input).unwrap();
        assert!(usage.active);
        assert_eq!(usage.processes.len(), 1);
        assert_eq!(usage.processes[0].pid, Some(42));
        assert_eq!(usage.processes[0].executable.as_deref(), Some("firefox"));
    }

    #[test]
    fn rejects_malformed_json_and_parses_text_fallback() {
        assert!(parse_pactl_json("not json").is_none());
        let text = r#"
Source Output #17
    Corked: no
    Properties:
        application.name = "Microsoft Teams"
        application.process.binary = "ms-teams"
        application.process.id = "501"
Source Output #18
    Corked: yes
    Properties:
        application.name = "Muted"
"#;
        let usage = parse_pactl_text(text).unwrap();
        assert!(usage.active);
        assert_eq!(usage.processes.len(), 1);
        assert_eq!(usage.processes[0].name, "Microsoft Teams");
        assert_eq!(usage.processes[0].pid, Some(501));
        assert!(parse_pactl_text("garbage").is_none());
    }

    #[test]
    fn decodes_windows_nonpackaged_executable_keys() {
        assert_eq!(
            decode_windows_executable_key(r"C:#Program Files#Zoom#bin#Zoom.exe"),
            r"C:\Program Files\Zoom\bin\Zoom.exe"
        );
    }

    fn executable(pid: Option<u32>, path: &str) -> crate::ProcessInfo {
        crate::ProcessInfo {
            pid,
            name: path.rsplit('\\').next().unwrap().to_string(),
            executable: Some(path.to_string()),
            bundle_id: None,
        }
    }

    #[test]
    fn an_audio_session_is_enough_when_the_consent_store_is_silent() {
        let zoom = executable(Some(7), r"C:\Zoom\bin\Zoom.exe");
        assert_eq!(merge_owners(vec![zoom.clone()], Vec::new()), vec![zoom]);
    }

    #[test]
    fn the_consent_store_adds_only_owners_the_sessions_missed() {
        let chrome = executable(Some(42), r"C:\Google\Chrome\chrome.exe");
        let same_chrome = executable(None, r"c:\google\chrome\CHROME.EXE");
        let teams = crate::ProcessInfo {
            pid: None,
            name: "MSTeams_8wekyb3d8bbwe".into(),
            executable: None,
            bundle_id: Some("MSTeams_8wekyb3d8bbwe".into()),
        };
        assert_eq!(
            merge_owners(vec![chrome.clone()], vec![same_chrome, teams.clone(), teams.clone()]),
            vec![chrome, teams]
        );
    }

    #[test]
    fn a_webview_helper_is_attributed_to_the_app_that_hosts_it() {
        let helper = |pid| executable(Some(pid), r"C:\EdgeWebView\msedgewebview2.exe");
        let teams = executable(Some(10), r"C:\WindowsApps\MSTeams\ms-teams.exe");
        let parent = |pid| match pid {
            30 => Some(helper(20)),
            20 => Some(teams.clone()),
            _ => None,
        };
        let host = webview_host(&helper(30), parent).unwrap();
        assert_eq!(crate::process::source(&host), Some(crate::ProcessKind::Teams));
        // The host is gone, or a reused pid makes the chain circular.
        assert_eq!(webview_host(&helper(99), parent), None);
        assert_eq!(webview_host(&helper(1), |pid| Some(helper(pid))), None);
    }

    #[test]
    fn the_app_behind_a_webview_helper_is_looked_up_once_per_capture() {
        let helper = |pid| executable(Some(pid), r"C:\EdgeWebView\msedgewebview2.exe");
        let teams = executable(Some(10), r"C:\WindowsApps\MSTeams\ms-teams.exe");
        let zoom = executable(Some(7), r"C:\Zoom\bin\Zoom.exe");
        let lookups = std::cell::Cell::new(0);
        let mut hosts = WebviewHosts::new();
        let mut poll = |mut processes: Vec<crate::ProcessInfo>| {
            hosts.resolve(&mut processes, |helpers| {
                lookups.set(lookups.get() + 1);
                helpers
                    .iter()
                    .map(|helper| (helper.pid == Some(30)).then(|| teams.clone()))
                    .collect()
            });
            processes
        };

        assert_eq!(poll(vec![zoom.clone()]), vec![zoom.clone()]);
        assert_eq!(lookups.get(), 0);
        for _ in 0..3 {
            assert_eq!(poll(vec![zoom.clone(), helper(30)]), vec![zoom.clone(), teams.clone()]);
        }
        assert_eq!(lookups.get(), 1);
        // A helper whose app is gone is not searched for on every poll either.
        for _ in 0..3 {
            assert_eq!(poll(vec![helper(30), helper(31)]), vec![teams.clone(), helper(31)]);
        }
        assert_eq!(lookups.get(), 2);
        // The pid may belong to something else by the next capture.
        poll(Vec::new());
        poll(vec![helper(30)]);
        assert_eq!(lookups.get(), 3);
    }
}
