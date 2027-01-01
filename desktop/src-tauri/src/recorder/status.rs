//! What the recorder tells the UI: per-source levels and states, warnings, and the event payloads.

use super::manifest::Role;
use serde::Serialize;

/// -90 dBFS. Below it a buffer is digital silence: a muted input or a driver that only sends zeros.
pub const DIGITAL_SILENCE_PEAK: f32 = 3.162_277_6e-5;
/// Below this peak over a whole recording (about -80 dBFS) a source captured no sound (#1676).
pub const SILENCE_PEAK_THRESHOLD: f32 = 1.0e-4;
/// How long the microphone may deliver nothing but digital silence before `no_signal` is raised.
pub const NO_SIGNAL_AFTER_NS: u64 = 6_000_000_000;
/// A source that has not called back for this long shows as `no_data`.
pub const NO_DATA_AFTER_NS: u64 = 1_000_000_000;
/// The longest delivery block a source is given credit for.
const MAX_BLOCK_NS: u64 = 4_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    Live,
    Quiet,
    NoData,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    pub role: Role,
    pub name: String,
    pub state: SourceState,
    /// Peak since the previous status, 0..1.
    pub level: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    NoSignal,
    StreamError,
    DeviceLost,
    DiskFull,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Warning {
    pub role: Option<Role>,
    pub kind: WarningKind,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Finalizing,
    Mixing,
    Normalizing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishedSource {
    pub role: Role,
    pub name: String,
    pub duration_ms: u64,
    pub peak: f32,
    pub had_signal: bool,
}

/// `record_finish`. `path`, `name` and `warning` are what 3.3 sent; the rest is new.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishPayload {
    pub path: String,
    pub name: String,
    pub warning: Option<String>,
    pub session_id: String,
    pub started_at: String,
    pub duration_ms: u64,
    pub recovered: bool,
    /// The file holds less than what was captured (the merge failed, or part of a capture could
    /// not be read): every per-source capture stays in the session folder, also after the
    /// project is saved. `warning` names the folder.
    pub sources_kept: bool,
    pub sources: Vec<FinishedSource>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedSource {
    pub role: Role,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedRecording {
    pub session_id: String,
    pub started_at: String,
    pub name: Option<String>,
    pub duration_ms: u64,
    pub sources: Vec<InterruptedSource>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status {
        session_id: String,
        elapsed_ms: u64,
        /// How long the pause that is going on has lasted; `None` while recording.
        paused_ms: Option<u64>,
        sources: Vec<SourceStatus>,
    },
    Warning {
        session_id: String,
        warning: Warning,
    },
    Processing {
        session_id: String,
        stage: Stage,
    },
    Finish(FinishPayload),
    /// `record_error`: the recording ended without a file to hand over.
    Error {
        session_id: String,
        message: String,
    },
}

pub trait Events: Send + Sync {
    fn emit(&self, event: Event);
}

/// Level and liveness of one source, fed by its chunks.
#[derive(Debug, Default, Clone)]
pub struct Meter {
    window_peak: f32,
    session_peak: f32,
    last_chunk_ns: Option<u64>,
    last_signal_ns: Option<u64>,
    /// The last long pause between two buffers, and when it ended: a source that delivers in
    /// blocks (a PulseAudio server: up to two seconds at a time) is alive between them.
    pause_ns: u64,
    pause_ended_ns: u64,
}

impl Meter {
    pub fn on_chunk(&mut self, at_ns: u64, peak: f32) {
        let peak = if peak.is_finite() { peak.clamp(0.0, 1.0) } else { 0.0 };
        self.window_peak = self.window_peak.max(peak);
        self.session_peak = self.session_peak.max(peak);
        if let Some(pause_ns) = self.last_chunk_ns.map(|last| at_ns.saturating_sub(last)) {
            if pause_ns >= NO_DATA_AFTER_NS / 4 {
                self.pause_ns = pause_ns.min(MAX_BLOCK_NS);
                self.pause_ended_ns = at_ns;
            }
        }
        self.last_chunk_ns = Some(at_ns);
        if peak >= DIGITAL_SILENCE_PEAK {
            self.last_signal_ns = Some(at_ns);
        }
    }

    /// A buffer that was thrown away because the recording is paused: the device is alive, and
    /// what it heard is not looked at.
    pub fn on_dropped_chunk(&mut self, at_ns: u64) {
        self.last_chunk_ns = Some(at_ns);
    }

    pub fn session_peak(&self) -> f32 {
        self.session_peak
    }

    pub fn delivered(&self) -> bool {
        self.last_chunk_ns.is_some()
    }

    pub fn state(&self, now_ns: u64, failed: bool) -> SourceState {
        // One and a half blocks without a buffer, for a source that was just seen to deliver in blocks.
        let block_ns = if now_ns.saturating_sub(self.pause_ended_ns) <= 2 * self.pause_ns {
            self.pause_ns + self.pause_ns / 2
        } else {
            0
        };
        let alive_ns = NO_DATA_AFTER_NS.max(block_ns);
        let recent = |at: Option<u64>| at.is_some_and(|at| now_ns.saturating_sub(at) <= alive_ns);
        if failed {
            SourceState::Failed
        } else if !recent(self.last_chunk_ns) {
            SourceState::NoData
        } else if recent(self.last_signal_ns) {
            SourceState::Live
        } else {
            SourceState::Quiet
        }
    }

    /// The level to show, resetting the window.
    pub fn take_level(&mut self) -> f32 {
        std::mem::take(&mut self.window_peak)
    }
}

/// The `no_signal` rule, checked once, `NO_SIGNAL_AFTER_NS` into the recording.
///
/// Only the microphone, and only when everything it delivered so far was digital silence (or it
/// delivered nothing at all): a muted input, a dead virtual driver. A quiet room still has a noise
/// floor far above -90 dBFS, so a merely quiet microphone never trips it; system audio is silent
/// whenever nothing plays, so it is never judged.
pub fn no_signal(role: Role, failed: bool, meter: &Meter) -> Option<String> {
    if role != Role::Mic || failed || meter.session_peak() >= DIGITAL_SILENCE_PEAK {
        return None;
    }
    Some(if meter.delivered() {
        "The microphone is delivering silence. Check that it is not muted and that the right input is selected.".to_string()
    } else {
        "No audio is arriving from the microphone. Check that the right input is selected.".to_string()
    })
}

/// The `record_finish` warning for a recording in which no source captured any sound.
pub fn silence_warning(session_peak: f32, device_names: &[String]) -> Option<String> {
    (session_peak < SILENCE_PEAK_THRESHOLD).then(|| {
        format!(
            "The recording is silent: no sound was captured from {}. Check that the right device is selected and not muted.",
            device_names.join(" + ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fed(peaks: impl IntoIterator<Item = f32>) -> Meter {
        let mut meter = Meter::default();
        for (i, peak) in peaks.into_iter().enumerate() {
            meter.on_chunk(i as u64 * 10_000_000, peak);
        }
        meter
    }

    #[test]
    fn a_muted_microphone_raises_no_signal() {
        let zeros = fed(std::iter::repeat_n(0.0, 600));
        assert!(no_signal(Role::Mic, false, &zeros).unwrap().contains("silence"));
        // One LSB of 24-bit dither is still digital silence.
        let dither = fed(std::iter::repeat_n(1.0 / 8_388_608.0, 600));
        assert!(no_signal(Role::Mic, false, &dither).is_some());
        // Nothing delivered at all in six seconds is not a working microphone either.
        assert!(no_signal(Role::Mic, false, &Meter::default()).unwrap().contains("No audio"));
    }

    #[test]
    fn a_quiet_but_alive_microphone_does_not() {
        // A laptop microphone in a quiet office: noise floor around -65 dBFS.
        let office = fed((0..600).map(|i| 4.0e-4 + (i % 7) as f32 * 3.0e-5));
        assert!(no_signal(Role::Mic, false, &office).is_none());
        // A silent room on a good interface: about -84 dBFS of self-noise.
        let silent_room = fed(std::iter::repeat_n(6.0e-5, 600));
        assert!(no_signal(Role::Mic, false, &silent_room).is_none());
        // Zeros while Bluetooth connects, then the noise floor arrives.
        let late = fed(std::iter::repeat_n(0.0, 400).chain(std::iter::repeat_n(2.0e-4, 200)));
        assert!(no_signal(Role::Mic, false, &late).is_none());
    }

    #[test]
    fn system_audio_is_never_judged() {
        assert!(no_signal(Role::System, false, &fed(std::iter::repeat_n(0.0, 600))).is_none());
        assert!(no_signal(Role::System, false, &Meter::default()).is_none());
        // A failed microphone already has its own warning.
        assert!(no_signal(Role::Mic, true, &Meter::default()).is_none());
    }

    #[test]
    fn states_follow_the_last_second() {
        let mut meter = Meter::default();
        assert_eq!(meter.state(0, false), SourceState::NoData);
        meter.on_chunk(1_000_000_000, 0.2);
        assert_eq!(meter.state(1_100_000_000, false), SourceState::Live);
        // Buffers keep coming, all of them digital silence.
        for buffer in 1..=15u64 {
            meter.on_chunk(1_000_000_000 + buffer * 100_000_000, 0.0);
        }
        assert_eq!(meter.state(2_500_000_000, false), SourceState::Quiet);
        assert_eq!(meter.state(4_000_000_000, false), SourceState::NoData);
        assert_eq!(meter.state(4_000_000_000, true), SourceState::Failed);
        assert_eq!(meter.take_level(), 0.2);
        assert_eq!(meter.take_level(), 0.0);
    }

    #[test]
    fn a_source_that_delivers_in_blocks_is_alive_between_them() {
        const MS: u64 = 1_000_000;
        // PulseAudio with its default latency: two seconds of audio every two seconds.
        let mut meter = Meter::default();
        for block in 0..5u64 {
            for buffer in 0..12 {
                meter.on_chunk(block * 1956 * MS + buffer, 0.3);
            }
        }
        let last = 4 * 1956 * MS;
        assert_eq!(meter.state(last + 1900 * MS, false), SourceState::Live);
        // It really stopped: no buffer for a block and a half.
        assert_eq!(meter.state(last + 3100 * MS, false), SourceState::NoData);
        // One long silence (a loopback with nothing playing) is not a block size for ever.
        let mut loopback = Meter::default();
        loopback.on_chunk(0, 0.3);
        loopback.on_chunk(180_000 * MS, 0.3);
        for buffer in 1..=1000u64 {
            loopback.on_chunk(180_000 * MS + buffer * 10 * MS, 0.3);
        }
        assert_eq!(loopback.state(190_000 * MS + 1500 * MS, false), SourceState::NoData);
    }

    #[test]
    fn a_silent_session_gets_a_warning() {
        let names = vec!["Microsoft Teams Audio".to_string()];
        assert!(silence_warning(0.0, &names).unwrap().contains("Microsoft Teams Audio"));
        assert!(silence_warning(0.01, &names).is_none());
    }
}
