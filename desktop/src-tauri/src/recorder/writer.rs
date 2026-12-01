//! One source's audio on disk: rolling WAV segments whose length tracks wall-clock time.
//!
//! The writer is fed chunks with their arrival time and nothing else. It never drops or shortens
//! what a device delivered; the only thing it adds is silence, and only where the device really
//! delivered nothing:
//!
//! - **Gap on arrival.** A chunk that arrives more than `gap_threshold` later than its own length
//!   explains is held for `hold` (a stalled process hands over its backlog in a burst, and that
//!   backlog must not be mistaken for a gap). Then the file is topped up with silence, by at most
//!   the arrival gap and at most what the wall clock says is missing.
//! - **Idle.** While a source stays silent (WASAPI loopback sends no packets when nothing plays)
//!   the file is topped up to `now - idle_margin` on every tick, so a long silence costs nothing
//!   at Stop and survives a crash.
//! - **Never for drift.** A device clock that runs slow never creates an arrival gap, so no
//!   silence is ever cut into continuous audio.

use super::io::{Fs, FsFile};
use super::wav::{header, WavFormat};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct WriterConfig {
    /// A segment rolls before its data passes this size (well under the 4 GiB WAV limit).
    pub segment_max_bytes: u64,
    pub segment_max_ns: u64,
    /// How often the header is brought up to date.
    pub header_every_ns: u64,
    pub sync_every_ns: u64,
    /// Delivery gaps shorter than this are jitter and are left alone.
    pub gap_threshold_ns: u64,
    /// How long a late chunk waits for a backlog to show up behind it.
    pub hold_ns: u64,
    /// A source silent for this long is topped up on ticks.
    pub idle_after_ns: u64,
    /// Idle top-ups stop this far short of now.
    pub idle_margin_ns: u64,
    /// A tick this late means the process itself stalled: skip the idle top-up, a backlog may follow.
    pub tick_stall_ns: u64,
    /// How long after the first buffer the first-sample time may still be refined.
    pub first_sample_window_ns: u64,
}

impl Default for WriterConfig {
    fn default() -> Self {
        const MS: u64 = 1_000_000;
        Self {
            segment_max_bytes: 1 << 30,
            segment_max_ns: 30 * 60 * 1000 * MS,
            header_every_ns: 2000 * MS,
            sync_every_ns: 10_000 * MS,
            gap_threshold_ns: 400 * MS,
            hold_ns: 200 * MS,
            idle_after_ns: 1500 * MS,
            idle_margin_ns: 500 * MS,
            tick_stall_ns: 500 * MS,
            first_sample_window_ns: 2000 * MS,
        }
    }
}

#[derive(Debug)]
pub enum WriterEvent {
    /// The first sample's time. Sent with the first buffer, and once more if the buffers of
    /// the first seconds showed that it was earlier.
    FirstSample(u64),
    /// A new segment file exists; the manifest should list it.
    SegmentAdded,
    /// A write or create failed. Raised once per failure streak.
    WriteFailed(io::Error),
}

struct Segment {
    file: Box<dyn FsFile>,
    data_bytes: u64,
    /// The data length the header on disk states.
    header_bytes: u64,
    synced_bytes: u64,
    last_header_ns: u64,
    last_sync_ns: u64,
}

struct Hold {
    started_ns: u64,
    last_arrival_ns: u64,
    /// The arrival gap that started the hold, in frames.
    missing: u64,
    frames: u64,
    chunks: Vec<Vec<u8>>,
}

pub struct SourceWriter {
    fs: Arc<dyn Fs>,
    dir: PathBuf,
    prefix: String,
    format: WavFormat,
    cfg: WriterConfig,
    segment: Option<Segment>,
    segments: Vec<String>,
    /// Frames on disk, inserted silence included.
    frames: u64,
    filled: u64,
    /// Frames that could not be written; paid back as silence once writing works again.
    debt: u64,
    failing: bool,
    created_ns: u64,
    first_ns: Option<u64>,
    /// The first-sample time is refined until this instant.
    first_until_ns: u64,
    first_refined: bool,
    last_arrival_ns: u64,
    last_tick_ns: Option<u64>,
    hold: Option<Hold>,
    /// A lost device gets no more silence appended.
    fill_stopped: bool,
    events: Vec<WriterEvent>,
}

static ZEROS: [u8; 1 << 16] = [0; 1 << 16];

pub fn segment_name(prefix: &str, index: usize) -> String {
    format!("{prefix}-{index:04}.wav")
}

impl SourceWriter {
    /// Creates the first segment, so a source that cannot write fails the start.
    pub fn create(
        fs: Arc<dyn Fs>,
        dir: PathBuf,
        prefix: &str,
        format: WavFormat,
        cfg: WriterConfig,
        now_ns: u64,
    ) -> io::Result<Self> {
        let mut writer = Self {
            fs,
            dir,
            prefix: prefix.to_string(),
            format,
            cfg,
            segment: None,
            segments: Vec::new(),
            frames: 0,
            filled: 0,
            debt: 0,
            failing: false,
            created_ns: now_ns,
            first_ns: None,
            first_until_ns: 0,
            first_refined: false,
            last_arrival_ns: now_ns,
            last_tick_ns: None,
            hold: None,
            fill_stopped: false,
            events: Vec::new(),
        };
        writer.open_segment(now_ns)?;
        writer.events.clear();
        Ok(writer)
    }

    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn filled_frames(&self) -> u64 {
        self.filled
    }

    pub fn stop_filling(&mut self) {
        self.fill_stopped = true;
    }

    pub fn take_events(&mut self) -> Vec<WriterEvent> {
        std::mem::take(&mut self.events)
    }

    /// A chunk of whole interleaved frames that arrived at `at_ns`.
    pub fn push(&mut self, at_ns: u64, data: &[u8]) {
        let frame = self.format.bytes_per_frame() as usize;
        let data = &data[..data.len() / frame * frame];
        let frames = (data.len() / frame) as u64;
        if frames == 0 {
            return;
        }
        let length_ns = self.format.ns_of(frames);
        let Some(first_ns) = self.first_ns else {
            let first_ns = at_ns.saturating_sub(length_ns).max(self.created_ns);
            self.first_ns = Some(first_ns);
            self.first_until_ns = at_ns + self.cfg.first_sample_window_ns;
            self.last_arrival_ns = at_ns;
            self.events.push(WriterEvent::FirstSample(first_ns));
            self.write(at_ns, data);
            return;
        };
        // A buffer can arrive late but never early, so the earliest "arrival minus everything
        // delivered so far" is the best estimate of when the first sample was captured. A driver
        // that hands over half a second in one burst would otherwise look half a second late.
        if at_ns <= self.first_until_ns && self.hold.is_none() && self.filled == 0 && self.debt == 0 {
            let earlier = at_ns
                .saturating_sub(self.format.ns_of(self.frames + frames))
                .max(self.created_ns);
            if earlier < first_ns {
                self.first_ns = Some(earlier);
                self.first_refined = true;
            }
        } else if at_ns > self.first_until_ns {
            self.announce_first_sample();
        }
        if let Some(hold) = &mut self.hold {
            if at_ns.saturating_sub(hold.started_ns) < self.cfg.hold_ns {
                hold.chunks.push(data.to_vec());
                hold.frames += frames;
                hold.last_arrival_ns = at_ns;
                self.last_arrival_ns = at_ns;
                return;
            }
            self.resolve_hold(at_ns);
        }
        let missing_ns = at_ns.saturating_sub(self.last_arrival_ns).saturating_sub(length_ns);
        self.last_arrival_ns = at_ns;
        if missing_ns > self.cfg.gap_threshold_ns {
            self.hold = Some(Hold {
                started_ns: at_ns,
                last_arrival_ns: at_ns,
                missing: self.format.frames_in(missing_ns),
                frames,
                chunks: vec![data.to_vec()],
            });
            return;
        }
        self.write(at_ns, data);
    }

    fn announce_first_sample(&mut self) {
        if let (true, Some(first_ns)) = (std::mem::take(&mut self.first_refined), self.first_ns) {
            self.events.push(WriterEvent::FirstSample(first_ns));
        }
    }

    /// Housekeeping, every 50 ms or so: resolve a hold, top up an idle source, flush.
    pub fn tick(&mut self, now_ns: u64) {
        if now_ns > self.first_until_ns {
            self.announce_first_sample();
        }
        let stalled = self
            .last_tick_ns
            .is_none_or(|last| now_ns.saturating_sub(last) > self.cfg.tick_stall_ns);
        self.last_tick_ns = Some(now_ns);
        if self
            .hold
            .as_ref()
            .is_some_and(|hold| now_ns.saturating_sub(hold.started_ns) >= self.cfg.hold_ns)
        {
            self.resolve_hold(now_ns);
        } else if self.hold.is_none()
            && !stalled
            && !self.fill_stopped
            && self.first_ns.is_some()
            && now_ns.saturating_sub(self.last_arrival_ns) > self.cfg.idle_after_ns
        {
            let target = self.expected_frames(now_ns.saturating_sub(self.cfg.idle_margin_ns));
            let have = self.frames + self.debt;
            if target > have {
                self.write_silence(now_ns, target - have);
            }
        }
        self.maintain(now_ns);
    }

    /// Stop: write what is held, top the file up to now, make the header final.
    pub fn finalize(&mut self, now_ns: u64) {
        self.announce_first_sample();
        if self.hold.is_some() {
            self.resolve_hold(now_ns);
        }
        let idle_ns = now_ns.saturating_sub(self.last_arrival_ns);
        if !self.fill_stopped && self.first_ns.is_some() && idle_ns > self.cfg.gap_threshold_ns {
            let lag = self.expected_frames(now_ns).saturating_sub(self.frames + self.debt);
            self.write_silence(now_ns, lag.min(self.format.frames_in(idle_ns)));
        }
        self.close_segment();
    }

    /// Frames the wall clock says the file should hold at `at_ns`.
    fn expected_frames(&self, at_ns: u64) -> u64 {
        self.first_ns
            .map_or(0, |first| self.format.frames_in(at_ns.saturating_sub(first)))
    }

    fn resolve_hold(&mut self, now_ns: u64) {
        let Some(hold) = self.hold.take() else { return };
        // What is still missing once the held audio is counted: a backlog shrinks it to nothing.
        let lag = self
            .expected_frames(hold.last_arrival_ns)
            .saturating_sub(self.frames + self.debt + hold.frames);
        let fill = lag.min(hold.missing);
        if !self.fill_stopped && fill >= self.format.frames_in(self.cfg.gap_threshold_ns) {
            self.write_silence(now_ns, fill);
        }
        for chunk in &hold.chunks {
            self.write(now_ns, chunk);
        }
    }

    fn open_segment(&mut self, now_ns: u64) -> io::Result<()> {
        let name = segment_name(&self.prefix, self.segments.len() + 1);
        let mut file = self.fs.create(&self.dir.join(&name))?;
        // The name is recorded even if the header write fails: the file exists and recovery
        // will repair or skip it.
        self.segments.push(name);
        self.events.push(WriterEvent::SegmentAdded);
        file.append(&header(&self.format, 0))?;
        self.segment = Some(Segment {
            file,
            data_bytes: 0,
            header_bytes: 0,
            synced_bytes: 0,
            last_header_ns: now_ns,
            last_sync_ns: now_ns,
        });
        Ok(())
    }

    fn fail(&mut self, error: io::Error) {
        if !self.failing {
            self.failing = true;
            self.events.push(WriterEvent::WriteFailed(error));
        }
    }

    fn ready(&mut self, now_ns: u64) -> bool {
        if self.segment.is_some() {
            return true;
        }
        match self.open_segment(now_ns) {
            Ok(()) => true,
            Err(error) => {
                self.fail(error);
                false
            }
        }
    }

    fn write(&mut self, now_ns: u64, data: &[u8]) {
        let frames = data.len() as u64 / self.format.bytes_per_frame();
        if self.debt > 0 {
            let debt = std::mem::take(&mut self.debt);
            self.write_silence(now_ns, debt);
            if self.debt > 0 {
                self.debt += frames;
                return;
            }
        }
        self.append(now_ns, data, frames, false);
    }

    fn write_silence(&mut self, now_ns: u64, mut frames: u64) {
        let frame = self.format.bytes_per_frame();
        let block = (ZEROS.len() as u64 / frame).max(1);
        while frames > 0 {
            let count = frames.min(block);
            frames -= count;
            if !self.append(now_ns, &ZEROS[..(count * frame) as usize], count, true) {
                self.debt += frames;
                return;
            }
        }
    }

    /// Append to the current segment, rolling first if it is full. On failure the frames become
    /// debt and the segment is given up: its tail may be torn, so the next write starts a new file.
    fn append(&mut self, now_ns: u64, data: &[u8], frames: u64, silence: bool) -> bool {
        let max_frames = self.format.frames_in(self.cfg.segment_max_ns).max(1);
        let frame = self.format.bytes_per_frame();
        if self.segment.as_ref().is_some_and(|segment| {
            segment.data_bytes > 0
                && (segment.data_bytes + data.len() as u64 > self.cfg.segment_max_bytes
                    || segment.data_bytes / frame >= max_frames)
        }) {
            self.close_segment();
        }
        if !self.ready(now_ns) {
            self.debt += frames;
            return false;
        }
        let Some(segment) = self.segment.as_mut() else { return false };
        match segment.file.append(data) {
            Ok(()) => {
                segment.data_bytes += data.len() as u64;
                self.frames += frames;
                if silence {
                    self.filled += frames;
                }
                self.failing = false;
                true
            }
            Err(error) => {
                self.close_segment();
                self.debt += frames;
                self.fail(error);
                false
            }
        }
    }

    fn maintain(&mut self, now_ns: u64) {
        let Some(segment) = self.segment.as_mut() else { return };
        if segment.data_bytes != segment.header_bytes && now_ns.saturating_sub(segment.last_header_ns) >= self.cfg.header_every_ns
        {
            segment.last_header_ns = now_ns;
            if segment
                .file
                .write_at(0, &header(&self.format, segment.data_bytes as u32))
                .is_ok()
            {
                segment.header_bytes = segment.data_bytes;
            }
        }
        if segment.data_bytes != segment.synced_bytes && now_ns.saturating_sub(segment.last_sync_ns) >= self.cfg.sync_every_ns {
            segment.last_sync_ns = now_ns;
            if segment.file.sync_data().is_ok() {
                segment.synced_bytes = segment.data_bytes;
            }
        }
    }

    /// Final header and sync for the current segment. Best effort: recovery repairs what this
    /// could not write.
    fn close_segment(&mut self) {
        if let Some(mut segment) = self.segment.take() {
            if segment.data_bytes != segment.header_bytes {
                segment
                    .file
                    .write_at(0, &header(&self.format, segment.data_bytes as u32))
                    .ok();
            }
            segment.file.sync_data().ok();
        }
    }
}
