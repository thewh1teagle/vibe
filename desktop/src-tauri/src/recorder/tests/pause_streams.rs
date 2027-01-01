//! Synthetic streams for the pause tests. Every sample carries the instant it was captured at, so
//! the files themselves say what went in.

use super::support::*;
use crate::recorder::engine::SourceSpec;
use crate::recorder::live::{Chunk, SessionWriter};
use crate::recorder::manifest::{Manifest, Role};
use crate::recorder::pause::RESUME_GUARD_NS;
use crate::recorder::status::FinishPayload;
use crate::recorder::wav::{SampleFormat, HEADER_LEN};
use std::path::PathBuf;

/// `(pause, resume)`, as pressed.
pub type Presses = Vec<(u64, u64)>;

/// How a device delivers. Times in nanoseconds.
#[derive(Clone)]
pub struct Stream {
    pub spec: SourceSpec,
    pub chunk_ns: u64,
    /// From the capture of a buffer's last sample to its arrival.
    pub latency_ns: u64,
    /// The latency the device reports for a buffer that is on time; `None` if it says nothing. A
    /// late buffer says how late it is, as on macOS and Windows.
    pub told_ns: Option<u64>,
    /// Arrivals are later than that by up to this much, at random.
    pub jitter_ns: u64,
    /// Every n-th buffer is this much later still.
    pub late: Option<(u64, u64)>,
    /// From the first instant on, nothing is read for the second; then one buffer every third.
    pub backlog: Option<(u64, u64, u64)>,
    /// The device clock, against real time.
    pub drift_ppm: i64,
    /// Everything captured in a block of this length arrives together at its end.
    pub block_ns: Option<u64>,
    pub starts_ns: u64,
    /// `[from, to)`: nothing is delivered (a loopback with nothing playing).
    pub quiet: Vec<(u64, u64)>,
}

pub fn stream(role: Role, rate: u32, channels: u16) -> Stream {
    let name = role.label();
    Stream {
        spec: spec(role, name, rate, channels, SampleFormat::F32),
        chunk_ns: 10 * MS,
        latency_ns: 5 * MS,
        told_ns: Some(15 * MS),
        jitter_ns: MS,
        late: None,
        backlog: None,
        drift_ppm: 0,
        block_ns: None,
        starts_ns: 0,
        quiet: Vec::new(),
    }
}

/// A buffer on its way: when it arrives, whose it is, and its samples.
pub struct Delivery {
    pub at_ns: u64,
    pub source: usize,
    pub told_ns: Option<u64>,
    pub data: Vec<u8>,
}

/// The instant of capture as a sample: never silent, and exact to 0.1 ms over ten minutes.
pub fn stamp(captured_ns: u64) -> f32 {
    1.0 + captured_ns as f32 / SEC as f32
}

pub fn deliveries(source: usize, stream: &Stream, end_ns: u64, rng: &mut Rng) -> Vec<Delivery> {
    let format = stream.spec.format;
    let frames = format.frames_in(stream.chunk_ns);
    let real = |position: u64| {
        let nominal = format.ns_of(position) as i128;
        stream.starts_ns + (nominal + nominal * i128::from(stream.drift_ppm) / 1_000_000) as u64
    };
    let mut out: Vec<Delivery> = Vec::new();
    for index in 0.. {
        let (from, to) = (real(index * frames), real((index + 1) * frames));
        if from > end_ns {
            break;
        }
        if stream.quiet.iter().any(|(start, stop)| from >= *start && from < *stop) {
            continue;
        }
        let complete = stream.block_ns.map_or(to, |block| to.div_ceil(block) * block);
        let late_ns = stream
            .late
            .filter(|(every, _)| index % every == every - 1)
            .map_or(0, |(_, by)| by);
        let at_ns = complete + stream.latency_ns + late_ns + rng.below(stream.jitter_ns.max(1));
        let at_ns = out.last().map_or(at_ns, |last| at_ns.max(last.at_ns));
        let at_ns = match (stream.backlog, out.last()) {
            (Some((from, stall, read)), Some(last)) if at_ns >= from => at_ns.max(from + stall).max(last.at_ns + read),
            _ => at_ns,
        };
        let data = (0..frames)
            .flat_map(|frame| {
                stamp(real(index * frames + frame))
                    .to_le_bytes()
                    .repeat(usize::from(format.channels))
            })
            .collect();
        out.push(Delivery {
            at_ns,
            source,
            told_ns: stream.told_ns.map(|told| match stream.block_ns {
                None => told + at_ns - complete - stream.latency_ns,
                Some(_) => told,
            }),
            data,
        });
    }
    out
}

pub struct Take {
    pub world: World,
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub presses: Presses,
    pub end_ns: u64,
    pub finish: FinishPayload,
}

pub fn deliver(writer: &mut SessionWriter, delivery: &Delivery, stop_ns: Option<u64>) {
    let chunk = Chunk {
        at_ns: delivery.at_ns,
        latency_ns: delivery.told_ns,
        data: &delivery.data,
        peak: 0.5,
    };
    match stop_ns {
        Some(stop_ns) => writer.push_chunk_after_stop(delivery.source, stop_ns, chunk),
        None => writer.push_chunk(delivery.source, chunk),
    };
}

/// Record the streams as the writer thread does, pressing Pause and Resume on the way. A last
/// resume after `end_ns` is never pressed: then Stop comes while paused.
pub fn take(streams: &[Stream], presses: &Presses, end_ns: u64, seed: u64) -> Take {
    let world = World::new();
    let mut rng = Rng::new(seed);
    let specs: Vec<SourceSpec> = streams.iter().map(|stream| stream.spec.clone()).collect();
    let mut queue: Vec<Delivery> = streams
        .iter()
        .enumerate()
        .flat_map(|(source, stream)| deliveries(source, stream, end_ns + 3 * SEC, &mut rng))
        .collect();
    queue.sort_by_key(|delivery| (delivery.at_ns, delivery.source));
    let mut queue = queue.into_iter().peekable();
    let mut pressed: Vec<(u64, bool)> = presses.iter().flat_map(|(from, to)| [(*from, true), (*to, false)]).collect();
    pressed.retain(|(at, _)| *at < end_ns);
    let mut pressed = pressed.into_iter().peekable();

    world.engine.reserve().unwrap();
    let (info, mut writer) = world.engine.begin(None, false, &specs).unwrap();
    for tick in (1..).map(|n| n * 50 * MS).take_while(|tick| *tick <= end_ns) {
        // Presses and buffers in the order they really happen; the writer runs behind both.
        while let Some((at, paused)) = pressed.next_if(|(at, _)| *at <= tick) {
            while let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= at) {
                deliver(&mut writer, &delivery, None);
            }
            world.clock.set(at);
            world.engine.set_paused(paused);
        }
        while let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= tick) {
            deliver(&mut writer, &delivery, None);
        }
        world.clock.set(tick);
        writer.tick(tick);
    }
    while let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= end_ns) {
        deliver(&mut writer, &delivery, None);
    }
    world.clock.set(end_ns);
    assert!(world.engine.request_stop());
    while writer.awaits_tail(end_ns) {
        if let Some(delivery) = queue.peek() {
            writer.settle(delivery.at_ns);
        }
        if !writer.awaits_tail(end_ns) {
            break;
        }
        let Some(delivery) = queue.next_if(|delivery| delivery.at_ns <= end_ns + 2500 * MS) else {
            break;
        };
        deliver(&mut writer, &delivery, Some(end_ns));
    }
    world.engine.finish_live(writer, end_ns);
    let dir = root().join(&info.id);
    let events = world.log.take();
    Take {
        manifest: Manifest::load(&world.fs, &dir).unwrap(),
        finish: finishes(&events).first().map(|payload| (*payload).clone()).unwrap(),
        dir,
        world,
        presses: presses.clone(),
        end_ns,
    }
}

/// What a file is allowed to be off by. In milliseconds.
pub struct Tolerance {
    /// From one end of the recording to the other, against the recording clock.
    pub place: f64,
    /// Captured during a pause and recorded all the same, or captured outside and missing.
    pub edge: f64,
}

/// The recording clock in milliseconds, by plain reading of the presses.
pub struct Plain {
    /// What is cut, merged and in order: from, to, and how much was cut before.
    pub cuts: Vec<(f64, f64, f64)>,
}

impl Plain {
    pub fn new(presses: &Presses) -> Self {
        let guard = RESUME_GUARD_NS as f64 / 1e6;
        let mut cuts: Vec<(f64, f64, f64)> = Vec::new();
        for (from, to) in presses {
            let (from, to) = (*from as f64 / 1e6, *to as f64 / 1e6 + guard);
            match cuts.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                last => {
                    let before = last.map_or(0.0, |last| last.2 + last.1 - last.0);
                    cuts.push((from, to, before));
                }
            }
        }
        Self { cuts }
    }

    pub fn recorded(&self, at_ms: f64) -> f64 {
        match self.cuts.partition_point(|cut| cut.0 <= at_ms).checked_sub(1) {
            None => at_ms,
            Some(index) => {
                let (from, to, before) = self.cuts[index];
                at_ms - before - (at_ms.min(to) - from)
            }
        }
    }

    /// Whether a place in the file is inside `reach` of a join.
    pub fn near_seam(&self, place_ms: f64, reach: std::ops::Range<f64>) -> bool {
        let seam = |cut: &(f64, f64, f64)| cut.0 - cut.2;
        let passed = self.cuts.partition_point(|cut| seam(cut) + reach.start <= place_ms);
        passed > 0 && place_ms < seam(&self.cuts[passed - 1]) + reach.end
    }
}

impl Take {
    /// First channel of every frame of a source, over all its segments.
    pub fn samples(&self, source: usize) -> Vec<f32> {
        let source = &self.manifest.sources[source];
        let frame = source.format().bytes_per_frame() as usize;
        source
            .segments
            .iter()
            .flat_map(|name| {
                let bytes = self.world.fs.bytes(&self.dir.join(name));
                let data = &bytes[HEADER_LEN as usize..];
                data.chunks_exact(frame)
                    .map(|frame| f32::from_le_bytes(frame[..4].try_into().unwrap()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Check every frame of every source.
    pub fn check(&self, tolerance: &Tolerance) {
        let plain = Plain::new(&self.presses);
        for (index, source) in self.manifest.sources.iter().enumerate() {
            let label = source.prefix.as_str();
            let rate = f64::from(source.sample_rate);
            let offset_ms = source.first_sample_offset_ms.unwrap_or(0) as f64;
            let samples = self.samples(index);
            let seam_ms = 8.0;
            let mut smoothed = 0;
            let mut last_captured = 0.0f64;
            for (position, sample) in samples.iter().enumerate() {
                let place_ms = offset_ms + position as f64 * 1000.0 / rate;
                if *sample == 0.0 {
                    continue; // Silence the writer put in for a source that delivered nothing.
                }
                // The first milliseconds after a pause are blended, so they tell no time.
                if plain.near_seam(place_ms, -tolerance.place..seam_ms + tolerance.place) {
                    smoothed += 1;
                    continue;
                }
                let captured_ms = (f64::from(*sample) - 1.0) * 1000.0;
                assert!(captured_ms + 0.2 >= last_captured, "{label}: in order at {place_ms}");
                last_captured = captured_ms;
                let began = |press: &(u64, u64)| press.0 as f64 / 1e6 + tolerance.edge < captured_ms;
                if let Some(index) = self.presses.partition_point(began).checked_sub(1) {
                    let (from, to) = (self.presses[index].0 as f64 / 1e6, self.presses[index].1 as f64 / 1e6);
                    assert!(
                        captured_ms >= to - tolerance.edge,
                        "{label}: captured at {captured_ms} ms, in the pause from {from} to {to}"
                    );
                }
                let should_ms = plain.recorded(captured_ms);
                assert!(
                    (should_ms - place_ms).abs() <= tolerance.place,
                    "{label}: captured at {captured_ms} ms, belongs at {should_ms}, is at {place_ms}"
                );
            }
            assert!(
                samples.is_empty() || smoothed < samples.len() || self.presses.len() > 20,
                "{label}"
            );
            // Nothing is missing at the end either. Stop does not wait for less than 50 ms of a
            // buffering server (`SourceWriter::tail_owed`).
            let tail_ms = if source.gap_fill { 20.0 } else { 50.0 };
            let end_ms = offset_ms + samples.len() as f64 * 1000.0 / rate;
            let should_ms = plain.recorded(self.end_ns as f64 / 1e6);
            assert!(
                (end_ms - should_ms).abs() <= tolerance.place + tail_ms,
                "{label}: ends at {end_ms}, should end at {should_ms}"
            );
        }
    }
}

pub fn random_presses(rng: &mut Rng, count: u64, longest_ms: u64, apart_ms: u64) -> Presses {
    let mut at = 500 * MS + rng.below(SEC);
    (0..count)
        .map(|_| {
            let from = at;
            let to = from + 1 + rng.below(longest_ms * MS);
            at = to + 61 * MS + rng.below(apart_ms * MS);
            (from, to)
        })
        .collect()
}

impl Take {
    /// Nothing captured during a pause is in the file, `edge_ms` at its start aside. Says nothing
    /// about where things are: for streams that lose audio of their own.
    pub fn leaks_nothing(&self, source: usize, edge_ms: f64) {
        let frame = 1.0 / f64::from(self.manifest.sources[source].sample_rate);
        for pair in self.samples(source).windows(2) {
            // Silence and blended samples tell no time.
            if pair[0] == 0.0 || (f64::from(pair[1] - pair[0]) - frame).abs() > 1e-5 {
                continue;
            }
            let captured_ms = (f64::from(pair[0]) - 1.0) * 1000.0;
            for (from, to) in &self.presses {
                let (from, to) = (*from as f64 / 1e6, *to as f64 / 1e6);
                assert!(
                    captured_ms <= from + edge_ms || captured_ms >= to,
                    "captured at {captured_ms} ms, in the pause from {from} to {to}"
                );
            }
        }
    }

    /// How much of what was captured in `[from_ms, to_ms)` is in the file, in ms.
    pub fn holds_ms(&self, source: usize, from_ms: f64, to_ms: f64) -> f64 {
        let samples = self.samples(source);
        let inside = |sample: &&f32| (from_ms..to_ms).contains(&((f64::from(**sample) - 1.0) * 1000.0));
        samples.iter().filter(inside).count() as f64 * 1000.0 / f64::from(self.manifest.sources[source].sample_rate)
    }
}
