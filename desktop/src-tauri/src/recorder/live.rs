//! A recording in progress: every source's writer and meter, and the manifest that describes them.
//!
//! Owned by the session's writer thread. The audio callbacks only send it chunks.

use super::gate::{self, Gate, Piece};
use super::io::{is_disk_full, Fs};
use super::manifest::{Manifest, ManifestSource, Role, SessionState};
use super::pause::PauseClock;
use super::status::{no_signal, Meter, SourceStatus, Warning, WarningKind, NO_SIGNAL_AFTER_NS};
use super::writer::{SourceWriter, WriterConfig, WriterEvent};
use chrono::{DateTime, FixedOffset};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// How long after Pause a buffering server may still hand over what was captured before it.
const PAUSE_SETTLED_NS: u64 = 4_500_000_000;

/// Why a stream reported an error, as far as the recorder cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFailure {
    /// The device is gone; nothing more will arrive.
    DeviceLost,
    /// The stream complained but may keep delivering.
    Stream,
}

/// One buffer as its stream delivered it.
pub struct Chunk<'a> {
    pub at_ns: u64,
    /// How long before `at_ns` the first sample was captured, if the device says.
    pub latency_ns: Option<u64>,
    pub data: &'a [u8],
    pub peak: f32,
}

struct LiveSource {
    gate: Gate,
    writer: SourceWriter,
    meter: Meter,
    failed: bool,
    stream_warned: bool,
    /// `disk_full` is said once per source, however often the disk fills up again.
    disk_full_warned: bool,
}

impl LiveSource {
    /// With `stop_ns` the buffer arrived after Stop.
    fn write(&mut self, at_ns: u64, data: &[u8], stop_ns: Option<u64>) {
        match stop_ns {
            Some(stop_ns) if !self.writer.fills_gaps() => self.writer.push_tail(at_ns, stop_ns, data),
            _ => self.writer.push(at_ns, data),
        }
    }
}

/// Every instant that comes in is real time. Writers and the manifest only see the recording
/// clock, which leaves the pauses out (`pause.rs`).
pub struct SessionWriter {
    /// Shared with the engine, which is where Pause and Resume are pressed.
    pauses: Arc<Mutex<PauseClock>>,
    /// The pause the files were last brought up to date for, and whether it had settled.
    checkpointed: Option<(u64, bool)>,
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
    pub fn create(
        fs: Arc<dyn Fs>,
        dir: &Path,
        mut manifest: Manifest,
        cfg: &WriterConfig,
        pauses: Arc<Mutex<PauseClock>>,
        now_ns: u64,
    ) -> io::Result<Self> {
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
                        gate: Gate::new(source.format(), !source.gap_fill),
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
                pauses,
                checkpointed: None,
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

    fn clock(&self) -> MutexGuard<'_, PauseClock> {
        self.pauses.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// How much has been recorded: pauses do not count.
    pub fn elapsed_ms(&self, now_ns: u64) -> u64 {
        self.clock().elapsed_ns(now_ns) / 1_000_000
    }

    pub fn paused_ms(&self, now_ns: u64) -> Option<u64> {
        self.clock().paused_ms(now_ns)
    }

    pub fn is_paused(&self) -> bool {
        self.clock().is_paused()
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

    #[cfg(test)]
    pub fn push(&mut self, source: usize, at_ns: u64, data: &[u8], peak: f32) -> Vec<Warning> {
        self.push_chunk(
            source,
            Chunk {
                at_ns,
                latency_ns: None,
                data,
                peak,
            },
        )
    }

    pub fn push_chunk(&mut self, source: usize, chunk: Chunk) -> Vec<Warning> {
        self.accept(source, chunk, None)
    }

    /// Before the first pause a buffer goes straight to its writer. From then on the gate takes
    /// out what was captured during a pause.
    fn accept(&mut self, source: usize, chunk: Chunk, stop_ns: Option<u64>) -> Vec<Warning> {
        // Read under the lock Pause takes: a buffer that arrives after the press sees it.
        let untouched = self.clock().is_untouched();
        let Some(live) = self.sources.get_mut(source) else {
            return Vec::new();
        };
        if !untouched {
            return self.accept_gated(source, chunk, stop_ns);
        }
        live.meter.on_chunk(chunk.at_ns, chunk.peak);
        live.write(chunk.at_ns, chunk.data, stop_ns);
        live.gate.listen(chunk.at_ns, chunk.latency_ns, chunk.data);
        self.absorb(source)
    }

    fn accept_gated(&mut self, source: usize, chunk: Chunk, stop_ns: Option<u64>) -> Vec<Warning> {
        if self.sources[source].gate.is_served() {
            let warnings = self.settle_source(source, chunk.at_ns);
            self.sources[source].gate.hold(chunk.at_ns, chunk.data, chunk.peak, stop_ns);
            return warnings;
        }
        // A copy: Pause takes the lock too and must not wait for the disk.
        let pauses = self.clock().clone();
        let pieces = self.sources[source]
            .gate
            .pass(&pauses, chunk.at_ns, chunk.latency_ns, chunk.data);
        let stop_ns = stop_ns.map(|stop_ns| pauses.recorded(stop_ns));
        self.write_pieces(source, chunk.at_ns, chunk.peak, pieces, stop_ns);
        self.absorb(source)
    }

    fn write_pieces(&mut self, source: usize, at_ns: u64, peak: f32, pieces: Vec<Piece>, stop_ns: Option<u64>) {
        let format = self.manifest.sources[source].format();
        let live = &mut self.sources[source];
        if pieces.is_empty() {
            live.meter.on_dropped_chunk(at_ns);
        }
        for piece in pieces {
            let peak = if piece.changed {
                gate::peak(&piece.data, &format)
            } else {
                peak
            };
            live.meter.on_chunk(at_ns, peak);
            live.write(piece.at_ns, &piece.data, stop_ns);
        }
    }

    /// Write the deliveries of buffering sources that are complete by now.
    pub fn settle(&mut self, now_ns: u64) -> Vec<Warning> {
        (0..self.sources.len())
            .flat_map(|source| self.settle_source(source, now_ns))
            .collect()
    }

    fn settle_source(&mut self, source: usize, now_ns: u64) -> Vec<Warning> {
        let delivery = self.sources[source].gate.complete(now_ns);
        if delivery.is_empty() {
            return Vec::new();
        }
        let pauses = self.clock().clone();
        for held in &delivery {
            let pieces = self.sources[source].gate.release(&pauses, held);
            let stop_ns = held.stop_ns.map(|stop_ns| pauses.recorded(stop_ns));
            self.write_pieces(source, held.at_ns, held.peak, pieces, stop_ns);
        }
        self.absorb(source)
    }

    /// Whether a buffering source is still owed audio that was captured before `stop_ns`. A
    /// PulseAudio server hands audio over in blocks of up to two seconds; at Stop the last
    /// block is still on its way. Never true for sources that deliver as they capture, nor for a
    /// pause before which everything has arrived: what the file is short of then is clock drift.
    pub fn awaits_tail(&self, stop_ns: u64) -> bool {
        let (recorded_ns, paused_since) = {
            let clock = self.clock();
            (clock.recorded(stop_ns), clock.paused_since())
        };
        if paused_since.is_some_and(|since| stop_ns.saturating_sub(since) >= PAUSE_SETTLED_NS) {
            return false;
        }
        self.sources.iter().any(|live| {
            !live.failed
                && !live.writer.fills_gaps()
                && !paused_since.is_some_and(|since| live.gate.has_seen(since))
                && live.writer.tail_owed(recorded_ns) > 0
        })
    }

    /// A buffer that arrived after Stop. From a buffering source, the part captured before
    /// `stop_ns` is kept; from any other source it is simply the last buffer of the recording.
    pub fn push_chunk_after_stop(&mut self, source: usize, stop_ns: u64, chunk: Chunk) -> Vec<Warning> {
        self.accept(source, chunk, Some(stop_ns))
    }

    #[cfg(test)]
    pub fn push_after_stop(&mut self, source: usize, stop_ns: u64, at_ns: u64, data: &[u8], peak: f32) -> Vec<Warning> {
        let chunk = Chunk {
            at_ns,
            latency_ns: None,
            data,
            peak,
        };
        self.push_chunk_after_stop(source, stop_ns, chunk)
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

    pub fn tick(&mut self, real_ns: u64) -> Vec<Warning> {
        let mut warnings = self.settle(real_ns);
        let (now_ns, paused_since) = {
            let clock = self.clock();
            (clock.recorded(real_ns), clock.paused_since())
        };
        self.checkpoint(real_ns, now_ns, paused_since);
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

    /// Once when a pause begins and once when it has settled: everything recorded so far goes to
    /// the disk, so a crash or a power cut hours into the pause costs nothing.
    fn checkpoint(&mut self, real_ns: u64, now_ns: u64, paused_since: Option<u64>) {
        let due = paused_since.map(|since| (since, real_ns.saturating_sub(since) >= PAUSE_SETTLED_NS));
        if self.checkpointed == due {
            return;
        }
        self.checkpointed = due;
        if let Some((_, settled)) = due {
            for live in &mut self.sources {
                live.writer.checkpoint(now_ns, settled);
            }
        }
    }

    pub fn status(&mut self, now_ns: u64) -> Vec<SourceStatus> {
        let paused = self.is_paused();
        self.sources
            .iter_mut()
            .zip(&self.manifest.sources)
            .map(|(live, described)| {
                let level = live.meter.take_level();
                SourceStatus {
                    role: described.role,
                    name: described.device_name.clone(),
                    state: live.meter.state(now_ns, live.failed),
                    level: if paused { 0.0 } else { level },
                }
            })
            .collect()
    }

    /// Stop: finalise every writer and leave the manifest `stopped` with what each source holds.
    pub fn finalize(mut self, real_ns: u64) -> Manifest {
        // Nothing more comes: whatever was held is complete.
        self.settle(u64::MAX);
        let now_ns = self.clock().recorded(real_ns);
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
        self.manifest.duration_ms = Some(self.elapsed_ms(real_ns));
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
