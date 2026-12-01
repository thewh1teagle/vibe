//! A recording in progress: every source's writer and meter, and the manifest that describes them.
//!
//! Owned by the session's writer thread. The audio callbacks only send it chunks.

use super::io::{is_disk_full, Fs};
use super::manifest::{Manifest, ManifestSource, Role, SessionState};
use super::status::{no_signal, Meter, SourceStatus, Warning, WarningKind, NO_SIGNAL_AFTER_NS};
use super::writer::{SourceWriter, WriterConfig, WriterEvent};
use chrono::{DateTime, FixedOffset};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Why a stream reported an error, as far as the recorder cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFailure {
    /// The device is gone; nothing more will arrive.
    DeviceLost,
    /// The stream complained but may keep delivering.
    Stream,
}

struct LiveSource {
    writer: SourceWriter,
    meter: Meter,
    failed: bool,
    stream_warned: bool,
    /// `disk_full` is said once per source, however often the disk fills up again.
    disk_full_warned: bool,
}

pub struct SessionWriter {
    fs: Arc<dyn Fs>,
    dir: PathBuf,
    manifest: Manifest,
    manifest_dirty: bool,
    started_ns: u64,
    started_wall: Option<DateTime<FixedOffset>>,
    sources: Vec<LiveSource>,
    no_signal_checked: bool,
}

impl SessionWriter {
    /// Creates the folder, the manifest and every source's first segment, or nothing: on an
    /// error the folder is removed again.
    pub fn create(fs: Arc<dyn Fs>, dir: &Path, mut manifest: Manifest, cfg: &WriterConfig, now_ns: u64) -> io::Result<Self> {
        let build = |manifest: &mut Manifest| -> io::Result<Vec<LiveSource>> {
            fs.create_dir_all(dir)?;
            manifest.state = SessionState::Recording;
            for source in &mut manifest.sources {
                source.segments = vec![super::writer::segment_name(&source.prefix, 1)];
            }
            // The manifest goes first: a segment never exists without the file that explains it.
            manifest.save(fs.as_ref(), dir)?;
            manifest
                .sources
                .iter()
                .map(|source| {
                    let cfg = WriterConfig {
                        fill_gaps: cfg.fill_gaps && source.gap_fill,
                        ..cfg.clone()
                    };
                    let writer =
                        SourceWriter::create(fs.clone(), dir.to_path_buf(), &source.prefix, source.format(), cfg, now_ns)?;
                    Ok(LiveSource {
                        writer,
                        meter: Meter::default(),
                        failed: false,
                        stream_warned: false,
                        disk_full_warned: false,
                    })
                })
                .collect()
        };
        match build(&mut manifest) {
            Ok(sources) => Ok(Self {
                fs,
                dir: dir.to_path_buf(),
                started_wall: DateTime::parse_from_rfc3339(&manifest.started_at).ok(),
                manifest,
                manifest_dirty: false,
                started_ns: now_ns,
                sources,
                no_signal_checked: false,
            }),
            Err(error) => {
                fs.remove_dir_all(dir).ok();
                Err(error)
            }
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn session_id(&self) -> &str {
        &self.manifest.session_id
    }

    pub fn elapsed_ms(&self, now_ns: u64) -> u64 {
        now_ns.saturating_sub(self.started_ns) / 1_000_000
    }

    /// Frames on disk for a source.
    #[cfg(test)]
    pub fn frames(&self, source: usize) -> u64 {
        self.sources.get(source).map_or(0, |live| live.writer.frames())
    }

    #[cfg(test)]
    pub fn filled_frames(&self, source: usize) -> u64 {
        self.sources.get(source).map_or(0, |live| live.writer.filled_frames())
    }

    pub fn push(&mut self, source: usize, at_ns: u64, data: &[u8], peak: f32) -> Vec<Warning> {
        let Some(live) = self.sources.get_mut(source) else {
            return Vec::new();
        };
        live.meter.on_chunk(at_ns, peak);
        live.writer.push(at_ns, data);
        self.absorb(source)
    }

    /// Whether a buffering source is still owed audio that was captured before `stop_ns`. A
    /// PulseAudio server hands audio over in blocks of up to two seconds; at Stop the last
    /// block is still on its way. Never true for sources that deliver as they capture.
    pub fn awaits_tail(&self, stop_ns: u64) -> bool {
        self.sources
            .iter()
            .any(|live| !live.failed && !live.writer.fills_gaps() && live.writer.tail_owed(stop_ns) > 0)
    }

    /// A buffer that arrived after Stop. From a buffering source, the part captured before
    /// `stop_ns` is kept; from any other source it is simply the last buffer of the recording.
    pub fn push_after_stop(&mut self, source: usize, stop_ns: u64, at_ns: u64, data: &[u8], peak: f32) -> Vec<Warning> {
        let Some(live) = self.sources.get_mut(source) else {
            return Vec::new();
        };
        if live.writer.fills_gaps() {
            return self.push(source, at_ns, data, peak);
        }
        live.meter.on_chunk(at_ns, peak);
        live.writer.push_tail(at_ns, stop_ns, data);
        self.absorb(source)
    }

    pub fn source_error(&mut self, source: usize, failure: SourceFailure, message: &str) -> Vec<Warning> {
        let (Some(live), Some(described)) = (self.sources.get_mut(source), self.manifest.sources.get_mut(source)) else {
            return Vec::new();
        };
        let label = role_label(described.role);
        match failure {
            SourceFailure::DeviceLost if !live.failed => {
                live.failed = true;
                live.writer.stop_filling();
                described.failed = Some(message.to_string());
                self.manifest_dirty = true;
                vec![Warning {
                    role: Some(described.role),
                    kind: WarningKind::DeviceLost,
                    message: format!("{label} \"{}\" stopped: {message}", described.device_name),
                }]
            }
            SourceFailure::Stream if !live.stream_warned && !live.failed => {
                live.stream_warned = true;
                vec![Warning {
                    role: Some(described.role),
                    kind: WarningKind::StreamError,
                    message: format!("{label} \"{}\" reported an error: {message}", described.device_name),
                }]
            }
            _ => Vec::new(),
        }
    }

    pub fn tick(&mut self, now_ns: u64) -> Vec<Warning> {
        let mut warnings = Vec::new();
        for index in 0..self.sources.len() {
            self.sources[index].writer.tick(now_ns);
            warnings.extend(self.absorb(index));
        }
        if !self.no_signal_checked && now_ns.saturating_sub(self.started_ns) >= NO_SIGNAL_AFTER_NS {
            self.no_signal_checked = true;
            for (live, described) in self.sources.iter().zip(&self.manifest.sources) {
                if let Some(message) = no_signal(described.role, live.failed, &live.meter) {
                    warnings.push(Warning {
                        role: Some(described.role),
                        kind: WarningKind::NoSignal,
                        message,
                    });
                }
            }
        }
        if self.manifest_dirty {
            self.save_manifest();
        }
        warnings
    }

    pub fn status(&mut self, now_ns: u64) -> Vec<SourceStatus> {
        self.sources
            .iter_mut()
            .zip(&self.manifest.sources)
            .map(|(live, described)| SourceStatus {
                role: described.role,
                name: described.device_name.clone(),
                state: live.meter.state(now_ns, live.failed),
                level: live.meter.take_level(),
            })
            .collect()
    }

    /// Stop: finalise every writer and leave the manifest `stopped` with what each source holds.
    pub fn finalize(mut self, now_ns: u64) -> Manifest {
        for index in 0..self.sources.len() {
            self.sources[index].writer.finalize(now_ns);
            self.absorb(index);
        }
        for (live, described) in self.sources.iter().zip(&mut self.manifest.sources) {
            described.frames = Some(live.writer.frames());
            described.filled_frames = Some(live.writer.filled_frames());
            described.dropped_frames = Some(live.writer.dropped_frames()).filter(|dropped| *dropped > 0);
            described.peak = Some(live.meter.session_peak());
            described.segments = live.writer.segments().to_vec();
        }
        self.manifest.duration_ms = Some(self.elapsed_ms(now_ns));
        self.manifest.state = SessionState::Stopped;
        self.save_manifest();
        self.manifest
    }

    fn save_manifest(&mut self) {
        // A failed save (disk full) is retried on the next tick; recovery can also do without it.
        self.manifest_dirty = self.manifest.save(self.fs.as_ref(), &self.dir).is_err();
    }

    /// Turn a writer's events into manifest updates and warnings.
    fn absorb(&mut self, index: usize) -> Vec<Warning> {
        let events = self.sources[index].writer.take_events();
        if events.is_empty() {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        let described: &mut ManifestSource = &mut self.manifest.sources[index];
        for event in events {
            match event {
                WriterEvent::FirstSample(at_ns) => {
                    let offset_ms = at_ns.saturating_sub(self.started_ns) / 1_000_000;
                    described.first_sample_offset_ms = Some(offset_ms);
                    described.first_sample_at = self
                        .started_wall
                        .map(|start| (start + chrono::Duration::milliseconds(offset_ms as i64)).to_rfc3339());
                    self.manifest_dirty = true;
                }
                WriterEvent::SegmentAdded => {
                    described.segments = self.sources[index].writer.segments().to_vec();
                    self.manifest_dirty = true;
                }
                WriterEvent::WriteFailed(error) => {
                    let label = role_label(described.role);
                    let (kind, message) = if is_disk_full(&error) {
                        if std::mem::replace(&mut self.sources[index].disk_full_warned, true) {
                            continue;
                        }
                        (
                            WarningKind::DiskFull,
                            format!("The disk is full: {label} audio is not being saved. Free some space to continue."),
                        )
                    } else {
                        (
                            WarningKind::StreamError,
                            format!("{label} audio could not be written: {error}"),
                        )
                    };
                    warnings.push(Warning {
                        role: Some(described.role),
                        kind,
                        message,
                    });
                }
            }
        }
        if self.manifest_dirty {
            self.save_manifest();
        }
        warnings
    }
}

pub fn role_label(role: Role) -> &'static str {
    match role {
        Role::Mic => "Microphone",
        Role::System => "System audio",
    }
}
