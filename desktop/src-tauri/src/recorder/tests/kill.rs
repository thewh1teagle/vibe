//! A real process, really killed. The test binary starts itself as a child that records
//! synthetic audio through the real writer onto the real filesystem, kills it (SIGKILL /
//! TerminateProcess) at a random moment, and then runs the real recovery on what it left.
//! Repeated dozens of times; every time the WAV files must parse and hold, sample for sample,
//! at least everything the child had reported as written.

use super::support::{EventLog, FakeClock, FakeMixer, Rng, MS};
use crate::recorder::engine::{Engine, SourceSpec};
use crate::recorder::io::RealFs;
use crate::recorder::manifest::{Manifest, Role};
use crate::recorder::status::Event;
use crate::recorder::wav::{SampleFormat, WavFormat};
use crate::recorder::writer::WriterConfig;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const DIR_ENV: &str = "VIBE_RECORDER_KILL_TEST_DIR";
const CHILD_TEST: &str = "recorder::tests::kill::child_records_until_killed";
const CHUNK_FRAMES: u64 = 160;
const RUNS: u64 = 64;

fn source() -> SourceSpec {
    SourceSpec {
        role: Role::Mic,
        device_name: "Synthetic".into(),
        device_id: "test:synthetic".into(),
        format: WavFormat {
            sample_rate: 16_000,
            channels: 1,
            sample_format: SampleFormat::I16,
        },
        fill_gaps: true,
    }
}

/// The sample at position `index` of the stream: a counter, so a lost, repeated or shifted
/// sample shows.
fn sample(index: u64) -> i16 {
    (index % 30_011) as i16 - 15_000
}

fn engine(root: &Path, clock: Arc<FakeClock>, log: Arc<EventLog>) -> Engine {
    let fs = Arc::new(RealFs);
    let mut engine = Engine::new(
        fs.clone(),
        clock,
        Arc::new(FakeMixer::new(fs)),
        log,
        root.to_path_buf(),
        "kill-test".into(),
    );
    // Small segments and frequent flushes: the kill lands in a roll or a header patch often.
    engine.cfg = WriterConfig {
        segment_max_bytes: 256 * 1024,
        header_every_ns: 300 * MS,
        sync_every_ns: 2000 * MS,
        ..WriterConfig::default()
    };
    engine
}

/// The child. Does nothing in a normal test run; with the directory set it records until it is
/// killed, printing the number of chunks written after each one.
#[test]
#[ignore = "run by the_recording_survives_a_real_kill as a child process"]
fn child_records_until_killed() {
    let Some(root) = std::env::var_os(DIR_ENV).map(PathBuf::from) else {
        return;
    };
    let clock = Arc::new(FakeClock::new());
    let engine = engine(&root, clock.clone(), Arc::new(EventLog::default()));
    engine.reserve().unwrap();
    let (_, mut writer) = engine.begin(Some("Killed".into()), false, &[source()]).unwrap();
    let mut out = std::io::stdout().lock();
    let mut position = 0u64;
    let mut chunk = 0u64;
    // Until killed. If the parent goes away instead, the write to its pipe fails and ends this.
    loop {
        chunk += 1;
        let now = clock.advance(10 * MS);
        let data: Vec<u8> = (0..CHUNK_FRAMES).flat_map(|i| sample(position + i).to_le_bytes()).collect();
        position += CHUNK_FRAMES;
        writer.push(0, now, &data, 0.5);
        if chunk.is_multiple_of(5) {
            writer.tick(now);
        }
        // Only after the write returned: the parent may count on every chunk reported here.
        writeln!(out, "chunk {chunk}").unwrap();
        out.flush().unwrap();
    }
}

/// Start the child, let it run for `run_for` after its first chunk, kill it. Returns the number
/// of chunks it reported.
fn record_and_kill(root: &Path, run_for: Duration) -> u64 {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
        .env(DIR_ENV, root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let parse = |line: &str| line.strip_prefix("chunk ").and_then(|count| count.parse::<u64>().ok());
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = loop {
        let line = lines.next().expect("the child ended before writing a chunk").unwrap();
        if let Some(count) = parse(&line) {
            break count;
        }
    };
    // Keep reading while it runs: a full pipe would park the child in `write`, and the kill
    // would never land in the middle of a file operation.
    let reader = std::thread::spawn(move || {
        // The kill can cut the last line short ("chunk 12" of "chunk 123"), which only
        // under-reports: the claim checked afterwards stays true.
        lines.map_while(Result::ok).filter_map(|line| parse(&line)).max()
    });
    std::thread::sleep(run_for);
    child.kill().unwrap();
    child.wait().unwrap();
    reader.join().unwrap().unwrap_or(first).max(first)
}

fn recover_and_check(root: &Path, reported: u64, label: &str) {
    let log = Arc::new(EventLog::default());
    let engine = engine(root, Arc::new(FakeClock::new()), log.clone());
    let found = engine.interrupted();
    assert_eq!(found.len(), 1, "{label}: one interrupted recording");
    let id = found[0].session_id.clone();
    let expected_frames = reported * CHUNK_FRAMES;
    assert!(
        found[0].duration_ms >= expected_frames / 16,
        "{label}: listed {} ms",
        found[0].duration_ms
    );

    engine.recover(&id).unwrap();
    let events = log.take();
    let finished: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Finish(payload) => Some(payload),
            _ => None,
        })
        .collect();
    assert_eq!(finished.len(), 1, "{label}: {events:?}");
    assert!(finished[0].recovered);
    assert!(
        finished[0].duration_ms >= expected_frames / 16,
        "{label}: mixed {} ms",
        finished[0].duration_ms
    );

    let dir = root.join(&id);
    let manifest = Manifest::load(&RealFs, &dir).unwrap();
    let mut position = 0u64;
    for name in &manifest.sources[0].segments {
        let mut reader = hound::WavReader::open(dir.join(name)).unwrap_or_else(|error| panic!("{label}: {name}: {error}"));
        assert_eq!(reader.spec().sample_rate, 16_000);
        for value in reader.samples::<i16>() {
            let value = value.unwrap_or_else(|error| panic!("{label}: {name}: {error}"));
            assert_eq!(value, sample(position), "{label}: sample {position} in {name}");
            position += 1;
        }
    }
    assert!(
        position >= expected_frames,
        "{label}: {position} frames recovered, the child reported {expected_frames}"
    );
    hound::WavReader::open(&finished[0].path).unwrap_or_else(|error| panic!("{label}: mixed: {error}"));
    engine.complete(&id).unwrap();
    assert!(!dir.exists());
}

#[test]
fn the_recording_survives_a_real_kill() {
    let base = std::env::temp_dir().join(format!("vibe-recorder-kill-{}", crate::ffmpeg::random_string(12)));
    std::fs::create_dir_all(&base).unwrap();
    let workers: Vec<_> = (0..8u64)
        .map(|worker| {
            let base = base.clone();
            std::thread::spawn(move || {
                let mut rng = Rng::new(worker + 1);
                let mut total = 0u64;
                for run in 0..RUNS / 8 {
                    let root = base.join(format!("{worker}-{run}"));
                    // From "barely started" to "several segments in".
                    let run_for = Duration::from_micros(rng.below(120_000));
                    let reported = record_and_kill(&root, run_for);
                    recover_and_check(
                        &root,
                        reported,
                        &format!("worker {worker} run {run} ({run_for:?}, {reported} chunks)"),
                    );
                    total += reported;
                }
                total
            })
        })
        .collect();
    let chunks: u64 = workers.into_iter().map(|worker| worker.join().unwrap()).sum();
    std::fs::remove_dir_all(&base).ok();
    // The kills really landed mid-recording, on files of meaningful size.
    assert!(chunks > RUNS * 20, "only {chunks} chunks over {RUNS} runs");
}
