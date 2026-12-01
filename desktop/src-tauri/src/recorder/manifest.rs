//! `session.json`: what a recording session is, written atomically into its folder.

use super::io::{tmp_path, write_atomic, Fs};
use super::wav::{SampleFormat, WavFormat};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const MANIFEST_FILE: &str = "session.json";
pub const MIXED_FILE: &str = "mixed.wav";
pub const MIXED_PART_FILE: &str = "mixed.wav.part";
pub const MANIFEST_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Mic,
    System,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Role::Mic => "mic",
            Role::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    /// Streams are (or were, if the process died) writing.
    Recording,
    /// Writers were finalised; the mix has not been produced yet.
    Stopped,
    /// `mixed.wav` is in the folder and was announced with `record_finish`.
    Mixed,
    /// The project was saved; the folder is only waiting to be removed.
    Saved,
    /// The project was saved from a file that does not hold everything that was captured (the
    /// merge failed, or a segment could not be read): the captures stay in the folder for the
    /// user. Never offered for recovery again and never removed, except by an explicit discard.
    Kept,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestSource {
    pub role: Role,
    /// File name prefix of this source's segments: `mic`, `system`, `mic2`...
    pub prefix: String,
    pub device_name: String,
    pub device_id: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: SampleFormat,
    pub segments: Vec<String>,
    /// Whether delivery gaps of this source are filled with silence (not for a sound server
    /// that buffers: see `writer.rs`).
    #[serde(default = "yes")]
    pub gap_fill: bool,
    /// Wall-clock time of the first sample (RFC 3339), once one arrived.
    #[serde(default)]
    pub first_sample_at: Option<String>,
    /// The same instant as milliseconds after the session start; the mix delays the source by it.
    #[serde(default)]
    pub first_sample_offset_ms: Option<u64>,
    /// Set when the writers were finalised.
    #[serde(default)]
    pub frames: Option<u64>,
    /// How many of `frames` are silence the recorder inserted for delivery gaps.
    #[serde(default)]
    pub filled_frames: Option<u64>,
    /// Delivered frames that could not be written (a full disk), if any. Silence stands in for
    /// them once writing worked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_frames: Option<u64>,
    #[serde(default)]
    pub peak: Option<f32>,
    /// Why the source stopped early, if it did.
    #[serde(default)]
    pub failed: Option<String>,
}

fn yes() -> bool {
    true
}

impl ManifestSource {
    pub fn format(&self) -> WavFormat {
        WavFormat {
            sample_rate: self.sample_rate.max(1),
            channels: self.channels.max(1),
            sample_format: self.sample_format,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: u32,
    pub app_version: String,
    pub session_id: String,
    /// RFC 3339, local time with offset.
    pub started_at: String,
    /// The name the user gave the recording, already safe as a file stem.
    #[serde(default)]
    pub name: Option<String>,
    pub state: SessionState,
    /// A dictation capture: never offered for recovery, removed without being saved.
    #[serde(default)]
    pub ephemeral: bool,
    pub sources: Vec<ManifestSource>,
    /// Elapsed time when the writers were finalised.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub warning: Option<String>,
    /// The delivered file holds less than the captures do, so saving the project must not
    /// remove them (see [`SessionState::Kept`]).
    #[serde(default)]
    pub sources_kept: bool,
}

impl Manifest {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join(MANIFEST_FILE)
    }

    pub fn save(&self, fs: &dyn Fs, dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_atomic(fs, &Self::path(dir), &bytes)
    }

    /// The manifest, or the fully written temp copy if a crash caught the rename half way on a
    /// filesystem that lost the old name.
    pub fn load(fs: &dyn Fs, dir: &Path) -> io::Result<Manifest> {
        let path = Self::path(dir);
        let parse = |bytes: Vec<u8>| serde_json::from_slice::<Manifest>(&bytes).map_err(io::Error::other);
        match fs.read(&path).and_then(parse) {
            Ok(manifest) => Ok(manifest),
            Err(error) => fs.read(&tmp_path(&path)).and_then(parse).map_err(|_| error),
        }
    }

    /// The media file's name: the user's name, else the START time of the recording.
    pub fn media_name(&self) -> String {
        let stem = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| {
                chrono::DateTime::parse_from_rfc3339(&self.started_at)
                    .ok()
                    .map(|at| at.format("%Y-%m-%d %H-%M-%S").to_string())
            })
            .unwrap_or_else(|| self.session_id.clone());
        format!("{stem}.wav")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample() -> Manifest {
        Manifest {
            version: MANIFEST_VERSION,
            app_version: "3.4.0".into(),
            session_id: "20261201-143200-ab12".into(),
            started_at: "2026-12-01T14:32:00+02:00".into(),
            name: None,
            state: SessionState::Recording,
            ephemeral: false,
            sources: vec![ManifestSource {
                role: Role::Mic,
                prefix: "mic".into(),
                device_name: "MacBook Pro Microphone".into(),
                device_id: "coreaudio:BuiltInMic".into(),
                sample_rate: 48_000,
                channels: 1,
                sample_format: SampleFormat::F32,
                segments: vec!["mic-0001.wav".into()],
                gap_fill: true,
                first_sample_at: None,
                first_sample_offset_ms: None,
                frames: None,
                filled_frames: None,
                dropped_frames: None,
                peak: None,
                failed: None,
            }],
            duration_ms: None,
            warning: None,
            sources_kept: false,
        }
    }

    #[test]
    fn the_file_is_named_from_the_start_time_or_the_users_name() {
        let mut manifest = sample();
        assert_eq!(manifest.media_name(), "2026-12-01 14-32-00.wav");
        manifest.name = Some("Weekly sync".into());
        assert_eq!(manifest.media_name(), "Weekly sync.wav");
        manifest.name = Some("  ".into());
        assert_eq!(manifest.media_name(), "2026-12-01 14-32-00.wav");
    }

    #[test]
    fn the_json_uses_the_contract_spelling() {
        let json = serde_json::to_value(sample()).unwrap();
        assert_eq!(json["state"], "recording");
        assert_eq!(json["appVersion"], "3.4.0");
        assert_eq!(json["sources"][0]["role"], "mic");
        assert_eq!(json["sources"][0]["sampleFormat"], "f32");
        assert_eq!(json["sources"][0]["segments"][0], "mic-0001.wav");
        // An older, shorter manifest still loads.
        let minimal = r#"{"version":1,"appVersion":"3.4.0","sessionId":"x","startedAt":"2026-12-01T14:32:00+02:00",
            "state":"stopped","sources":[]}"#;
        assert_eq!(
            serde_json::from_str::<Manifest>(minimal).unwrap().state,
            SessionState::Stopped
        );
    }
}
