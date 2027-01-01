//! A recording in which pause is never pressed is, byte for byte, what it was before pause
//! existed. The hashes were taken on the recorder as it was at 50f9b30d, the commit before, by
//! running this very file there. They cover every file of the session: segments, manifest, mix.

use super::support::*;
use crate::recorder::engine::SourceSpec;
use crate::recorder::manifest::Role;
use crate::recorder::wav::SampleFormat;
use crate::recorder::writer::WriterConfig;
use sha2::{Digest, Sha256};

/// Deliveries `(at_ns, source, frames)` in time order.
type Deliveries = Vec<(u64, usize, u64)>;

/// Random samples, silence-free, so that a shifted or changed byte shows.
fn noise(rng: &mut Rng, spec: &SourceSpec, frames: u64) -> Vec<u8> {
    let samples = frames * u64::from(spec.format.channels);
    match spec.format.sample_format {
        SampleFormat::I16 => (0..samples)
            .flat_map(|_| ((rng.below(20_000) as i16) - 10_000).to_le_bytes())
            .collect(),
        SampleFormat::F32 => (0..samples)
            .flat_map(|_| ((rng.below(20_000) as f32) / 20_000.0 - 0.5).to_le_bytes())
            .collect(),
    }
}

fn run(specs: &[SourceSpec], mut deliveries: Deliveries, end_ns: u64, tail_ns: u64) -> String {
    deliveries.sort();
    let cfg = WriterConfig {
        segment_max_bytes: 700_000,
        ..WriterConfig::default()
    };
    let world = World::configured(MemFs::new(), cfg);
    let mut rng = Rng::new(99);
    world.engine.reserve().unwrap();
    let (_, mut writer) = world.engine.begin(Some("Golden".into()), false, specs).unwrap();
    let mut queue = deliveries.into_iter().peekable();
    let mut tick = 50 * MS;
    while tick <= end_ns {
        while let Some((at_ns, source, frames)) = queue.next_if(|(at_ns, _, _)| *at_ns <= tick) {
            writer.push(source, at_ns, &noise(&mut rng, &specs[source], frames), 0.3);
        }
        world.clock.set(tick);
        writer.tick(tick);
        tick += 50 * MS;
    }
    world.engine.request_stop();
    for (at_ns, source, frames) in queue.take_while(|(at_ns, _, _)| *at_ns <= end_ns + tail_ns) {
        writer.push_after_stop(source, end_ns, at_ns, &noise(&mut rng, &specs[source], frames), 0.3);
    }
    world.engine.finish_live(writer, end_ns + tail_ns);
    let mut hash = Sha256::new();
    for path in world.fs.paths() {
        // The same name on every system.
        hash.update(path.to_string_lossy().replace('\\', "/").as_bytes());
        hash.update(world.fs.bytes(&path));
    }
    format!("{:x}", hash.finalize())[..16].to_string()
}

fn steady(source: usize, rate: u64, chunk_ms: u64, from_ns: u64, to_ns: u64) -> Deliveries {
    let count = (to_ns - from_ns) / (chunk_ms * MS);
    (1..=count)
        .map(|n| (from_ns + n * chunk_ms * MS, source, rate * chunk_ms / 1000))
        .collect()
}

#[test]
fn without_a_pause_every_byte_is_what_it_was() {
    let small = spec(Role::Mic, "Mic", 16_000, 1, SampleFormat::I16);
    let wide = spec(Role::System, "Speakers", 44_100, 2, SampleFormat::F32);
    let served = SourceSpec {
        fill_gaps: false,
        ..wide.clone()
    };
    let end = 12 * SEC;
    let mut found = Vec::new();

    let mut both = steady(0, 16_000, 10, 0, end);
    both.extend(steady(1, 44_100, 10, 30 * MS, end));
    found.push(("steady", run(&[small.clone(), wide.clone()], both, end, 0)));
    found.push((
        "only microphone",
        run(std::slice::from_ref(&small), steady(0, 16_000, 10, 0, end), end, 0),
    ));
    found.push((
        "only system",
        run(std::slice::from_ref(&wide), steady(0, 44_100, 10, 0, end), end, 0),
    ));

    // A loopback that goes silent, a dropout, and last buffers that arrive after Stop.
    let mut gaps = steady(0, 16_000, 10, 0, 5 * SEC);
    gaps.extend(steady(0, 16_000, 10, 5900 * MS, end + 40 * MS));
    gaps.extend(steady(1, 44_100, 10, 0, 2 * SEC));
    gaps.extend(steady(1, 44_100, 10, 9 * SEC, end + 40 * MS));
    found.push(("gaps", run(&[small.clone(), wide], gaps, end, 40 * MS)));

    // Callbacks that come late and in bunches, with a stall whose backlog arrives at once.
    let mut rng = Rng::new(5);
    let mut bunches = Vec::new();
    let mut at = 0;
    while at < end {
        let late = if rng.chance(3) { 90 } else { 1 + rng.below(12) };
        at += late * 10 * MS;
        bunches.extend((0..late).map(|n| (at + n * 1000, 0, 160)));
    }
    found.push(("late", run(std::slice::from_ref(&small), bunches, end, 0)));

    // A sound server that hands over two seconds at a time, stopped in the middle of a block.
    let mut blocks = steady(0, 16_000, 10, 0, 11 * SEC);
    blocks.extend((1..=6u64).flat_map(|block| (0..8).map(move |part| (block * 2 * SEC + part * 1000, 1, 11_025))));
    found.push(("server", run(&[small, served], blocks, 11 * SEC, 1500 * MS)));

    let expected = [
        ("steady", "560414658e1d0afb"),
        ("only microphone", "241790106daab9ce"),
        ("only system", "a9dabc0e0d7dc4b6"),
        ("gaps", "540f59fbdae5468b"),
        ("late", "2cde0d8ce0672a58"),
        ("server", "66fd42db176dd372"),
    ];
    let found: Vec<(&str, &str)> = found.iter().map(|(name, hash)| (*name, hash.as_str())).collect();
    assert_eq!(found, expected);
}
