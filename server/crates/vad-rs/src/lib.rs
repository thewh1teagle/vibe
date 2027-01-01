//! Silero VAD segmentation on ggml.
//!
//! Previously this crate called whisper.cpp's `whisper_vad_*` API; it now
//! runs the same model with the same graph directly on ggml (see
//! [`silero`]), and ports whisper.cpp's probability-to-segment state machine
//! below, so the output is unchanged.

use std::path::{Path, PathBuf};

mod model;
mod silero;

pub const SAMPLE_RATE: usize = 16_000;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("failed to load VAD model from {0}")]
    LoadModel(PathBuf),
    #[error("failed to run VAD segmentation")]
    Segmentation,
    #[error("sample count exceeds the VAD API limit")]
    TooManySamples,
    /// The caller's cancel check fired.
    #[error("VAD segmentation cancelled")]
    Cancelled,
    /// The checkpoint is not the start of a region: another VAD model, or other audio.
    #[error("the audio has no region starting at sample {0} to continue from")]
    Checkpoint(usize),
}

/// Where a run that transcribes each region on its own can be picked up again. The regions come
/// from the whole recording either way, so a run continued here sees the same ones, and only the
/// overlap with the region before carries over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RegionCheckpoint {
    /// Start of the first region left to do; the sample count when none is.
    pub start_sample: usize,
    /// The last token frame already written: a hard-split region repeats audio from before it.
    pub last_frame: Option<usize>,
}

impl RegionCheckpoint {
    /// The state after `regions[index]` is done.
    pub fn after(regions: &[SpeechSegment], index: usize, sample_count: usize, last_frame: Option<usize>) -> Self {
        Self {
            start_sample: regions.get(index + 1).map_or(sample_count, |region| region.start_sample),
            last_frame,
        }
    }

    /// How many of `regions` are behind this checkpoint.
    pub fn done(&self, regions: &[SpeechSegment], sample_count: usize) -> Result<usize> {
        if self.start_sample == sample_count {
            return Ok(regions.len());
        }
        regions
            .iter()
            .position(|region| region.start_sample == self.start_sample)
            .ok_or(Error::Checkpoint(self.start_sample))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub threshold: f32,
    pub min_speech_ms: i32,
    pub min_silence_ms: i32,
    pub speech_pad_ms: i32,
    pub max_chunk_ms: u32,
    pub overlap_ms: u32,
    /// Speech on either side of a longer silence than this is never joined into one chunk.
    pub max_gap_ms: u32,
}

impl Default for Options {
    fn default() -> Self {
        // whisper.cpp's whisper_vad_default_params().
        Self {
            threshold: 0.5,
            min_speech_ms: 250,
            min_silence_ms: 100,
            speech_pad_ms: 30,
            max_chunk_ms: 30_000,
            overlap_ms: 500,
            max_gap_ms: u32::MAX,
        }
    }
}

/// Longest silence the stable-timestamps path hands to Whisper between two stretches of
/// speech. Whisper invents a line for a window that is mostly silence; a pause this short
/// is harmless, and cutting at every pause costs an encoder pass and the context each time.
const STABLE_MAX_GAP_MS: u32 = 3_000;

/// Speech padding for engines that transcribe each VAD region on its own (Parakeet, Nemotron).
/// whisper.cpp's 30 ms cuts into the first and last phonemes: the region's first word is dropped
/// and a word is invented at its abrupt end. Silero's own default pads 30 ms too, but its
/// examples and NeMo's VAD recipes pad 0.2-0.5 s. Against NeMo on LibriSpeech, Parakeet's
/// WER goes 3.6 -> 2.4 (clean) and 4.8 -> 4.3 (other) at 300 ms; longer pads gain nothing.
pub const REGION_SPEECH_PAD_MS: i32 = 300;

impl Options {
    /// Regions to transcribe independently: padded enough to keep the words at their edges.
    pub fn regions() -> Self {
        Self {
            speech_pad_ms: REGION_SPEECH_PAD_MS,
            ..Self::default()
        }
    }

    /// whisper.cpp's historical stable-timestamp VAD parameters, except that long silences
    /// are left out. Chunks have no length limit: Whisper windows them itself.
    pub fn stable_timestamps() -> Self {
        Self {
            max_chunk_ms: u32::MAX,
            // whisper_vad_default_params().samples_overlap (0.1 s).
            overlap_ms: 100,
            max_gap_ms: STABLE_MAX_GAP_MS,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechSegment {
    pub start_sample: usize,
    pub end_sample: usize,
}

impl SpeechSegment {
    pub fn start_centiseconds(self) -> i64 {
        (self.start_sample as i64 * 100) / SAMPLE_RATE as i64
    }
}

pub struct Vad {
    silero: silero::Silero,
    options: Options,
}

impl Vad {
    pub fn new(path: impl AsRef<Path>, options: Options) -> Result<Self> {
        let path = path.as_ref();
        let load_error = || Error::LoadModel(path.to_path_buf());
        let model = model::Model::load(path).ok_or_else(load_error)?;
        let silero = silero::Silero::new(model).ok_or_else(load_error)?;
        Ok(Self { silero, options })
    }

    pub fn options(&self) -> Options {
        self.options
    }

    pub fn segments(&mut self, samples: &[f32]) -> Result<Vec<SpeechSegment>> {
        self.segments_cancellable(samples, &mut || false)
    }

    /// [`Self::segments`], giving up with [`Error::Cancelled`] once `cancel` returns true. It is
    /// asked about once per second of audio: hours of it take the CPU longer than a caller waits.
    pub fn segments_cancellable(&mut self, samples: &[f32], cancel: &mut dyn FnMut() -> bool) -> Result<Vec<SpeechSegment>> {
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        // The whisper.cpp API this replaces took an i32 sample count.
        i32::try_from(samples.len()).map_err(|_| Error::TooManySamples)?;
        let probs = self.silero.probs(samples, cancel)?;
        let n_window = self.silero.n_window();
        let mut speech: Vec<SpeechSegment> = Vec::new();
        for (start_cs, end_cs) in segments_from_probs(&probs, n_window, self.options) {
            let start = centiseconds_to_sample(start_cs as f32, samples.len());
            let end = centiseconds_to_sample(end_cs as f32, samples.len());
            if end > start {
                speech.push(SpeechSegment {
                    start_sample: start,
                    end_sample: end,
                });
            }
        }
        if self.options.max_gap_ms != u32::MAX {
            speech = keep_doubtful_gaps(&speech, &probs, n_window, samples, self.options);
        }
        Ok(coalesce_bounded(&speech, samples.len(), self.options))
    }
}

/// Adds the stretches of a long gap that may hold speech, so that only sure silence is left
/// out. The detector misses quiet and distant speech that Whisper can still read.
fn keep_doubtful_gaps(
    speech: &[SpeechSegment],
    probs: &[f32],
    n_window: usize,
    samples: &[f32],
    options: Options,
) -> Vec<SpeechSegment> {
    /// Silence stays near 0.05; speech under the threshold peaks above this.
    const DOUBT: f32 = 0.15;
    /// How far over the gap's background counts as a sound: 6 dB.
    const OVER_BACKGROUND: f32 = 2.0;
    /// RMS of a background taken as digital silence: -80 dBFS.
    const MIN_BACKGROUND: f32 = 1e-4;
    /// Windows (32 ms each) judged together, and how many must stand out: a click does not.
    const SPAN: usize = 16;
    const SPAN_ACTIVE: usize = 6;
    const PAD: usize = SAMPLE_RATE / 2;

    let max_gap = options.max_gap_ms as usize * SAMPLE_RATE / 1000;
    let mut result = Vec::with_capacity(speech.len());
    for (index, &region) in speech.iter().enumerate() {
        result.push(region);
        let Some(next) = speech.get(index + 1) else { break };
        let (start, end) = (region.end_sample, next.start_sample);
        if end.saturating_sub(start) <= max_gap {
            continue;
        }
        let first = start.div_ceil(n_window);
        let levels = samples[first * n_window..end]
            .chunks_exact(n_window)
            .map(|window| {
                // Differences instead of samples: room rumble is loud and uneven, and not speech.
                let energy = window.windows(2).map(|pair| (pair[1] - pair[0]).powi(2)).sum::<f32>();
                (energy / n_window as f32).sqrt()
            })
            .collect::<Vec<_>>();
        let mut sorted = levels.clone();
        sorted.sort_by(f32::total_cmp);
        let loud = sorted[sorted.len() / 10].max(MIN_BACKGROUND) * OVER_BACKGROUND;
        let active = levels
            .iter()
            .zip(&probs[first..])
            .map(|(&level, &prob)| level > loud || prob >= DOUBT)
            .collect::<Vec<_>>();
        for (offset, span) in active.windows(SPAN).enumerate() {
            if span.iter().filter(|&&active| active).count() < SPAN_ACTIVE {
                continue;
            }
            let at = (first + offset) * n_window;
            let from = at.saturating_sub(PAD).max(start);
            let to = (at + SPAN * n_window + PAD).min(end);
            match result.last_mut() {
                Some(last) if from <= last.end_sample => last.end_sample = to,
                _ => result.push(SpeechSegment {
                    start_sample: from,
                    end_sample: to,
                }),
            }
        }
    }
    result
}

/// whisper.cpp's `samples_to_cs`.
fn samples_to_cs(samples: i64) -> i64 {
    (samples as f64 / SAMPLE_RATE as f64 * 100.0 + 0.5) as i64
}

/// Port of `whisper_vad_segments_from_probs` (whisper.cpp:5211): the Silero
/// hysteresis state machine over per-window probabilities, followed by the
/// gap-merge, minimum-duration and padding post-processing. Returns segments
/// in centiseconds, as the whisper.cpp API did.
fn segments_from_probs(probs: &[f32], n_window: usize, options: Options) -> Vec<(i64, i64)> {
    let sample_rate = SAMPLE_RATE as i64;
    let n_window = n_window as i64;
    let min_silence_samples = sample_rate * i64::from(options.min_silence_ms) / 1000;
    let audio_length_samples = probs.len() as i64 * n_window;
    let min_speech_samples = sample_rate * i64::from(options.min_speech_ms) / 1000;
    let speech_pad_samples = sample_rate * i64::from(options.speech_pad_ms) / 1000;

    let max_speech_duration_s = options.max_chunk_ms as f32 / 1000.0;
    let max_speech_samples = if max_speech_duration_s > 100_000.0 {
        i64::from(i32::MAX / 2)
    } else {
        // The C++ truncates the float duration to an integer second count.
        let samples = sample_rate * max_speech_duration_s as i64 - n_window - 2 * speech_pad_samples;
        if (0..=i64::from(i32::MAX)).contains(&samples) {
            samples
        } else {
            i64::from(i32::MAX / 2)
        }
    };
    // Silence this long marks a potential split point for max-duration cuts;
    // the 98 ms constant comes from the original silero-vad implementation.
    let min_silence_samples_at_max_speech = sample_rate * 98 / 1000;

    let neg_threshold = (options.threshold - 0.15).max(0.01);

    let mut speeches: Vec<(i64, i64)> = Vec::new();
    let mut is_speech_segment = false;
    let mut temp_end = 0i64;
    let mut prev_end = 0i64;
    let mut next_start = 0i64;
    let mut curr_speech_start = 0i64;
    let mut has_curr_speech = false;

    for (index, &curr_prob) in probs.iter().enumerate() {
        let curr_sample = n_window * index as i64;

        // Reset temp_end when we get back to speech.
        if curr_prob >= options.threshold && temp_end != 0 {
            temp_end = 0;
            if next_start < prev_end {
                next_start = curr_sample;
            }
        }

        // Start a new speech segment when probability exceeds the threshold
        // and we are not already in speech.
        if curr_prob >= options.threshold && !is_speech_segment {
            is_speech_segment = true;
            curr_speech_start = curr_sample;
            has_curr_speech = true;
            continue;
        }

        // Handle maximum speech duration.
        if is_speech_segment && (curr_sample - curr_speech_start) > max_speech_samples {
            if prev_end != 0 {
                speeches.push((curr_speech_start, prev_end));
                has_curr_speech = true;
                if next_start < prev_end {
                    // Previously reached silence and it is still not speech.
                    is_speech_segment = false;
                    has_curr_speech = false;
                } else {
                    curr_speech_start = next_start;
                }
                prev_end = 0;
                next_start = 0;
                temp_end = 0;
            } else {
                speeches.push((curr_speech_start, curr_sample));
                prev_end = 0;
                next_start = 0;
                temp_end = 0;
                is_speech_segment = false;
                has_curr_speech = false;
                continue;
            }
        }

        // Handle silence after speech.
        if curr_prob < neg_threshold && is_speech_segment {
            if temp_end == 0 {
                temp_end = curr_sample;
            }
            // Track potential segment ends for max-duration handling.
            if (curr_sample - temp_end) > min_silence_samples_at_max_speech {
                prev_end = temp_end;
            }
            if (curr_sample - temp_end) >= min_silence_samples {
                // End the segment if it is long enough.
                if (temp_end - curr_speech_start) > min_speech_samples {
                    speeches.push((curr_speech_start, temp_end));
                }
                prev_end = 0;
                next_start = 0;
                temp_end = 0;
                is_speech_segment = false;
                has_curr_speech = false;
            }
        }
    }

    // Close a speech segment still open at the end of the audio.
    if has_curr_speech && (audio_length_samples - curr_speech_start) > min_speech_samples {
        speeches.push((curr_speech_start, audio_length_samples));
    }

    // Merge adjacent segments separated by less than 200 ms.
    let max_merge_gap_samples = sample_rate * 200 / 1000;
    let mut index = 0;
    while index + 1 < speeches.len() {
        if speeches[index + 1].0 - speeches[index].1 < max_merge_gap_samples {
            speeches[index].1 = speeches[index + 1].1;
            speeches.remove(index + 1);
        } else {
            index += 1;
        }
    }

    speeches.retain(|(start, end)| end - start >= min_speech_samples);

    // Pad segment boundaries outward, splitting short gaps down the middle.
    let count = speeches.len();
    for index in 0..count {
        if index == 0 {
            speeches[index].0 = (speeches[index].0 - speech_pad_samples).max(0);
        }
        if index < count - 1 {
            let silence_duration = speeches[index + 1].0 - speeches[index].1;
            if silence_duration < 2 * speech_pad_samples {
                speeches[index].1 += silence_duration / 2;
                speeches[index + 1].0 = (speeches[index + 1].0 - silence_duration / 2).max(0);
            } else {
                speeches[index].1 = (speeches[index].1 + speech_pad_samples).min(audio_length_samples);
                speeches[index + 1].0 = (speeches[index + 1].0 - speech_pad_samples).max(0);
            }
        } else {
            speeches[index].1 = (speeches[index].1 + speech_pad_samples).min(audio_length_samples);
        }
    }

    speeches
        .into_iter()
        .map(|(start, end)| (samples_to_cs(start), samples_to_cs(end)))
        .collect()
}

fn centiseconds_to_sample(centiseconds: f32, sample_count: usize) -> usize {
    (centiseconds.max(0.0) as f64 * SAMPLE_RATE as f64 / 100.0)
        .round()
        .clamp(0.0, sample_count as f64) as usize
}

fn split_bounded(start: usize, end: usize, sample_count: usize, options: Options, out: &mut Vec<SpeechSegment>) {
    let max = options
        .max_chunk_ms
        .try_into()
        .unwrap_or(usize::MAX)
        .saturating_mul(SAMPLE_RATE)
        .checked_div(1000)
        .unwrap_or(usize::MAX)
        .max(1);
    let overlap = usize::try_from(options.overlap_ms)
        .unwrap_or(usize::MAX)
        .saturating_mul(SAMPLE_RATE)
        .checked_div(1000)
        .unwrap_or(usize::MAX)
        .min(max.saturating_sub(1));
    let mut cursor = start;
    while cursor < end {
        let chunk_end = cursor.saturating_add(max).min(end).min(sample_count);
        out.push(SpeechSegment {
            start_sample: cursor,
            end_sample: chunk_end,
        });
        if chunk_end >= end {
            break;
        }
        cursor = chunk_end.saturating_sub(overlap);
    }
}

fn coalesce_bounded(speech: &[SpeechSegment], sample_count: usize, options: Options) -> Vec<SpeechSegment> {
    let max = usize::try_from(options.max_chunk_ms)
        .unwrap_or(usize::MAX)
        .saturating_mul(SAMPLE_RATE)
        .checked_div(1000)
        .unwrap_or(usize::MAX)
        .max(1);
    let max_gap = usize::try_from(options.max_gap_ms)
        .unwrap_or(usize::MAX)
        .saturating_mul(SAMPLE_RATE)
        / 1000;
    let mut result = Vec::new();
    let Some(first) = speech.first().copied() else {
        return result;
    };
    let mut start = first.start_sample;
    let mut end = first.end_sample;
    for segment in &speech[1..] {
        let gap = segment.start_sample.saturating_sub(end);
        if gap <= max_gap && segment.end_sample.saturating_sub(start) <= max {
            end = segment.end_sample;
        } else {
            split_bounded(start, end, sample_count, options, &mut result);
            start = segment.start_sample;
            end = segment.end_sample;
        }
    }
    split_bounded(start, end, sample_count, options, &mut result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An hour of audio kept the model locked until all of it was segmented, whoever had
    /// cancelled. The same `Vad` then has to answer as if nothing had happened.
    #[test]
    #[ignore = "needs the Silero model; set VIBE_TEST_VAD_MODEL"]
    fn a_cancelled_segmentation_stops_and_leaves_nothing_behind() {
        let model = std::env::var("VIBE_TEST_VAD_MODEL").expect("set VIBE_TEST_VAD_MODEL");
        let wav = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/multi.wav");
        let bytes = std::fs::read(wav).unwrap();
        let samples: Vec<f32> = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair) as f32 / 32768.0)
            .collect();
        let mut vad = Vad::new(model, Options::regions()).unwrap();
        let expected = vad.segments(&samples).unwrap();
        assert!(!expected.is_empty());

        let mut polls = 0;
        let result = vad.segments_cancellable(&samples, &mut || {
            polls += 1;
            polls == 3
        });
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(polls, 3, "went on after the cancel");
        assert_eq!(vad.segments(&samples).unwrap(), expected);
    }

    #[test]
    fn hard_splits_with_overlap() {
        let mut result = Vec::new();
        split_bounded(
            0,
            160_000,
            160_000,
            Options {
                max_chunk_ms: 4_000,
                overlap_ms: 500,
                ..Options::default()
            },
            &mut result,
        );
        assert_eq!(
            result[0],
            SpeechSegment {
                start_sample: 0,
                end_sample: 64_000
            }
        );
        assert_eq!(result[1].start_sample, 56_000);
        assert!(result
            .iter()
            .all(|segment| segment.end_sample - segment.start_sample <= 64_000));
        assert_eq!(result.last().unwrap().end_sample, 160_000);
    }

    #[test]
    fn a_checkpoint_finds_its_region_again_and_rejects_others() {
        let region = |start_sample, end_sample| SpeechSegment {
            start_sample,
            end_sample,
        };
        let regions = [region(100, 500), region(450, 900), region(1_200, 1_500)];
        for index in 0..regions.len() {
            let checkpoint = RegionCheckpoint::after(&regions, index, 2_000, Some(7));
            assert_eq!(checkpoint.done(&regions, 2_000).unwrap(), index + 1);
            assert_eq!(checkpoint.last_frame, Some(7));
        }
        let foreign = RegionCheckpoint {
            start_sample: 451,
            last_frame: None,
        };
        assert!(matches!(foreign.done(&regions, 2_000), Err(Error::Checkpoint(451))));
    }

    #[test]
    fn coalesces_nearby_speech_into_context_window() {
        let speech = [
            SpeechSegment {
                start_sample: 1_000,
                end_sample: 20_000,
            },
            SpeechSegment {
                start_sample: 30_000,
                end_sample: 50_000,
            },
        ];
        let result = coalesce_bounded(&speech, 60_000, Options::default());
        assert_eq!(
            result,
            vec![SpeechSegment {
                start_sample: 1_000,
                end_sample: 50_000
            }]
        );
    }
    #[test]
    fn stable_timestamps_leave_out_long_silences_only() {
        let second = SAMPLE_RATE;
        let speech = [(1, 10), (12, 50), (140, 150), (153, 160)].map(|(start, end)| SpeechSegment {
            start_sample: start * second,
            end_sample: end * second,
        });
        let spans = |options| {
            coalesce_bounded(&speech, 200 * second, options)
                .iter()
                .map(|segment| (segment.start_sample / second, segment.end_sample / second))
                .collect::<Vec<_>>()
        };
        // Short pauses stay inside a chunk of any length; the 90 s of silence does not.
        assert_eq!(spans(Options::stable_timestamps()), [(1, 50), (140, 160)]);
        let unlimited = Options {
            max_gap_ms: u32::MAX,
            ..Options::stable_timestamps()
        };
        assert_eq!(spans(unlimited), [(1, 160)]);
    }
    #[test]
    fn a_long_gap_keeps_the_sounds_the_detector_missed() {
        const WINDOW: usize = 512;
        let second = SAMPLE_RATE;
        let speech = [(0, 2), (42, 44)].map(|(start, end)| SpeechSegment {
            start_sample: start * second,
            end_sample: end * second,
        });
        // Faint hiss, so that the gap has a background, and one click, which is not speech.
        let mut samples = (0..44 * second)
            .map(|index| if index % 2 == 0 { 0.001 } else { -0.001 })
            .collect::<Vec<f32>>();
        samples[35 * second] = 0.5;
        let mut probs = vec![0.02; samples.len() / WINDOW];
        let options = Options::stable_timestamps();
        let kept = |samples: &[f32], probs: &[f32]| {
            keep_doubtful_gaps(&speech, probs, WINDOW, samples, options)
                .iter()
                .map(|region| (region.start_sample, region.end_sample))
                .filter(|&(start, _)| start != 0 && start != 42 * second)
                .collect::<Vec<_>>()
        };
        assert_eq!(kept(&samples, &probs), []);

        // A quiet sentence at 10-12 s, louder than the hiss but never believed to be speech.
        for sample in &mut samples[10 * second..12 * second] {
            *sample *= 5.0;
        }
        // And one at 20-22 s under the hiss, which the detector half believes.
        probs[20 * second / WINDOW..22 * second / WINDOW].fill(0.3);
        let regions = kept(&samples, &probs);
        assert_eq!(regions.len(), 2, "{regions:?}");
        for ((start, end), (from, to)) in regions.into_iter().zip([(10, 12), (20, 22)]) {
            assert!(start <= from * second && start > (from - 2) * second);
            assert!(end >= to * second && end < (to + 2) * second);
        }
    }
}
