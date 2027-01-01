//! What stands between one source and its writer: it knows when each buffer was captured, lets
//! through what belongs to the recording, and joins the two ends where a pause was cut out.
//!
//! At a seam it also puts the source back on the recording clock. When a buffer was captured is
//! only known to a millisecond or so, and after a hundred pauses those errors would add up to an
//! audible shift between the sources. A few milliseconds more or less at a seam keep the error
//! at that of one seam, however many there were. Continuous audio is never touched.
//!
//! While no pause touches a buffer it is passed on as it came, the same bytes at the same time.

use super::pause::PauseClock;
use super::wav::{SampleFormat, WavFormat};
use std::borrow::Cow;

/// A reported latency above this is a broken timestamp, not a latency: nothing that delivers as
/// it captures holds on to a second of audio.
const MAX_LATENCY_NS: u64 = 1_000_000_000;
/// Buffers closer together than this came in one delivery.
const SAME_DELIVERY_NS: u64 = 20_000_000;
/// A buffering server hands over at least this often; a longer silence is a stream that stopped.
const MAX_BLOCK_NS: u64 = 4_000_000_000;
/// How long a position estimate lasts before newer ones replace it, so that it follows drift.
const ANCHOR_NS: u64 = 5_000_000_000;
/// How long the last sample before a pause is faded into the audio after it.
const SEAM_NS: u64 = 8_000_000;
/// Further apart than this on the recording clock, two buffers do not meet: no seam.
const SEAM_REACH_NS: u64 = 100_000_000;

/// The error at a seam that is left alone.
const SLACK_NS: i64 = 2_000_000;
/// At one seam, at most this much is left out after the pause, or put in, to get back in step.
/// More than that is a device clock that runs fast or slow, which is not corrected.
const MAX_TRIM_NS: u64 = 20_000_000;
const MAX_PAD_NS: u64 = 50_000_000;
/// How long after the first buffer a less late one may still show when the source began.
const REFERENCE_NS: u64 = 2_000_000_000;

/// A part of a buffer that belongs to the recording.
pub struct Piece<'a> {
    /// When it arrived, on the recording clock.
    pub at_ns: u64,
    pub data: Cow<'a, [u8]>,
    /// Only part of the buffer is here, so the buffer's own peak says nothing about it.
    pub partial: bool,
    /// Frames at the front that no device delivered: they fill in for what a seam was short.
    pub padded: u64,
}

/// Tells capture times from arrival times for a server that buffers. It hands over audio in
/// blocks of up to two seconds, as many buffers in one instant, but it never loses any: a
/// frame's place in the stream says when it was captured, once it is known when the stream
/// began. The last buffer of a block is the freshest; the least late one of the last seconds
/// gives that beginning.
struct StreamPosition {
    /// The stream cannot have begun before this.
    opened_ns: i64,
    first_delivery: bool,
    frames: u64,
    last_at_ns: Option<u64>,
    bucket_ns: u64,
    newest: i64,
    older: i64,
}

impl StreamPosition {
    fn new(opened_ns: u64) -> Self {
        Self {
            opened_ns: opened_ns as i64,
            first_delivery: true,
            frames: 0,
            last_at_ns: None,
            bucket_ns: opened_ns,
            newest: i64::MAX,
            older: i64::MAX,
        }
    }

    /// When the first of `frames` frames that arrived at `at_ns` was captured.
    fn captured_ns(&mut self, at_ns: u64, frames: u64, format: &WavFormat) -> u64 {
        let length_ns = format.ns_of(frames);
        let pause_ns = self.last_at_ns.map_or(0, |last| at_ns.saturating_sub(last));
        if pause_ns > MAX_BLOCK_NS {
            *self = Self::new(at_ns.saturating_sub(length_ns));
        } else if pause_ns > SAME_DELIVERY_NS {
            self.first_delivery = false;
        }
        self.last_at_ns = Some(at_ns);
        let begins_ns = format.ns_of(self.frames) as i64;
        self.frames += frames;
        let origin = at_ns as i64 - format.ns_of(self.frames) as i64;
        if at_ns.saturating_sub(self.bucket_ns) > ANCHOR_NS {
            self.bucket_ns = at_ns;
            self.older = self.newest;
            self.newest = origin;
        } else {
            self.newest = self.newest.min(origin);
        }
        let mut origin = self.newest.min(self.older);
        if self.first_delivery {
            // Nothing tells yet how much is still to come in this delivery.
            origin = origin.min(self.opened_ns);
        }
        (origin + begins_ns).max(0) as u64
    }
}

/// The last sample before a pause, faded into what comes after it. A blend of the two never goes
/// beyond either, so it cannot clip.
struct Seam {
    /// Per channel.
    from: Vec<f32>,
    done: u64,
    length: u64,
}

pub struct Gate {
    format: WavFormat,
    /// Set for a source whose server buffers.
    position: Option<StreamPosition>,
    /// Something was cut since the last piece.
    cut: bool,
    /// What may still be left out at this seam.
    trim_ns: u64,
    /// Where the source's file begins on the recording clock, by its capture times.
    reference: Option<i64>,
    /// The reference may still be refined until this instant; `None` once something was cut.
    reference_until_ns: Option<u64>,
    last_frame: Vec<u8>,
    /// Where the last piece ended, on the recording clock.
    last_end_ns: Option<u64>,
    seam: Option<Seam>,
}

impl Gate {
    pub fn new(format: WavFormat, server_buffers: bool, opened_ns: u64) -> Self {
        Self {
            format,
            position: server_buffers.then(|| StreamPosition::new(opened_ns)),
            cut: false,
            trim_ns: 0,
            reference: None,
            reference_until_ns: Some(u64::MAX),
            last_frame: Vec::new(),
            last_end_ns: None,
            seam: None,
        }
    }

    /// The parts of a buffer that belong to the recording, in order. Call it for every buffer,
    /// paused or not. `latency_ns` is how long before its arrival the device says the first
    /// sample was captured, `written` how many frames the source's file holds.
    pub fn pass<'a>(
        &mut self,
        pauses: &PauseClock,
        at_ns: u64,
        latency_ns: Option<u64>,
        mut written: u64,
        data: &'a [u8],
    ) -> Vec<Piece<'a>> {
        let format = self.format;
        let frame = format.bytes_per_frame() as usize;
        let frames = (data.len() / frame) as u64;
        if frames == 0 {
            return Vec::new();
        }
        let length_ns = format.ns_of(frames);
        let start_ns = match self.position.as_mut() {
            Some(position) => position.captured_ns(at_ns, frames, &format),
            None => {
                let latency_ns = latency_ns.filter(|latency| *latency <= MAX_LATENCY_NS).unwrap_or(0);
                at_ns.saturating_sub(latency_ns.max(length_ns))
            }
        };
        let late_ns = at_ns.saturating_sub(start_ns + length_ns);
        let mut pieces = Vec::new();
        for mut kept in pauses.kept(start_ns, frames, &format) {
            if kept.start > 0 {
                self.mark_cut();
            }
            let begins_ns = |first: u64| pauses.recorded(start_ns + format.ns_of(first));
            let origin = begins_ns(kept.start) as i64 - format.ns_of(written) as i64;
            let mut padded = 0;
            if self.cut {
                let error = self.reference.map_or(0, |reference| origin - reference);
                if error < -SLACK_NS {
                    let trim = format.frames_in(self.trim_ns.min(error.unsigned_abs()));
                    let trim = trim.min(kept.end - kept.start);
                    self.trim_ns -= format.ns_of(trim);
                    kept.start += trim;
                    if kept.is_empty() {
                        continue;
                    }
                } else if error > SLACK_NS {
                    padded = format.frames_in(MAX_PAD_NS.min(error.unsigned_abs()));
                }
            } else {
                self.refine_reference(at_ns, origin);
            }
            let whole = kept == (0..frames);
            let bytes = &data[kept.start as usize * frame..kept.end as usize * frame];
            let begins_ns = begins_ns(kept.start);
            let ends_ns = pauses.recorded(start_ns + format.ns_of(kept.end));
            if self.cut {
                self.cut = false;
                self.open_seam(begins_ns);
                if self.seam.is_none() {
                    padded = 0;
                }
            }
            written += padded + kept.end - kept.start;
            self.last_end_ns = Some(ends_ns);
            self.last_frame.clear();
            self.last_frame.extend_from_slice(&bytes[bytes.len() - frame..]);
            pieces.push(Piece {
                at_ns: if whole {
                    at_ns - (start_ns + length_ns - ends_ns)
                } else {
                    // As late as the buffer was: to the writer the stream runs on without a break.
                    ends_ns + late_ns
                },
                data: self.smooth(padded, bytes),
                partial: !whole,
                padded,
            });
            if kept.end < frames {
                self.mark_cut();
            }
        }
        if pieces.is_empty() {
            self.mark_cut();
        }
        pieces
    }

    fn mark_cut(&mut self) {
        if !self.cut {
            self.cut = true;
            self.trim_ns = MAX_TRIM_NS;
        }
        if self.reference.is_some() {
            self.reference_until_ns = None;
        }
    }

    /// Before anything is cut, the least late buffer of the first seconds tells best when the
    /// source began, just as it does for the writer's own first-sample time.
    fn refine_reference(&mut self, at_ns: u64, origin: i64) {
        if self.position.as_ref().is_some_and(|position| position.first_delivery) {
            return;
        }
        match (self.reference, self.reference_until_ns) {
            (None, _) => {
                self.reference = Some(origin);
                self.reference_until_ns = self.reference_until_ns.map(|_| at_ns + REFERENCE_NS);
            }
            (Some(reference), Some(until_ns)) if at_ns <= until_ns => self.reference = Some(reference.min(origin)),
            _ => {}
        }
    }

    fn open_seam(&mut self, begins_ns: u64) {
        self.seam = self
            .last_end_ns
            .filter(|end_ns| begins_ns.saturating_sub(*end_ns) < SEAM_REACH_NS)
            .map(|_| Seam {
                from: samples(&self.last_frame, self.format.sample_format).collect(),
                done: 0,
                length: self.format.frames_in(SEAM_NS).max(1),
            });
    }

    /// Lead in from the last sample before the pause. Only audio after the pause is touched,
    /// and nothing from during it is used. `padded` frames go in front, level with the first.
    fn smooth<'a>(&mut self, padded: u64, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        let Some(seam) = self.seam.as_mut() else {
            return Cow::Borrowed(bytes);
        };
        let frame_bytes = self.format.bytes_per_frame() as usize;
        let mut out = bytes[..frame_bytes].repeat(padded as usize);
        out.extend_from_slice(bytes);
        for frame in out.chunks_exact_mut(frame_bytes) {
            if seam.done >= seam.length {
                break;
            }
            let weight = 1.0 - seam.done as f32 / seam.length as f32;
            seam.done += 1;
            match self.format.sample_format {
                SampleFormat::I16 => {
                    for (sample, from) in frame.as_chunks_mut::<2>().0.iter_mut().zip(&seam.from) {
                        let after = f32::from(i16::from_le_bytes(*sample));
                        *sample = ((after + (from - after) * weight).round() as i16).to_le_bytes();
                    }
                }
                SampleFormat::F32 => {
                    for (sample, from) in frame.as_chunks_mut::<4>().0.iter_mut().zip(&seam.from) {
                        let after = f32::from_le_bytes(*sample);
                        *sample = (after + (from - after) * weight).to_le_bytes();
                    }
                }
            }
        }
        if seam.done >= seam.length {
            self.seam = None;
        }
        // The next seam starts from what was really written.
        let frame = self.last_frame.len();
        self.last_frame.copy_from_slice(&out[out.len() - frame..]);
        Cow::Owned(out)
    }
}

/// The samples as numbers, 16-bit ones in their own range.
fn samples(bytes: &[u8], format: SampleFormat) -> Box<dyn Iterator<Item = f32> + '_> {
    match format {
        SampleFormat::I16 => Box::new(bytes.as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)))),
        SampleFormat::F32 => Box::new(bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b))),
    }
}

/// Peak magnitude of a piece, 0..1, like the meter of a whole buffer.
pub fn peak(bytes: &[u8], format: &WavFormat) -> f32 {
    let scale = match format.sample_format {
        SampleFormat::I16 => 32768.0,
        SampleFormat::F32 => 1.0,
    };
    samples(bytes, format.sample_format)
        .map(|sample| (sample / scale).abs())
        .fold(0.0f32, f32::max)
        .min(1.0)
}
