//! What stands between one source and its writer once a recording has been paused: it knows when
//! each buffer was captured, lets through what belongs to the recording, and joins the two ends
//! where a pause was cut out.
//!
//! Until the first pause nothing goes through here. The gate only listens, so that it knows the
//! stream when the first pause comes.
//!
//! When it cannot tell whether something was captured during a pause, it writes silence instead:
//! nothing said while paused is recorded, and the sources stay aligned.

use super::pause::PauseClock;
use super::wav::{SampleFormat, WavFormat};
use std::borrow::Cow;
use std::ops::Range;

/// A source whose usual latency is above this has broken timestamps: nothing that delivers as it
/// captures holds on to a second of audio.
const MAX_LATENCY_NS: u64 = 1_000_000_000;
/// A callback that says it is later than usual by more than this is not believed.
const MAX_LATE_NS: u64 = 10_000_000_000;
/// Buffers closer together than this came in one delivery.
const SAME_DELIVERY_NS: u64 = 20_000_000;
/// A delivery is judged after this long even if buffers keep coming.
const MAX_DELIVERY_NS: u64 = 100_000_000;
/// The estimates of where a stream began are kept for the last three to four of these, or as many
/// deliveries where those are further apart: longer than a late client needs to catch up.
const SLOT_NS: u64 = 1_000_000_000;
/// A buffering server hands over at least this often; a longer silence is a stream that stopped.
const MAX_BLOCK_NS: u64 = 4_000_000_000;
/// The two estimates of a capture time may differ by this much before it counts as unknown.
const UNSURE_NS: i64 = 20_000_000;
/// How long the last sample before a pause is faded into the audio after it.
const SEAM_NS: u64 = 8_000_000;
/// Further apart than this on the recording clock, two buffers do not meet: no seam.
const SEAM_REACH_NS: u64 = 100_000_000;

/// A part of a buffer that belongs to the recording.
#[derive(Debug)]
pub struct Piece<'a> {
    /// When it arrived, on the recording clock.
    pub at_ns: u64,
    pub data: Cow<'a, [u8]>,
    /// Not the buffer as it came, so the buffer's own peak says nothing about it.
    pub changed: bool,
}

/// A buffer whose delivery is not complete yet.
pub struct Held {
    pub at_ns: u64,
    pub data: Vec<u8>,
    pub peak: f32,
    /// Stop had been pressed, then, when it arrived.
    pub stop_ns: Option<u64>,
    position: u64,
}

/// Capture times for a server that buffers. It hands over audio in deliveries of up to two
/// seconds, many buffers in one instant, and says nothing of use about when they were captured.
/// But the last buffer of a delivery is fresh, and a frame's place in the stream tells how long
/// before that one it was captured.
struct Served {
    frames: u64,
    last_at_ns: Option<u64>,
    /// When the stream would have begun, by the last buffer that arrived.
    origin: i64,
    /// The earliest that came out since `slot_ns`, and in each of the three slots before.
    least: i64,
    slot_ns: u64,
    recent: [i64; 3],
    held: Vec<Held>,
}

impl Served {
    /// Count a buffer. Returns its place in the stream.
    fn arrive(&mut self, at_ns: u64, frames: u64, format: &WavFormat) -> u64 {
        let gap_ns = self.last_at_ns.map_or(0, |last| at_ns.saturating_sub(last));
        if gap_ns > MAX_BLOCK_NS {
            self.recent = [i64::MAX; 3];
            self.least = i64::MAX;
            self.slot_ns = at_ns;
        } else if at_ns.saturating_sub(self.slot_ns) >= SLOT_NS {
            self.recent.rotate_left(1);
            self.recent[2] = self.least;
            self.least = i64::MAX;
            self.slot_ns = at_ns;
        }
        let position = self.frames;
        self.frames += frames;
        self.last_at_ns = Some(at_ns);
        self.origin = at_ns as i64 - format.ns_of(self.frames) as i64;
        self.least = self.least.min(self.origin);
        position
    }

    /// When the stream began: at the earliest, and at the latest. They differ when the last
    /// seconds do not agree: the server skipped audio, or this client read it late.
    fn origins(&self) -> (i64, i64) {
        let earliest = self.recent.iter().fold(self.least, |least, origin| least.min(*origin));
        if self.origin - earliest > UNSURE_NS {
            (earliest, self.origin)
        } else {
            (earliest, earliest)
        }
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
    served: Option<Served>,
    /// The least latency the device reported.
    usual_ns: u64,
    /// Something was cut since the last piece.
    cut: bool,
    last_frame: Vec<u8>,
    /// Where the last piece ended, on the recording clock.
    last_end_ns: Option<u64>,
    /// Until when everything captured has been seen, in real time.
    seen_ns: u64,
    seam: Option<Seam>,
}

impl Gate {
    pub fn new(format: WavFormat, server_buffers: bool) -> Self {
        Self {
            format,
            served: server_buffers.then_some(Served {
                frames: 0,
                last_at_ns: None,
                origin: 0,
                least: i64::MAX,
                slot_ns: 0,
                recent: [i64::MAX; 3],
                held: Vec::new(),
            }),
            usual_ns: u64::MAX,
            cut: false,
            last_frame: Vec::new(),
            last_end_ns: None,
            seen_ns: 0,
            seam: None,
        }
    }

    /// Before the first pause: a buffer that has gone to the writer as it came.
    pub fn listen(&mut self, at_ns: u64, latency_ns: Option<u64>, data: &[u8]) {
        let frame = self.format.bytes_per_frame() as usize;
        let frames = (data.len() / frame) as u64;
        if frames == 0 {
            return;
        }
        match self.served.as_mut() {
            Some(served) => {
                served.arrive(at_ns, frames, &self.format);
            }
            None => self.usual_ns = self.usual_ns.min(latency_ns.unwrap_or(0)),
        }
        self.last_end_ns = Some(at_ns);
        self.last_frame.clear();
        self.last_frame
            .extend_from_slice(&data[(frames as usize - 1) * frame..frames as usize * frame]);
    }

    /// Whether everything captured up to `at_ns` has arrived, going by what was seen so far.
    pub fn has_seen(&self, at_ns: u64) -> bool {
        self.seen_ns >= at_ns
    }

    /// Whether buffers go through [`hold`](Self::hold) and [`release`](Self::release).
    pub fn is_served(&self) -> bool {
        self.served.is_some()
    }

    pub fn hold(&mut self, at_ns: u64, data: &[u8], peak: f32, stop_ns: Option<u64>) {
        let frame = self.format.bytes_per_frame() as usize;
        let data = &data[..data.len() / frame * frame];
        let Some(served) = self.served.as_mut().filter(|_| !data.is_empty()) else {
            return;
        };
        let position = served.arrive(at_ns, (data.len() / frame) as u64, &self.format);
        served.held.push(Held {
            at_ns,
            data: data.to_vec(),
            peak,
            stop_ns,
            position,
        });
    }

    /// The delivery that is complete at `now_ns`, if one is: no buffer of it can still come.
    pub fn complete(&mut self, now_ns: u64) -> Vec<Held> {
        let Some(served) = self.served.as_mut() else {
            return Vec::new();
        };
        let over = |held: &[Held]| {
            let (first, last) = (held.first()?.at_ns, held.last()?.at_ns);
            Some(now_ns.saturating_sub(last) > SAME_DELIVERY_NS || now_ns.saturating_sub(first) > MAX_DELIVERY_NS)
        };
        if over(&served.held).unwrap_or(false) {
            std::mem::take(&mut served.held)
        } else {
            Vec::new()
        }
    }

    /// The parts of a buffer of a complete delivery that belong to the recording.
    pub fn release<'a>(&mut self, pauses: &PauseClock, held: &'a Held) -> Vec<Piece<'a>> {
        let Some(served) = self.served.as_ref() else {
            return Vec::new();
        };
        let (earliest, latest) = served.origins();
        let begins = self.format.ns_of(held.position) as i64;
        let start = |origin: i64| (origin + begins).max(0) as u64;
        self.cut(pauses, held.at_ns, start(earliest), start(latest), &held.data)
    }

    /// The parts of a buffer that belong to the recording, in order, for a source that delivers
    /// as it captures. `latency_ns` is how long before its arrival the device says the first
    /// sample was captured.
    pub fn pass<'a>(&mut self, pauses: &PauseClock, at_ns: u64, latency_ns: Option<u64>, data: &'a [u8]) -> Vec<Piece<'a>> {
        let frame = self.format.bytes_per_frame() as usize;
        let data = &data[..data.len() / frame * frame];
        if data.is_empty() {
            return Vec::new();
        }
        let told_ns = latency_ns.unwrap_or(0);
        self.usual_ns = self.usual_ns.min(told_ns);
        let usual_ns = Some(self.usual_ns).filter(|usual| *usual <= MAX_LATENCY_NS).unwrap_or(0);
        let extra_ns = Some(told_ns - self.usual_ns)
            .filter(|extra| *extra <= MAX_LATE_NS)
            .unwrap_or(0);
        let length_ns = self.format.ns_of((data.len() / frame) as u64);
        let start_ns = at_ns.saturating_sub((usual_ns + extra_ns).max(length_ns));
        self.cut(pauses, at_ns, start_ns, start_ns, data)
    }

    /// `start_ns` places the buffer. Captured at `latest_ns` instead, more of it may belong to a
    /// pause; that part is silenced.
    fn cut<'a>(&mut self, pauses: &PauseClock, at_ns: u64, start_ns: u64, latest_ns: u64, data: &'a [u8]) -> Vec<Piece<'a>> {
        let format = self.format;
        let frame = format.bytes_per_frame() as usize;
        let frames = (data.len() / frame) as u64;
        let end_ns = start_ns + format.ns_of(frames);
        let late_ns = at_ns.saturating_sub(end_ns);
        self.seen_ns = self.seen_ns.max(end_ns);
        let unsure = (latest_ns > start_ns).then(|| pauses.kept(latest_ns, frames, &format));
        let mut pieces = Vec::new();
        for kept in pauses.kept(start_ns, frames, &format) {
            if kept.start > 0 {
                self.cut = true;
            }
            let whole = kept == (0..frames);
            let mut bytes = Cow::Borrowed(&data[kept.start as usize * frame..kept.end as usize * frame]);
            let mut changed = !whole;
            if let Some(sure) = &unsure {
                for silent in gaps(&kept, sure) {
                    let from = (silent.start - kept.start) as usize * frame;
                    let to = (silent.end - kept.start) as usize * frame;
                    bytes.to_mut()[from..to].fill(0);
                    changed = true;
                }
            }
            let ends_ns = pauses.recorded(start_ns + format.ns_of(kept.end));
            if std::mem::take(&mut self.cut) {
                self.open_seam(pauses.recorded(start_ns + format.ns_of(kept.start)));
            }
            if self.seam.is_some() {
                self.smooth(bytes.to_mut());
                changed = true;
            }
            self.last_end_ns = Some(ends_ns);
            // The next seam starts from what was really written.
            self.last_frame.clear();
            self.last_frame.extend_from_slice(&bytes[bytes.len() - frame..]);
            pieces.push(Piece {
                // As late as the buffer was: to the writer the stream runs on without a break.
                at_ns: if whole {
                    at_ns - (end_ns - ends_ns)
                } else {
                    ends_ns + late_ns
                },
                data: bytes,
                changed,
            });
            if kept.end < frames {
                self.cut = true;
            }
        }
        if pieces.is_empty() {
            self.cut = true;
        }
        pieces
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
    /// and nothing from during it is used.
    fn smooth(&mut self, bytes: &mut [u8]) {
        let Some(seam) = self.seam.as_mut() else { return };
        for frame in bytes.chunks_exact_mut(self.format.bytes_per_frame() as usize) {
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
    }
}

/// What of `range` none of the `covered` ranges, which are in order, covers.
fn gaps(range: &Range<u64>, covered: &[Range<u64>]) -> Vec<Range<u64>> {
    let mut gaps = Vec::new();
    let mut next = range.start;
    for part in covered {
        let (from, to) = (part.start.min(range.end), part.end.min(range.end));
        if from > next {
            gaps.push(next..from);
        }
        next = next.max(to);
    }
    if next < range.end {
        gaps.push(next..range.end);
    }
    gaps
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
