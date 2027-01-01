//! One source's audio on disk: rolling WAV segments whose length tracks wall-clock time.
//!
//! The writer is fed chunks with their arrival time and nothing else. It never drops or shortens
//! what a device delivered; the only thing it adds is silence, and only where the device really
//! delivered nothing:
//!
//! - **Gap on arrival.** A chunk that arrives more than `gap_threshold` later than its own length
//!   explains is held back, with what follows it, until it is clear what happened. A backlog (a
//!   stalled process or a sound server handing over what it had buffered) arrives faster than
//!   real time and closes the shortfall by itself: nothing is added. A real gap leaves the
//!   shortfall standing while audio is back at real-time pace: then the file is topped up with
//!   silence, by at most the arrival gap and at most what the wall clock says is missing.
//! - **Idle.** While a source stays silent (WASAPI loopback and the macOS tap send nothing when
//!   nothing plays) the file is topped up to `now - idle_margin` on every tick, so a long
//!   silence costs nothing at Stop and survives a crash.
//! - **Never for drift.** A device clock that runs slow never creates an arrival gap, so no
//!   silence is ever cut into continuous audio. A gap is measured against the shortfall the
//!   file already had at the last buffer before it, so drift that built up over an hour is
//!   never mistaken for part of a stall.
//! - **Never when the server buffers.** A PulseAudio or PipeWire stream loses nothing while
//!   the client is late; it only delivers late. Such sources are written exactly as delivered
//!   (`fill_gaps` off).
//!
//! When a write fails (a full disk) the audio that arrives is counted, not written, and the
//! writer tries again once a second, in the same file for as long as that file holds no audio.
//! Once writing works the lost stretch goes in as silence, so the sources stay aligned.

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
    /// Whether delivery gaps are filled with silence at all. Off for sources whose server
    /// buffers for a late client: there an arrival gap is lateness, never lost audio.
    pub fill_gaps: bool,
    /// Delivery gaps shorter than this are jitter and are left alone.
    pub gap_threshold_ns: u64,
    /// A held shortfall that has not shrunk for this long is a real gap.
    pub settle_ns: u64,
    /// A shortfall still shrinking after this long is a backlog too big to wait for: released
    /// without silence.
    pub max_hold_ns: u64,
    /// A source silent for this long is topped up on ticks.
    pub idle_after_ns: u64,
    /// Idle top-ups stop this far short of now.
    pub idle_margin_ns: u64,
    /// A tick this late means the process itself stalled: skip the idle top-up, a backlog may follow.
    pub tick_stall_ns: u64,
    /// How long after the first buffer the first-sample time may still be refined.
    pub first_sample_window_ns: u64,
    /// How long after a failed write the next one is tried. Audio that arrives in between is
    /// counted as lost and replaced by silence once writing works again.
    pub write_retry_ns: u64,
}

impl Default for WriterConfig {
    fn default() -> Self {
        const MS: u64 = 1_000_000;
        Self {
            segment_max_bytes: 1 << 30,
            segment_max_ns: 30 * 60 * 1000 * MS,
            header_every_ns: 2000 * MS,
            sync_every_ns: 10_000 * MS,
            fill_gaps: true,
            gap_threshold_ns: 400 * MS,
            settle_ns: 300 * MS,
            max_hold_ns: 3000 * MS,
            idle_after_ns: 1500 * MS,
            idle_margin_ns: 500 * MS,
            tick_stall_ns: 500 * MS,
            first_sample_window_ns: 2000 * MS,
            write_retry_ns: 1000 * MS,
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
    /// The shortfall the file already had before the gap (clock drift): not part of the gap.
    baseline: u64,
    /// The smallest shortfall against the wall clock seen while holding, and when it last shrank.
    least_lag: u64,
    least_lag_ns: u64,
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
    /// Delivered frames that were never written because writes were failing.
    dropped: u64,
    failing: bool,
    /// No write is tried before this instant: one attempt per `write_retry_ns` while failing.
    retry_at_ns: u64,
    /// The shortfall against the wall clock after the last delivered buffer was written, less
    /// the silence inserted since: what a slow device clock has cost so far.
    base_lag: u64,
    created_ns: u64,
    first_ns: Option<u64>,
    /// The first-sample time is refined until this instant.
    first_until_ns: u64,
    first_refined: bool,
    block_ns: u64,
    block_seen_ns: u64,
    /// Frames written after Stop.
    tail_taken: u64,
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
            dropped: 0,
            failing: false,
            retry_at_ns: 0,
            base_lag: 0,
            created_ns: now_ns,
            first_ns: None,
            first_until_ns: 0,
            first_refined: false,
            block_ns: 0,
            block_seen_ns: 0,
            tail_taken: 0,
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

    /// Frames the file holds or is owed, those of an undecided hold included: where the next
    /// one goes.
    pub fn position(&self) -> u64 {
        self.frames + self.debt + self.hold.as_ref().map_or(0, |hold| hold.frames)
    }

    /// Of what was just pushed, `frames` were put in by the recorder (`gate.rs`).
    pub fn count_filled(&mut self, frames: u64) {
        self.filled += frames;
    }

    pub fn filled_frames(&self) -> u64 {
        self.filled
    }

    /// Delivered frames lost to failing writes (a full disk); silence stands in for them.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped
    }

    pub fn stop_filling(&mut self) {
        self.fill_stopped = true;
    }

    pub fn fills_gaps(&self) -> bool {
        self.cfg.fill_gaps
    }

    /// Frames captured before `stop_ns` that a buffering server has not handed over yet: what
    /// the file is short of the wall clock, but never more than one delivery block (the server
    /// cannot be holding more than it delivers at a time; a larger shortfall is clock drift).
    /// Less than 50 ms is not worth holding Stop up for.
    pub fn tail_owed(&self, stop_ns: u64) -> u64 {
        let short = self.expected_frames(stop_ns).saturating_sub(self.frames + self.debt);
        let block = self.format.frames_in(self.block_ns + 50_000_000);
        let owed = short.min(block.saturating_sub(self.tail_taken));
        if owed >= self.format.frames_in(50_000_000) {
            owed
        } else {
            0
        }
    }

    /// A buffer that arrived after Stop from a server that was still holding audio captured
    /// before it. Only the part that is owed is written.
    pub fn push_tail(&mut self, now_ns: u64, stop_ns: u64, data: &[u8]) {
        let frame = self.format.bytes_per_frame();
        let frames = (data.len() as u64 / frame).min(self.tail_owed(stop_ns));
        if frames > 0 {
            self.write(now_ns, &data[..(frames * frame) as usize]);
            self.tail_taken += frames;
        }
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
        if self.hold.is_some() {
            self.last_arrival_ns = at_ns;
            self.hold_chunk(at_ns, data, frames);
            return;
        }
        // The longest pause between two buffers of the last ten seconds: the size of the
        // blocks this source is delivered in.
        let pause_ns = at_ns.saturating_sub(self.last_arrival_ns);
        if pause_ns >= self.block_ns || at_ns.saturating_sub(self.block_seen_ns) > 10_000_000_000 {
            self.block_ns = pause_ns;
            self.block_seen_ns = at_ns;
        }
        let missing_ns = pause_ns.saturating_sub(length_ns);
        self.last_arrival_ns = at_ns;
        if self.cfg.fill_gaps && missing_ns > self.cfg.gap_threshold_ns {
            let lag = self.expected_frames(at_ns).saturating_sub(self.frames + self.debt + frames);
            // Late, but the wall clock says nothing new is missing: the file is already that far.
            if lag.saturating_sub(self.base_lag) >= self.threshold_frames() {
                self.hold = Some(Hold {
                    started_ns: at_ns,
                    last_arrival_ns: at_ns,
                    missing: self.format.frames_in(missing_ns),
                    frames,
                    chunks: vec![data.to_vec()],
                    baseline: self.base_lag,
                    least_lag: lag,
                    least_lag_ns: at_ns,
                });
                return;
            }
        }
        self.write(at_ns, data);
        self.base_lag = self.lag_at(at_ns);
    }

    /// Frames the file is short of the wall clock at `at_ns`.
    fn lag_at(&self, at_ns: u64) -> u64 {
        self.expected_frames(at_ns).saturating_sub(self.frames + self.debt)
    }

    fn threshold_frames(&self) -> u64 {
        self.format.frames_in(self.cfg.gap_threshold_ns)
    }

    /// One more chunk behind a late one. Decides, if it can, what the lateness was.
    fn hold_chunk(&mut self, at_ns: u64, data: &[u8], frames: u64) {
        let written = self.frames + self.debt;
        let expected = self.expected_frames(at_ns);
        let threshold = self.threshold_frames();
        // Arrival jitter moves the shortfall by a few milliseconds; a backlog moves it by much more.
        let noise = self.format.frames_in(20_000_000);
        let (settle_ns, max_hold_ns) = (self.cfg.settle_ns, self.cfg.max_hold_ns);
        let Some(hold) = self.hold.as_mut() else { return };
        hold.chunks.push(data.to_vec());
        hold.frames += frames;
        hold.last_arrival_ns = at_ns;
        let lag = expected.saturating_sub(written + hold.frames);
        if lag + noise < hold.least_lag {
            hold.least_lag = lag;
            hold.least_lag_ns = at_ns;
        }
        // Only what the stall added: the shortfall from before it is drift, not a gap.
        let excess = lag.saturating_sub(hold.baseline);
        let fill = if excess < threshold {
            // The backlog caught up to where the file was before the stall: nothing was lost.
            Some(0)
        } else if at_ns.saturating_sub(hold.least_lag_ns) >= settle_ns {
            // Audio is back at real-time pace and the shortfall stands: a real gap.
            Some(excess.min(hold.missing))
        } else if at_ns.saturating_sub(hold.started_ns) >= max_hold_ns {
            Some(0)
        } else {
            None
        };
        if let Some(fill) = fill {
            self.release_hold(at_ns, fill);
        }
    }

    /// The silence a hold deserves when time, not a chunk, ends it: the shortfall as of its last
    /// chunk if that had stopped shrinking, nothing if a backlog was still coming in.
    fn overdue_fill(&self, now_ns: u64) -> Option<u64> {
        let hold = self.hold.as_ref()?;
        let lag = self
            .expected_frames(hold.last_arrival_ns)
            .saturating_sub(self.frames + self.debt + hold.frames);
        if now_ns.saturating_sub(hold.least_lag_ns) >= self.cfg.settle_ns {
            Some(lag.saturating_sub(hold.baseline).min(hold.missing))
        } else if now_ns.saturating_sub(hold.started_ns) >= self.cfg.max_hold_ns {
            Some(0)
        } else {
            None
        }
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
        if let Some(fill) = self.overdue_fill(now_ns) {
            self.release_hold(now_ns, fill);
        } else if self.hold.is_none()
            && self.cfg.fill_gaps
            && !stalled
            && !self.fill_stopped
            && self.first_ns.is_some()
            && now_ns.saturating_sub(self.last_arrival_ns) > self.cfg.idle_after_ns
        {
            let target = self.expected_frames(now_ns.saturating_sub(self.cfg.idle_margin_ns));
            let have = self.frames + self.debt;
            if target > have {
                self.fill(now_ns, target - have);
            }
        }
        self.maintain(now_ns);
    }

    /// Stop: write what is held, top the file up to now, make the header final.
    pub fn finalize(&mut self, now_ns: u64) {
        self.announce_first_sample();
        if self.hold.is_some() {
            // Still undecided at Stop: silence only if the shortfall had settled.
            let fill = self.overdue_fill(now_ns).unwrap_or(0);
            self.release_hold(now_ns, fill);
        }
        let idle_ns = now_ns.saturating_sub(self.last_arrival_ns);
        if self.cfg.fill_gaps && !self.fill_stopped && self.first_ns.is_some() && idle_ns > self.cfg.gap_threshold_ns {
            let lag = self.lag_at(now_ns);
            self.fill(now_ns, lag.min(self.format.frames_in(idle_ns)));
        }
        self.close_segment();
    }

    /// Frames the wall clock says the file should hold at `at_ns`.
    fn expected_frames(&self, at_ns: u64) -> u64 {
        self.first_ns
            .map_or(0, |first| self.format.frames_in(at_ns.saturating_sub(first)))
    }

    /// Write `fill` frames of silence (if that is a gap worth filling), then the held audio.
    fn release_hold(&mut self, now_ns: u64, fill: u64) {
        let Some(hold) = self.hold.take() else { return };
        if !self.fill_stopped && fill >= self.threshold_frames() {
            self.fill(now_ns, fill);
        }
        for chunk in &hold.chunks {
            self.write(now_ns, chunk);
        }
        self.base_lag = self.lag_at(hold.last_arrival_ns);
    }

    /// Silence for a delivery gap. It closes the shortfall, drift included, by that much.
    fn fill(&mut self, now_ns: u64, frames: u64) {
        self.base_lag = self.base_lag.saturating_sub(frames);
        self.write_silence(now_ns, frames);
    }

    /// Create the next segment. Its name is recorded only once the header is in the file: a
    /// failed attempt leaves the index where it was, and the next one creates (truncates) the
    /// same file again instead of leaving one more behind.
    fn open_segment(&mut self, now_ns: u64) -> io::Result<()> {
        let name = segment_name(&self.prefix, self.segments.len() + 1);
        let mut file = self.fs.create(&self.dir.join(&name))?;
        file.append(&header(&self.format, 0))?;
        self.segments.push(name);
        self.events.push(WriterEvent::SegmentAdded);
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

    fn fail(&mut self, now_ns: u64, error: io::Error) {
        self.retry_at_ns = now_ns.saturating_add(self.cfg.write_retry_ns);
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
                self.fail(now_ns, error);
                false
            }
        }
    }

    /// Write delivered audio. While writes fail it is counted as lost and owed as silence.
    fn write(&mut self, now_ns: u64, data: &[u8]) {
        let frames = data.len() as u64 / self.format.bytes_per_frame();
        if self.debt > 0 {
            let debt = std::mem::take(&mut self.debt);
            self.write_silence(now_ns, debt);
            if self.debt > 0 {
                self.debt += frames;
                self.dropped += frames;
                return;
            }
        }
        if !self.append(now_ns, data, frames, false) {
            self.dropped += frames;
        }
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
    /// debt and the segment is given up, since its tail may be torn: one that holds audio is
    /// closed and the next write starts a new file; one that holds none is created again under
    /// the same name. While writes are failing, only one is tried per `write_retry_ns`.
    fn append(&mut self, now_ns: u64, data: &[u8], frames: u64, silence: bool) -> bool {
        if self.failing && now_ns < self.retry_at_ns {
            self.debt += frames;
            return false;
        }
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
                if segment.data_bytes == 0 {
                    // Nothing in it but a header and perhaps half a buffer: forget the handle
                    // and the name, so the retry truncates this file instead of adding another.
                    self.segment = None;
                    self.segments.pop();
                } else {
                    self.close_segment();
                }
                self.debt += frames;
                self.fail(now_ns, error);
                false
            }
        }
    }

    /// A pause begins: nothing may arrive for hours, and the recording clock that paces
    /// [`tick`](Self::tick) stands still, so the file is brought up to date now. With `settled`,
    /// what belongs before the pause has had time to arrive, so a hold is decided as well.
    pub fn checkpoint(&mut self, now_ns: u64, settled: bool) {
        if settled {
            if let Some(fill) = self.overdue_fill(now_ns.saturating_add(self.cfg.max_hold_ns)) {
                self.release_hold(now_ns, fill);
            }
        }
        let Some(segment) = self.segment.as_mut() else { return };
        if segment.data_bytes != segment.header_bytes
            && segment
                .file
                .write_at(0, &header(&self.format, segment.data_bytes as u32))
                .is_ok()
        {
            segment.header_bytes = segment.data_bytes;
        }
        if segment.data_bytes != segment.synced_bytes && segment.file.sync_data().is_ok() {
            segment.synced_bytes = segment.data_bytes;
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
