//! What a Linux sound server offers, as the two lists the UI shows (#1125).
//!
//! cpal's PulseAudio host (PulseAudio itself, or PipeWire through pipewire-pulse) lists sinks and
//! sources. Every sink has a `<sink>.monitor` source that carries what the sink plays, so:
//! microphones are the sources that are not monitors, and "system audio" is one entry per sink,
//! recorded through its monitor. Pure logic; compiled for tests on every OS.

/// The suffix PulseAudio and pipewire-pulse give the source that mirrors a sink.
pub const MONITOR_SUFFIX: &str = ".monitor";
/// PulseAudio's stand-in sink when there is no hardware. Its monitor is always silent.
const DUMMY_SINKS: &[&str] = &["auto_null"];

/// How a capture stream's buffer is requested from the sound server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PulseBuffer {
    /// The server's own defaults.
    ServerDefault,
    /// A fixed fragment of this many frames.
    Fixed(u32),
}

/// The buffer request that loses no audio, by server. Measured with cpal 0.18.2 recording a
/// 440 Hz tone from a null sink's monitor for ten seconds per setting:
///
/// - **PulseAudio 15** (Ubuntu 22.04): a fixed buffer makes cpal ask for a queue exactly one
///   fragment long, and the monitor hands over blocks bigger than that. 480 to 9600 frames lost
///   4 to 23 % of the audio, with audible jumps. The server default lost nothing.
/// - **PipeWire 1.0** through pipewire-pulse (Ubuntu 24.04): nothing lost either way, but with
///   the server default the stream takes two seconds to open; ~100 ms fixed opens at once.
///
/// An unknown server gets the setting that never dropped audio anywhere.
pub fn pulse_buffer(server_name: Option<&str>, sample_rate: u32) -> PulseBuffer {
    let is_pipewire = server_name.is_some_and(|name| name.to_ascii_lowercase().contains("pipewire"));
    if is_pipewire {
        PulseBuffer::Fixed((sample_rate / 10).max(1))
    } else {
        PulseBuffer::ServerDefault
    }
}

/// One device as the sound server lists it. `id` is the cpal id (`pulseaudio:<name>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub is_sink: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxEntry {
    /// False for a system-audio entry (a sink), like an output device on the other systems.
    pub is_input: bool,
    /// For a microphone, the source's id. For system audio, the SINK's id; see [`monitor_id`].
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// The id of the source to open for a system-audio entry.
pub fn monitor_id(sink_id: &str) -> String {
    format!("{sink_id}{MONITOR_SUFFIX}")
}

/// The server's own name for a device, without cpal's `<host>:` prefix.
fn server_name(id: &str) -> &str {
    id.split_once(':').map_or(id, |(_, name)| name)
}

/// Microphones first, then system audio; within each, the server's default first and the rest
/// in server order. `default_sink` / `default_source` are ids as in `listed`.
pub fn plan_linux_sources(listed: &[Listed], default_sink: Option<&str>, default_source: Option<&str>) -> Vec<LinuxEntry> {
    let mut microphones: Vec<LinuxEntry> = listed
        .iter()
        .filter(|device| !device.is_sink && !device.id.ends_with(MONITOR_SUFFIX))
        .map(|device| LinuxEntry {
            is_input: true,
            id: device.id.clone(),
            name: device.name.clone(),
            is_default: Some(device.id.as_str()) == default_source,
        })
        .collect();
    let mut system: Vec<LinuxEntry> = listed
        .iter()
        .filter(|device| device.is_sink && !DUMMY_SINKS.contains(&server_name(&device.id)))
        // Only sinks whose monitor is really listed: the monitor is what gets opened.
        .filter(|device| {
            let monitor = monitor_id(&device.id);
            listed.iter().any(|source| !source.is_sink && source.id == monitor)
        })
        .map(|device| LinuxEntry {
            is_input: false,
            id: device.id.clone(),
            name: device.name.clone(),
            is_default: Some(device.id.as_str()) == default_sink,
        })
        .collect();
    // Stable: the default moves to the front, everything else keeps the server's order.
    microphones.sort_by_key(|entry| !entry.is_default);
    system.sort_by_key(|entry| !entry.is_default);
    microphones.into_iter().chain(system).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, description: &str, is_sink: bool) -> Listed {
        Listed {
            id: format!("pulseaudio:{name}"),
            name: description.into(),
            is_sink,
        }
    }

    /// Ubuntu 24.04, Intel HDA, PipeWire through pipewire-pulse (#1125: "all options prefixed
    /// with HDA" under the ALSA host).
    fn hda_pipewire() -> Vec<Listed> {
        vec![
            device(
                "alsa_output.pci-0000_00_1f.3.hdmi-stereo",
                "Built-in Audio Digital Stereo (HDMI)",
                true,
            ),
            device(
                "alsa_output.pci-0000_00_1f.3.analog-stereo",
                "Built-in Audio Analog Stereo",
                true,
            ),
            device(
                "alsa_output.pci-0000_00_1f.3.hdmi-stereo.monitor",
                "Monitor of Built-in Audio Digital Stereo (HDMI)",
                false,
            ),
            device(
                "alsa_output.pci-0000_00_1f.3.analog-stereo.monitor",
                "Monitor of Built-in Audio Analog Stereo",
                false,
            ),
            device(
                "alsa_input.pci-0000_00_1f.3.analog-stereo",
                "Built-in Audio Analog Stereo",
                false,
            ),
        ]
    }

    #[test]
    fn one_microphone_and_one_entry_per_sink_default_first() {
        let rows = plan_linux_sources(
            &hda_pipewire(),
            Some("pulseaudio:alsa_output.pci-0000_00_1f.3.analog-stereo"),
            Some("pulseaudio:alsa_input.pci-0000_00_1f.3.analog-stereo"),
        );
        let shown: Vec<_> = rows
            .iter()
            .map(|row| (row.is_input, row.name.as_str(), row.is_default))
            .collect();
        assert_eq!(
            shown,
            [
                (true, "Built-in Audio Analog Stereo", true),
                (false, "Built-in Audio Analog Stereo", true),
                (false, "Built-in Audio Digital Stereo (HDMI)", false),
            ]
        );
        // A system entry is the sink; recording opens its monitor.
        assert_eq!(rows[1].id, "pulseaudio:alsa_output.pci-0000_00_1f.3.analog-stereo");
        assert_eq!(
            monitor_id(&rows[1].id),
            "pulseaudio:alsa_output.pci-0000_00_1f.3.analog-stereo.monitor"
        );
    }

    /// A sof-soundwire laptop: several HDMI/DP sinks, and no monitor may show up as a microphone.
    #[test]
    fn monitors_never_appear_as_microphones() {
        let base = "alsa_output.pci-0000_00_1f.3-platform-sof_sdw";
        let mut listed = Vec::new();
        for (suffix, name) in [
            ("HiFi__Speaker__sink", "Speaker"),
            ("HiFi__Headphones__sink", "Headphones"),
            ("HiFi__HDMI1__sink", "HDMI / DisplayPort 1 Output"),
        ] {
            listed.push(device(&format!("{base}.{suffix}"), name, true));
            listed.push(device(
                &format!("{base}.{suffix}.monitor"),
                &format!("Monitor of {name}"),
                false,
            ));
        }
        listed.push(device(
            "alsa_input.pci-0000_00_1f.3-platform-sof_sdw.HiFi__Mic__source",
            "Digital Microphone",
            false,
        ));
        let rows = plan_linux_sources(&listed, None, None);
        assert_eq!(rows.iter().filter(|row| row.is_input).count(), 1);
        assert_eq!(rows.iter().filter(|row| !row.is_input).count(), 3);
        assert!(rows.iter().all(|row| !row.name.starts_with("Monitor of")));
        // Nothing is the default, so the server's order stands.
        assert_eq!(rows[1].name, "Speaker");
    }

    #[test]
    fn the_dummy_sink_and_sinks_without_a_monitor_are_not_offered() {
        let listed = vec![
            device("auto_null", "Dummy Output", true),
            device("auto_null.monitor", "Monitor of Dummy Output", false),
            device("combined", "Simultaneous Output", true),
        ];
        assert!(plan_linux_sources(&listed, Some("pulseaudio:auto_null"), None).is_empty());
    }

    #[test]
    fn the_buffer_follows_the_server() {
        // `pactl info` "Server Name", as the two servers report it.
        assert_eq!(pulse_buffer(Some("pulseaudio"), 48_000), PulseBuffer::ServerDefault);
        assert_eq!(
            pulse_buffer(Some("PulseAudio (on PipeWire 1.0.5)"), 48_000),
            PulseBuffer::Fixed(4800)
        );
        assert_eq!(
            pulse_buffer(Some("PulseAudio (on PipeWire 0.3.48)"), 44_100),
            PulseBuffer::Fixed(4410)
        );
        assert_eq!(pulse_buffer(None, 48_000), PulseBuffer::ServerDefault);
        assert_eq!(pulse_buffer(Some(""), 48_000), PulseBuffer::ServerDefault);
    }

    #[test]
    fn a_default_that_is_not_first_moves_to_the_front() {
        let listed = vec![
            device("usb_mic", "USB Microphone", false),
            device("builtin_mic", "Built-in Microphone", false),
            device("speakers", "Speakers", true),
            device("speakers.monitor", "Monitor of Speakers", false),
            device("headset", "Headset", true),
            device("headset.monitor", "Monitor of Headset", false),
        ];
        let rows = plan_linux_sources(&listed, Some("pulseaudio:headset"), Some("pulseaudio:builtin_mic"));
        let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["Built-in Microphone", "USB Microphone", "Headset", "Speakers"]);
    }
}
