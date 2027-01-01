use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

use crate::ffmpeg_path::find_ffmpeg;

#[derive(Debug, Clone, Copy, Default)]
pub struct ReadOptions {
    pub enhance_audio: bool,
    pub verbose: bool,
}

/// ffmpeg was not found, or was found and could not be started. Not a problem with the
/// audio, so callers report it as such instead of "invalid audio file".
#[derive(Debug, thiserror::Error)]
pub enum FfmpegError {
    #[error("ffmpeg not found (looked in VIBE_SERVER_FFMPEG_PATH, next to vibe-server and on PATH)")]
    NotFound,
    #[error("ffmpeg could not be run ({path}): {source}")]
    Spawn { path: PathBuf, source: std::io::Error },
}

/// The decoded audio does not fit in memory. Not a problem with the file, and the only
/// place to find out: a `Vec` that grows past what there is ends the whole process.
#[derive(Debug, thiserror::Error)]
#[error("not enough memory for {} minutes of audio ({} MB)", samples / 16_000 / 60, samples * 4 / 1_000_000)]
pub struct OutOfMemory {
    pub samples: usize,
}

/// The caller's cancel signal fired while ffmpeg was running; ffmpeg was killed.
#[derive(Debug, thiserror::Error)]
#[error("audio conversion cancelled")]
pub struct Cancelled;

/// Decode the file at `path` to 16 kHz mono f32 samples. A WAV already in that format is
/// read directly; anything else goes through ffmpeg, which reads `path` itself and hands the
/// samples back through a pipe, so the original is never loaded into memory and nothing is
/// written to disk.
pub fn read_file_with_options(path: impl AsRef<Path>, options: ReadOptions) -> anyhow::Result<Vec<f32>> {
    read_file_cancellable(path, options, &|| false)
}

/// [`read_file_with_options`], giving up with [`Cancelled`] once `cancel` returns true: an
/// hour-long video takes ffmpeg a while, and a request nobody waits for any more must not
/// keep the model locked until it is through.
pub fn read_file_cancellable(
    path: impl AsRef<Path>,
    options: ReadOptions,
    cancel: &dyn Fn() -> bool,
) -> anyhow::Result<Vec<f32>> {
    let path = path.as_ref();
    if !options.enhance_audio {
        // Buffered: the WAV reader pulls one sample at a time, and on a bare file that is a
        // system call per sample, tens of millions of them for an hour of audio.
        let mut file = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
        match try_read_native_wav(&mut file) {
            Ok(samples) => return Ok(samples),
            Err(err) if err.is::<OutOfMemory>() => return Err(err),
            Err(_) => {}
        }
    }

    convert_with(&find_ffmpeg()?, path, options, cancel)
}

/// Which of the container's audio streams the conversion reads.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tracks {
    /// ffmpeg's own choice: the command a file with one audio track always took.
    Default,
    /// These streams (ordinals among the audio streams) mixed into one.
    Mix(Vec<usize>),
    /// This one stream.
    Only(usize),
}

/// ffmpeg's default stream selection keeps one audio track, the one with the most
/// channels. A recording with a track per source (OBS, Discord) would lose every other
/// speaker, and the model, hearing silence where someone talks, loops on a line it heard
/// before: so several tracks are mixed. Only the ones ffmpeg can decode, though: an iPhone
/// video carries a spatial-audio (APAC) track next to the AAC one, and naming it in the
/// mix, or letting the default selection land on it, fails the whole conversion.
fn select_tracks(decodable: &[usize], total: usize) -> Tracks {
    match decodable {
        [] => Tracks::Default,
        [only] if total > 1 => Tracks::Only(*only),
        [_] => Tracks::Default,
        several => Tracks::Mix(several.to_vec()),
    }
}

fn conversion_args(input_path: &Path, options: ReadOptions, tracks: &Tracks) -> Vec<String> {
    // No banner, and warnings only on request: what ffmpeg prints is the error message when
    // the conversion fails, and the version and build flags used to be all of it.
    let mut args = vec!["-hide_banner".to_string()];
    if !options.verbose {
        args.extend(["-loglevel".to_string(), "error".to_string()]);
    }
    args.extend(["-i".to_string(), input_path.to_string_lossy().into_owned()]);

    let enhance = "silenceremove=stop_periods=-1:stop_duration=0.7:stop_threshold=-45dB";
    match tracks {
        Tracks::Mix(ordinals) => {
            let inputs: String = ordinals.iter().map(|i| format!("[0:a:{i}]")).collect();
            // normalize=0: one source per track means one voice at a time, and the
            // default would divide the loudness by the track count. duration=longest:
            // a track that ends early must not cut the mix short.
            let mut graph = format!("{inputs}amix=inputs={}:duration=longest:normalize=0[mix]", ordinals.len());
            let mut mapped = "[mix]";
            if options.enhance_audio {
                graph.push_str(&format!(";[mix]{enhance}[out]"));
                mapped = "[out]";
            }
            args.extend(["-filter_complex".to_string(), graph, "-map".to_string(), mapped.to_string()]);
        }
        Tracks::Only(ordinal) => {
            args.extend(["-map".to_string(), format!("0:a:{ordinal}")]);
            if options.enhance_audio {
                args.extend(["-af".to_string(), enhance.to_string()]);
            }
        }
        Tracks::Default => {
            if options.enhance_audio {
                args.extend(["-af".to_string(), enhance.to_string()]);
            }
        }
    }
    // Headerless samples: nothing to seek back to and fill in, as a pipe cannot.
    let output = ["-ar", "16000", "-ac", "1", "-acodec", "pcm_s16le", "-f", "s16le", "pipe:1"];
    args.extend(output.map(String::from));
    args
}

fn convert_with(ffmpeg: &Path, input_path: &Path, options: ReadOptions, cancel: &dyn Fn() -> bool) -> anyhow::Result<Vec<f32>> {
    let listing = list_streams(ffmpeg, input_path);
    let (decodable, total) = parse_audio_tracks(&listing);
    let expected = expected_samples(&listing);
    let tracks = select_tracks(&decodable, total);
    if options.verbose && tracks != Tracks::Default {
        eprintln!("audio tracks: {total} found, reading {tracks:?}");
    }

    let mut run = run_ffmpeg(ffmpeg, &conversion_args(input_path, options, &tracks), expected, cancel)?;
    if !run.success {
        if let Tracks::Mix(ordinals) = &tracks {
            // A track the probe took for decodable can still fail in the filter graph.
            // One track is better than no transcript.
            tracing::warn!(
                "mixing {} audio tracks failed, converting track {} alone: {}",
                ordinals.len(),
                ordinals[0],
                stderr_tail(&run.stderr, MAX_STDERR_CHARS)
            );
            let only = Tracks::Only(ordinals[0]);
            // Freed before the second attempt fills its own.
            drop(run);
            run = run_ffmpeg(ffmpeg, &conversion_args(input_path, options, &only), expected, cancel)?;
        }
    }
    if !run.success {
        anyhow::bail!("ffmpeg WAV conversion failed: {}", stderr_tail(&run.stderr, MAX_STDERR_CHARS));
    }
    if options.verbose && !run.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&run.stderr));
    }
    if run.samples.is_empty() {
        anyhow::bail!("audio file contains no samples");
    }
    Ok(run.samples)
}

struct FfmpegRun {
    success: bool,
    stderr: Vec<u8>,
    samples: Vec<f32>,
}

/// Run ffmpeg to its end and collect the samples it prints, or kill it once `cancel` says
/// so. `expected` is how many samples to make room for.
fn run_ffmpeg(ffmpeg: &Path, args: &[String], expected: usize, cancel: &dyn Fn() -> bool) -> anyhow::Result<FfmpegRun> {
    let mut child = Command::new(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| FfmpegError::Spawn {
            path: ffmpeg.to_path_buf(),
            source,
        })?;
    // Each pipe is drained on its own thread: ffmpeg waits on a full one, and this thread
    // watches for the cancel. A reader that gives up closes its pipe, which ends ffmpeg.
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let stdout = std::thread::spawn(move || stdout.map_or_else(|| Ok(Vec::new()), |pipe| read_samples(pipe, expected)));
    let stderr = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut text);
        }
        text
    });

    let mut pause = Duration::from_millis(2);
    let status: anyhow::Result<ExitStatus> = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if cancel() => break Err(Cancelled.into()),
            Ok(None) => {}
            Err(error) => break Err(error.into()),
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    if status.is_err() {
        // Not left running and unreaped behind the error.
        let _ = child.kill();
        let _ = child.wait();
    }
    let samples = stdout.join();
    let stderr = stderr.join().unwrap_or_default();
    Ok(FfmpegRun {
        success: status?.success(),
        stderr,
        samples: samples.map_err(|_| anyhow::anyhow!("reading the converted audio failed"))??,
    })
}

/// Collect 16-bit little-endian samples until the pipe closes. Room for `expected` of them
/// is made at once; only when there are more does the buffer grow, by a quarter at a time
/// rather than doubling, because the old one stays beside the new while it is copied.
fn read_samples(mut pipe: impl Read, expected: usize) -> Result<Vec<f32>, OutOfMemory> {
    let mut samples: Vec<f32> = Vec::new();
    // `expected` is the container's word and can be wrong: no reason to fail on its own.
    let _ = samples.try_reserve_exact(expected);
    let mut buffer = vec![0u8; 64 << 10];
    let mut filled = 0;
    loop {
        match pipe.read(&mut buffer[filled..]) {
            Ok(0) => return Ok(samples),
            Ok(count) => filled += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            // ffmpeg's exit status tells whether anything is missing.
            Err(_) => return Ok(samples),
        }
        let whole = filled / 2;
        if samples.capacity() - samples.len() < whole {
            let more = (samples.len() / 4).max(1 << 20);
            samples.try_reserve_exact(more).map_err(|_| OutOfMemory {
                samples: samples.len() + more,
            })?;
        }
        let pairs = buffer[..whole * 2].chunks_exact(2);
        samples.extend(pairs.map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0));
        // A read can end between the two bytes of a sample.
        buffer.copy_within(whole * 2..filled, 0);
        filled -= whole * 2;
    }
}

/// How much of ffmpeg's output a failed conversion quotes.
const MAX_STDERR_CHARS: usize = 500;

/// The end of what ffmpeg printed: the reason it failed is on its last lines, after
/// anything it said about the input. Cut on a character, never inside one.
fn stderr_tail(stderr: &[u8], max_chars: usize) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let tail: String = text.chars().skip(count - max_chars).collect();
    format!("...{tail}")
}

/// What ffmpeg says about the input. `ffmpeg -i` without an output exits non-zero but lists
/// every stream, and the duration, on stderr; when that goes wrong nothing is known, and the
/// conversion takes the command that always worked.
fn list_streams(ffmpeg: &Path, input: &Path) -> String {
    match Command::new(ffmpeg).args(["-hide_banner", "-i"]).arg(input).output() {
        Ok(output) => String::from_utf8_lossy(&output.stderr).into_owned(),
        Err(_) => String::new(),
    }
}

/// How many samples the listed `Duration: 01:36:48.05` makes, with a second to spare; 0 when
/// it is unknown (`N/A`), or longer than any real recording, which a damaged file can claim.
fn expected_samples(listing: &str) -> usize {
    let seconds = || {
        let duration = listing.split_once("Duration: ")?.1.split(',').next()?;
        let mut seconds = 0.0;
        for part in duration.trim().split(':') {
            seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
        }
        Some(seconds)
    };
    match seconds() {
        Some(seconds) if (0.0..=48.0 * 3600.0).contains(&seconds) => ((seconds + 1.0) * 16_000.0) as usize,
        _ => 0,
    }
}

/// The container's audio streams ffmpeg can decode, as ordinals among the audio streams
/// (`0:a:N`), and how many audio streams there are in all.
/// A stream ffmpeg has no decoder for is listed as `Audio: none (apac / 0x63617061), ...`.
fn parse_audio_tracks(listing: &str) -> (Vec<usize>, usize) {
    let audio = listing
        .lines()
        .filter(|line| line.trim_start().starts_with("Stream #") && line.contains("Audio:"));
    let mut decodable = Vec::new();
    let mut total = 0;
    for line in audio {
        if !line.contains("Audio: none") {
            decodable.push(total);
        }
        total += 1;
    }
    (decodable, total)
}

fn try_read_native_wav<R: Read + Seek>(reader: &mut R) -> anyhow::Result<Vec<f32>> {
    let file_size = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut wav = hound::WavReader::new(reader)?;
    let spec = wav.spec();
    if spec.sample_rate != 16_000
        || spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        anyhow::bail!("not a native 16kHz mono 16-bit PCM WAV");
    }

    // Reserved once: a buffer that grows doubles, and for a moment needs the old one beside
    // the new. The header can claim more than the file holds (a recording cut short), never
    // usefully.
    let count = (wav.duration() as usize).min((file_size / 2) as usize);
    let mut samples = Vec::new();
    samples.try_reserve_exact(count).map_err(|_| OutOfMemory { samples: count })?;
    for sample in wav.samples::<i16>().take(count) {
        samples.push(sample? as f32 / 32768.0);
    }
    if samples.is_empty() {
        anyhow::bail!("audio file contains no samples");
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(name)
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    /// two-tracks.mp4 is multi.wav split in two: track 0 carries the first 24 s and
    /// then silence, track 1 silence and then the rest. ffmpeg's default selection
    /// keeps only track 0, so the last quarter used to come out silent.
    #[test]
    fn every_track_is_heard() {
        if find_ffmpeg().is_err() {
            eprintln!("skipping: ffmpeg not found");
            return;
        }
        let ffmpeg = find_ffmpeg().unwrap();
        assert_eq!(
            parse_audio_tracks(&list_streams(&ffmpeg, &fixture("two-tracks.mp4"))),
            (vec![0, 1], 2)
        );
        assert_eq!(
            parse_audio_tracks(&list_streams(&ffmpeg, &fixture("short.mp4"))),
            (vec![0], 1)
        );
        let mixed = read_file_with_options(fixture("two-tracks.mp4"), ReadOptions::default()).unwrap();
        let whole = read_file_with_options(fixture("multi.wav"), ReadOptions::default()).unwrap();
        let quarter = mixed.len() / 4;
        assert!(rms(&mixed[..quarter]) > 0.01, "first quarter is silent");
        assert!(
            rms(&mixed[mixed.len() - quarter..]) > 0.01,
            "last quarter is silent: the second track was dropped"
        );
        let drift = (mixed.len() as f32 - whole.len() as f32).abs() / whole.len() as f32;
        assert!(drift < 0.02, "mix is {} samples, source {}", mixed.len(), whole.len());
    }

    /// What `ffmpeg -i` prints for an iPhone video: the spatial-audio track has no decoder.
    const IPHONE: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'IMG_0042.MOV':
  Duration: 00:00:12.34, start: 0.000000, bitrate: 9871 kb/s
  Stream #0:0[0x1](und): Video: hevc (Main 10) (hvc1 / 0x31637668), yuv420p10le(tv, bt2020nc/bt2020/arib-std-b67), 1920x1080, 9600 kb/s, 30 fps (default)
  Stream #0:1[0x2](und): Audio: none (apac / 0x63617061), 44100 Hz, stereo, 127 kb/s
  Stream #0:2[0x3](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 127 kb/s (default)
  Stream #0:3[0x4](und): Data: none (mebx / 0x7862656D), 0 kb/s (default)
At least one output file must be specified";

    #[test]
    fn undecodable_audio_streams_are_told_apart() {
        assert_eq!(parse_audio_tracks(IPHONE), (vec![1], 2));
        let apac_last = "  Stream #0:0[0x1](und): Audio: aac (LC) (mp4a / 0x6134706D), 44100 Hz, stereo, fltp, 127 kb/s (default)
  Stream #0:1[0x2](und): Audio: none (apac / 0x63617061), 44100 Hz, stereo, 127 kb/s";
        assert_eq!(parse_audio_tracks(apac_last), (vec![0], 2));
        let three = "  Stream #0:0: Video: h264 (High), yuv420p, 1920x1080, 60 fps
  Stream #0:1(eng): Audio: aac (LC), 48000 Hz, stereo, fltp (default)
  Stream #0:2: Audio: none (apac / 0x63617061), 48000 Hz, stereo
  Stream #0:3(eng): Audio: opus, 48000 Hz, stereo, fltp";
        assert_eq!(parse_audio_tracks(three), (vec![0, 2], 3));
        assert_eq!(
            parse_audio_tracks("  Stream #0:0: Audio: pcm_s16le, 16000 Hz, mono, s16"),
            (vec![0], 1)
        );
        assert_eq!(
            parse_audio_tracks("  Stream #0:0: Audio: none (apac / 0x63617061), 44100 Hz"),
            (vec![], 1)
        );
        assert_eq!(
            parse_audio_tracks("broken.mp4: Invalid data found when processing input"),
            (vec![], 0)
        );
    }

    #[test]
    fn only_decodable_tracks_are_read() {
        // One track, or nothing known: ffmpeg's own selection, as ever.
        assert_eq!(select_tracks(&[0], 1), Tracks::Default);
        assert_eq!(select_tracks(&[], 0), Tracks::Default);
        assert_eq!(select_tracks(&[], 1), Tracks::Default);
        // The iPhone case: the one track that decodes, by name.
        assert_eq!(select_tracks(&[1], 2), Tracks::Only(1));
        assert_eq!(select_tracks(&[0], 2), Tracks::Only(0));
        assert_eq!(select_tracks(&[0, 1], 2), Tracks::Mix(vec![0, 1]));
        assert_eq!(select_tracks(&[0, 2], 3), Tracks::Mix(vec![0, 2]));
    }

    fn args(options: ReadOptions, tracks: &Tracks) -> String {
        conversion_args(Path::new("in.mov"), options, tracks).join(" ")
    }

    #[test]
    fn the_command_names_the_tracks_it_reads() {
        let plain = ReadOptions::default();
        let enhance = ReadOptions {
            enhance_audio: true,
            verbose: false,
        };
        let tail = "-ar 16000 -ac 1 -acodec pcm_s16le -f s16le pipe:1";
        assert_eq!(
            args(plain, &Tracks::Default),
            format!("-hide_banner -loglevel error -i in.mov {tail}")
        );
        assert_eq!(
            args(plain, &Tracks::Only(1)),
            format!("-hide_banner -loglevel error -i in.mov -map 0:a:1 {tail}")
        );
        assert_eq!(
            args(plain, &Tracks::Mix(vec![0, 2])),
            format!(
                "-hide_banner -loglevel error -i in.mov -filter_complex \
                 [0:a:0][0:a:2]amix=inputs=2:duration=longest:normalize=0[mix] -map [mix] {tail}"
            )
        );
        assert!(args(enhance, &Tracks::Only(1)).contains("-map 0:a:1 -af silenceremove="));
        assert!(args(enhance, &Tracks::Default).contains("-i in.mov -af silenceremove="));
        assert!(args(enhance, &Tracks::Mix(vec![0, 1])).contains(";[mix]silenceremove="));
        let verbose = ReadOptions {
            enhance_audio: false,
            verbose: true,
        };
        assert!(!args(verbose, &Tracks::Default).contains("-loglevel"));
    }

    /// A video whose first audio track ffmpeg cannot decode, as iPhones record them. Not in
    /// the repository (a real one is tens of megabytes): point `VIBE_TEST_APAC_VIDEO` at one.
    #[test]
    #[ignore = "needs a video with an undecodable audio track; set VIBE_TEST_APAC_VIDEO"]
    fn a_video_with_an_undecodable_track_is_still_read() {
        let video = std::env::var("VIBE_TEST_APAC_VIDEO").expect("set VIBE_TEST_APAC_VIDEO");
        for path in video.split(',') {
            let (decodable, total) = parse_audio_tracks(&list_streams(&find_ffmpeg().unwrap(), Path::new(path)));
            assert!(decodable.len() < total, "{path}: every track decodes");
            let samples = read_file_with_options(path, ReadOptions::default()).unwrap();
            assert!(rms(&samples) > 0.001, "{path}: silent");
        }
    }

    /// A stand-in for ffmpeg that never finishes: the cancel signal must end it, promptly.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_conversion_kills_ffmpeg() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let slow = dir.path().join("ffmpeg");
        std::fs::write(&slow, "#!/bin/sh\necho started >&2\nexec sleep 600\n").unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();

        let polls = AtomicUsize::new(0);
        let started = std::time::Instant::now();
        let error = run_ffmpeg(&slow, &[], 0, &|| polls.fetch_add(1, Ordering::SeqCst) >= 3)
            .err()
            .expect("the run was cancelled");
        assert!(error.is::<Cancelled>(), "{error:#}");
        assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());

        // Left alone, the same runner waits for the exit status and keeps stderr.
        let quick = dir.path().join("quick");
        std::fs::write(&quick, "#!/bin/sh\nprintf 'AB'\necho 'no such stream' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&quick, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = run_ffmpeg(&quick, &[], 0, &|| false).unwrap();
        assert!(!run.success);
        assert_eq!(run.stderr, b"no such stream\n");
        assert_eq!(run.samples, [i16::from_le_bytes(*b"AB") as f32 / 32768.0]);
    }

    /// A pipe that hands out a few bytes at a time, splitting samples.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.0.len().min(3).min(buffer.len());
            buffer[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }

    #[test]
    fn samples_come_out_of_the_pipe_whole() {
        let values: Vec<i16> = (0..5001).map(|i| (i * 13 - 32_000) as i16).collect();
        let bytes: Vec<u8> = values.iter().flat_map(|value| value.to_le_bytes()).collect();
        let expected: Vec<f32> = values.iter().map(|&value| value as f32 / 32768.0).collect();
        assert!(read_samples(Trickle(&bytes), 0).unwrap() == expected);
        // The expected length is all the room taken, and a wrong one changes nothing.
        let samples = read_samples(&bytes[..], 5001).unwrap();
        assert!(samples == expected && samples.capacity() == 5001);
        assert!(read_samples(&bytes[..], 10).unwrap() == expected);
        assert!(read_samples(&bytes[..], usize::MAX).unwrap() == expected);
    }

    #[test]
    fn the_listed_duration_sizes_the_buffer() {
        assert_eq!(expected_samples(IPHONE), (13.34 * 16_000.0) as usize);
        assert_eq!(expected_samples("  Duration: 01:00:00.00, start: 0.0"), 3601 * 16_000);
        assert_eq!(expected_samples("  Duration: N/A, bitrate: 128 kb/s"), 0);
        assert_eq!(expected_samples("  Duration: 9999:00:00.00, start: 0.0"), 0);
        assert_eq!(expected_samples("Invalid data found when processing input"), 0);
    }

    /// The conversion used to go through a WAV in the temp folder, and failed when that was
    /// full or missing. The child process sees a temp folder that does not exist.
    #[test]
    fn a_conversion_needs_no_temp_folder() {
        const INNER: &str = "VIBE_TEST_NO_TEMP";
        if find_ffmpeg().is_err() {
            return;
        }
        if std::env::var_os(INNER).is_some() {
            assert!(!std::env::temp_dir().exists());
            let samples = read_file_with_options(fixture("short.mp4"), ReadOptions::default()).unwrap();
            assert!(rms(&samples) > 0.001);
            return;
        }
        let missing = fixture("no-such-folder");
        let run = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "audio::tests::a_conversion_needs_no_temp_folder"])
            .envs([INNER, "TMPDIR", "TMP", "TEMP"].map(|name| (name, &missing)))
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
    }

    /// The silence trim still applies on top of a mix.
    #[test]
    fn enhance_audio_runs_after_the_mix() {
        if find_ffmpeg().is_err() {
            return;
        }
        let plain = read_file_with_options(fixture("two-tracks.mp4"), ReadOptions::default()).unwrap();
        let trimmed = read_file_with_options(
            fixture("two-tracks.mp4"),
            ReadOptions {
                enhance_audio: true,
                verbose: false,
            },
        )
        .unwrap();
        assert!(trimmed.len() < plain.len(), "silenceremove had no effect on the mix");
    }

    /// Growing by doubling briefly took three times the audio, and aborted the process when
    /// that did not fit: the buffer is as large as the audio from the start.
    #[test]
    fn a_wav_is_read_into_one_buffer_of_its_own_size() {
        let mut wav = Vec::new();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(std::io::Cursor::new(&mut wav), spec).unwrap();
        for i in 0..100_001 {
            writer.write_sample((i % 3000) as i16).unwrap();
        }
        writer.finalize().unwrap();
        let samples = try_read_native_wav(&mut std::io::Cursor::new(&wav)).unwrap();
        assert_eq!((samples.len(), samples.capacity()), (100_001, 100_001));
        assert_eq!(samples[2999], 2999.0 / 32768.0);

        // A header that promises gigabytes the file does not have reserves nothing for them.
        let size = wav.len();
        wav[size - 200_002 - 4..size - 200_002].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        assert!(try_read_native_wav(&mut std::io::Cursor::new(&wav)).is_err());
    }

    #[test]
    fn a_long_stderr_keeps_its_end() {
        assert_eq!(stderr_tail(b"  short\n", 500), "short");
        let long = format!("{}Invalid data found when processing input\n", "banner ".repeat(200));
        let tail = stderr_tail(long.as_bytes(), 60);
        assert_eq!(tail.chars().count(), 63);
        assert!(tail.starts_with("..."));
        assert!(tail.ends_with("Invalid data found when processing input"));
        // Multi-byte text is cut between characters: `String::truncate` panicked here.
        assert_eq!(stderr_tail("Недостаточно места".as_bytes(), 5), "...места");
    }

    /// A failed conversion reports why, not which ffmpeg ran: the banner alone is longer
    /// than what telemetry keeps of a message.
    #[test]
    fn a_failed_conversion_says_why() {
        if find_ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("broken.mp4");
        std::fs::write(&input, b"this is not a video").unwrap();
        let error = read_file_with_options(&input, ReadOptions::default()).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("ffmpeg WAV conversion failed"), "{message}");
        assert!(!message.contains("configuration:"), "{message}");
        assert!(message.contains("Invalid data found"), "{message}");
    }

    /// A file the native reader takes is read without ffmpeg; anything else is converted
    /// from its own path.
    #[test]
    fn native_wav_is_read_without_ffmpeg() {
        let samples = read_file_with_options(fixture("single.wav"), ReadOptions::default()).unwrap();
        assert!(!samples.is_empty());
    }

    /// An ffmpeg that cannot be started (here a directory) is reported as that, with the
    /// path, not as a problem with the audio.
    #[test]
    fn an_unrunnable_ffmpeg_is_named_in_the_error() {
        let root = tempfile::tempdir().unwrap();
        let err = convert_with(root.path(), &fixture("short.mp4"), ReadOptions::default(), &|| false).unwrap_err();
        let ffmpeg = err.downcast_ref::<FfmpegError>().expect("an FfmpegError");
        assert!(matches!(ffmpeg, FfmpegError::Spawn { .. }));
        let message = err.to_string();
        assert!(message.starts_with("ffmpeg could not be run ("), "{message}");
        assert!(message.contains(&root.path().display().to_string()), "{message}");
    }
}
