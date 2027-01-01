//! Audio devices: listing them with stable ids, and resolving a saved id back to a device.
//! Recording itself lives in `crate::recorder`; `start_record` here only hands over to it.

use crate::error::CommandResult;
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::Device;
use eyre::{ContextCompat, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::AppHandle;

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    pub is_default: bool,
    pub is_input: bool,
    pub id: String,
    pub name: String,
    /// Set by the webview on a microphone nobody picked: the system default, which another
    /// microphone may replace if it does not open. Absent means the user chose this device.
    #[serde(default, skip_serializing)]
    pub follows_default: bool,
}

/// What a listed cpal device needs to get a stable id: its backend id when cpal has one, else its
/// name and direction.
#[derive(Debug, Clone)]
struct DeviceInfo {
    cpal_id: Option<String>,
    name: String,
    is_input: bool,
}

/// One stable id per listed device, in list order.
///
/// The id is cpal's own `DeviceId` (`"<host>:<device uid>"`, e.g. the CoreAudio UID or the WASAPI
/// endpoint id), which survives devices connecting and disconnecting. A backend that cannot give
/// one falls back to `name:<in|out>:<name>`. A repeated id (two devices with the same name, or a
/// backend that reports a duplicate) gets `#2`, `#3`... in list order, so every entry stays distinct.
/// Never the list position: that moves when AirPods or a virtual driver come and go (#1676).
fn device_keys(infos: &[DeviceInfo]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    infos
        .iter()
        .map(|info| {
            let base = match &info.cpal_id {
                Some(id) => id.clone(),
                None => format!("name:{}:{}", if info.is_input { "in" } else { "out" }, info.name),
            };
            let count = seen.entry(base.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                base
            } else {
                format!("{base}#{count}")
            }
        })
        .collect()
}

/// Ids saved before #1676 were list positions ("0", "3"). They cannot be trusted: the list has
/// likely moved since, so they mean "no saved device".
fn is_legacy_index_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, PartialEq, Eq)]
enum Resolved {
    /// The requested device is in the list at this position.
    Index(usize),
    /// Use the system default device. `missing` is true when a real saved device is not connected,
    /// so the caller must tell the user instead of switching silently.
    Default { missing: bool },
}

fn resolve_device(infos: &[DeviceInfo], requested_id: &str, is_input: bool) -> Resolved {
    if requested_id.is_empty() || is_legacy_index_id(requested_id) {
        return Resolved::Default { missing: false };
    }
    device_keys(infos)
        .iter()
        .zip(infos)
        .position(|(key, info)| key == requested_id && info.is_input == is_input)
        .map_or(Resolved::Default { missing: true }, Resolved::Index)
}

pub(crate) fn device_name(device: &Device) -> String {
    device
        .description()
        .map(|d| d.to_string())
        .unwrap_or_else(|_| "Unknown device".to_string())
}

fn list_devices(host: &cpal::Host) -> Result<Vec<(Device, DeviceInfo)>> {
    Ok(host
        .devices()?
        .map(|device| {
            let info = DeviceInfo {
                cpal_id: device.id().ok().map(|id| id.to_string()),
                name: device_name(&device),
                is_input: device.supports_input(),
            };
            (device, info)
        })
        .collect())
}

/// A requested device that is not being recorded, and the one recorded instead. Without a
/// `reason` it was not connected and the system default stands in; with one it did not open.
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFallback {
    pub requested: String,
    pub used: String,
    pub is_input: bool,
    pub reason: Option<String>,
}

#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct StartRecordOutcome {
    /// Devices that were replaced; the UI warns about each one.
    pub device_fallbacks: Vec<DeviceFallback>,
}

/// Opens the requested device by its stable id, or the system default when it is absent.
pub(crate) fn pick_device(host: &cpal::Host, requested: &AudioDevice) -> Result<(Device, Option<DeviceFallback>)> {
    let listed = list_devices(host)?;
    let infos: Vec<DeviceInfo> = listed.iter().map(|(_, info)| info.clone()).collect();
    match resolve_device(&infos, &requested.id, requested.is_input) {
        Resolved::Index(index) => Ok((listed[index].0.clone(), None)),
        Resolved::Default { missing } => {
            let device = if requested.is_input {
                host.default_input_device().context("No default input device is available")?
            } else {
                host.default_output_device()
                    .context("No default output device is available")?
            };
            let fallback = missing.then(|| DeviceFallback {
                requested: requested.name.clone(),
                used: device_name(&device),
                is_input: requested.is_input,
                reason: None,
            });
            if let Some(fallback) = &fallback {
                tracing::warn!(
                    "Device {:?} ({}) is not connected; recording from the default {:?} instead",
                    fallback.requested,
                    requested.id,
                    fallback.used
                );
            }
            Ok((device, fallback))
        }
    }
}

/// What the PulseAudio-protocol server offers: microphones, and one "system audio" entry per
/// output that can be recorded through its monitor (#1125).
#[cfg(target_os = "linux")]
fn pulse_audio_devices(host: &cpal::Host) -> Result<Vec<AudioDevice>> {
    use crate::recorder::linux::{plan_linux_sources, Listed};
    let id_of = |device: Option<Device>| device.and_then(|device| device.id().ok()).map(|id| id.to_string());
    let default_sink = id_of(host.default_output_device());
    let default_source = id_of(host.default_input_device());
    let listed: Vec<Listed> = list_devices(host)?
        .into_iter()
        .filter_map(|(_, info)| {
            Some(Listed {
                id: info.cpal_id?,
                name: info.name,
                is_sink: !info.is_input,
            })
        })
        .collect();
    Ok(
        plan_linux_sources(&listed, default_sink.as_deref(), default_source.as_deref())
            .into_iter()
            .map(|entry| AudioDevice {
                is_default: entry.is_default,
                is_input: entry.is_input,
                id: entry.id,
                name: entry.name,
                follows_default: false,
            })
            .collect(),
    )
}

#[tauri::command]
pub fn get_audio_devices() -> CommandResult<Vec<AudioDevice>> {
    let host = cpal::default_host();

    // With the ALSA fallback (no sound server) the list is what it always was: no system audio.
    #[cfg(target_os = "linux")]
    if host.id() == cpal::HostId::PulseAudio {
        let audio_devices = pulse_audio_devices(&host)?;
        tracing::debug!("Devices: {:?}", audio_devices);
        return Ok(audio_devices);
    }

    let default_in = host.default_input_device();
    let default_out = host.default_output_device();
    let default_ids: Vec<String> = [&default_in, &default_out]
        .into_iter()
        .flatten()
        .filter_map(|d| d.id().ok().map(|id| id.to_string()))
        .collect();
    let default_names: Vec<String> = [&default_in, &default_out].into_iter().flatten().map(device_name).collect();
    tracing::debug!("Default devices: {:?} {:?}", default_names, default_ids);

    let listed = list_devices(&host)?;
    let infos: Vec<DeviceInfo> = listed.into_iter().map(|(_, info)| info).collect();
    let keys = device_keys(&infos);
    let audio_devices = infos
        .into_iter()
        .zip(keys)
        .map(|(info, id)| {
            let is_default = match &info.cpal_id {
                Some(cpal_id) => default_ids.contains(cpal_id),
                None => default_names.contains(&info.name),
            };
            AudioDevice {
                is_default,
                is_input: info.is_input,
                id,
                name: info.name,
                follows_default: false,
            }
        })
        .collect();
    tracing::debug!("Devices: {:?}", audio_devices);

    Ok(audio_devices)
}

/// Record audio from the given devices. Atomic: every device opens or nothing starts. Stop with
/// `stop_recording` (or the `stop_record` event); the file arrives with `record_finish`.
///
/// `ephemeral` marks a dictation capture: it is never offered for recovery and its folder is
/// removed without waiting for `complete_recording`.
#[tauri::command]
pub async fn start_record(
    app_handle: AppHandle,
    devices: Vec<AudioDevice>,
    recording_name: Option<String>,
    ephemeral: Option<bool>,
) -> CommandResult<StartRecordOutcome> {
    Ok(crate::recorder::start(
        &app_handle,
        devices,
        recording_name,
        ephemeral.unwrap_or(false),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(cpal_id: Option<&str>, name: &str, is_input: bool) -> DeviceInfo {
        DeviceInfo {
            cpal_id: cpal_id.map(str::to_string),
            name: name.to_string(),
            is_input,
        }
    }

    #[test]
    fn a_device_that_moved_in_the_list_is_still_found() {
        let before = vec![
            info(Some("coreaudio:BuiltInMic"), "MacBook Pro Microphone", true),
            info(Some("coreaudio:USB-1"), "Yeti", true),
        ];
        let saved = device_keys(&before)[1].clone();
        // AirPods and a virtual driver connected ahead of it: the old index 1 is now AirPods.
        let after = vec![
            info(Some("coreaudio:AirPods"), "AirPods", true),
            info(Some("coreaudio:Teams"), "Microsoft Teams Audio", true),
            info(Some("coreaudio:BuiltInMic"), "MacBook Pro Microphone", true),
            info(Some("coreaudio:USB-1"), "Yeti", true),
        ];
        assert_eq!(resolve_device(&after, &saved, true), Resolved::Index(3));
    }

    #[test]
    fn a_missing_device_falls_back_to_the_default_and_says_so() {
        let devices = vec![info(Some("coreaudio:BuiltInMic"), "MacBook Pro Microphone", true)];
        assert_eq!(
            resolve_device(&devices, "coreaudio:USB-1", true),
            Resolved::Default { missing: true }
        );
        // Right id, wrong direction: not a match either.
        assert_eq!(
            resolve_device(&devices, "coreaudio:BuiltInMic", false),
            Resolved::Default { missing: true }
        );
        // An id saved under the ALSA host before 3.4 is simply a device that is not there.
        assert_eq!(
            resolve_device(&devices, "alsa:hw:CARD=PCH,DEV=0", true),
            Resolved::Default { missing: true }
        );
    }

    #[test]
    fn devices_sharing_a_name_get_distinct_ids() {
        let with_ids = vec![
            info(Some("wasapi:{a}"), "USB Audio", true),
            info(Some("wasapi:{b}"), "USB Audio", true),
        ];
        let keys = device_keys(&with_ids);
        assert_ne!(keys[0], keys[1]);
        assert_eq!(resolve_device(&with_ids, "wasapi:{b}", true), Resolved::Index(1));

        let without_ids = vec![
            info(None, "USB Audio", true),
            info(None, "USB Audio", false),
            info(None, "USB Audio", true),
        ];
        let keys = device_keys(&without_ids);
        assert_eq!(keys, ["name:in:USB Audio", "name:out:USB Audio", "name:in:USB Audio#2"]);
        assert_eq!(resolve_device(&without_ids, "name:in:USB Audio#2", true), Resolved::Index(2));
        assert_eq!(resolve_device(&without_ids, "name:out:USB Audio", false), Resolved::Index(1));
    }

    #[test]
    fn an_old_index_id_means_the_default_device_without_a_warning() {
        let devices = vec![
            info(Some("coreaudio:Teams"), "Microsoft Teams Audio", true),
            info(Some("coreaudio:BuiltInMic"), "MacBook Pro Microphone", true),
        ];
        assert_eq!(resolve_device(&devices, "0", true), Resolved::Default { missing: false });
        assert_eq!(resolve_device(&devices, "12", true), Resolved::Default { missing: false });
        assert_eq!(resolve_device(&devices, "", true), Resolved::Default { missing: false });
    }
}
