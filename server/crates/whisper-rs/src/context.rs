//! The historical whisper-rs API surface (`Context`, `set_verbose`), now
//! implemented on the pure-Rust engine instead of whisper.cpp FFI. Option
//! mapping and callback semantics are kept from the previous implementation
//! so vibe-server is unaffected.

use std::ffi::{c_char, c_void, CStr};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

use ggml_rs_sys as ffi;

use crate::lone::Lone;
use crate::mel::{CHUNK_SIZE, SAMPLE_RATE};
use crate::vocab::Vocab;
use crate::{
    model_file, Checkpoint, ContextOptions, Error, FullCallbacks, FullParams, FullSegment, Result, SamplingStrategy, Segment,
    StreamCallbacks, TranscribeOptions, TranscribeResult, Whisper, Word,
};

pub struct Context {
    whisper: Whisper,
    /// A copy of the model's vocabulary, so segments can be turned into words
    /// from inside the engine's segment callback, which holds the engine.
    vocab: Vocab,
}

impl Context {
    pub fn new(model_path: impl AsRef<Path>, options: ContextOptions) -> Result<Self> {
        let path = model_path.as_ref();
        install_abort_handler();

        // A malformed header should be reported cleanly rather than surfacing
        // as an engine load failure, so the file is checked first.
        let size = model_file::validate(path)?;

        let mut engine_options = crate::WhisperOptions {
            use_gpu: !options.no_gpu && vulkan_available(),
            ..Default::default()
        };
        // System memory only matters to a load that lands in it.
        if !engine_options.use_gpu {
            model_file::warn_if_memory_is_tight(path, size);
        }
        if options.gpu_device >= 0 {
            engine_options.gpu_device = options.gpu_device;
        }

        let whisper = Whisper::with_options(path, engine_options)?;
        let vocab = whisper.model.vocab.clone();
        Ok(Self { whisper, vocab })
    }

    /// Whether the model runs on a GPU backend.
    pub fn on_gpu(&self) -> bool {
        self.whisper.on_gpu()
    }

    pub fn transcribe(&mut self, samples: &[f32], options: TranscribeOptions) -> Result<TranscribeResult> {
        self.transcribe_stream(samples, options, StreamCallbacks::default())
    }

    pub fn transcribe_stream(
        &mut self,
        samples: &[f32],
        options: TranscribeOptions,
        mut callbacks: StreamCallbacks<'_>,
    ) -> Result<TranscribeResult> {
        if samples.is_empty() {
            return Err(Error::NoSamples);
        }
        set_verbose(options.verbose);

        if options.stable_timestamps {
            return transcribe_stable_timestamps(&mut self.whisper, &self.vocab, samples, options, callbacks);
        }

        let mut params = full_params(&options);
        params.resume = match &options.resume {
            Some(Checkpoint::Window(window)) => Some(window.clone()),
            Some(Checkpoint::Region { .. }) => return Err(Error::Checkpoint),
            None => None,
        };

        let mut engine_callbacks = FullCallbacks::default();
        if let Some(on_progress) = callbacks.on_progress.as_mut() {
            engine_callbacks.on_progress = Some(Box::new(&mut **on_progress));
        }
        let vocab = &self.vocab;
        if let Some(on_segment) = callbacks.on_segment.as_mut() {
            engine_callbacks.on_new_segment = Some(Box::new(|segment: &FullSegment| on_segment(convert(segment, vocab))));
        }
        if let Some(should_abort) = callbacks.should_abort.as_mut() {
            engine_callbacks.should_abort = Some(Box::new(&mut **should_abort));
        }

        if let Some(on_checkpoint) = callbacks.on_checkpoint.as_mut() {
            engine_callbacks.on_checkpoint = Some(Box::new(|window| on_checkpoint(Checkpoint::Window(window))));
        }

        let segments = self.whisper.full_stream(&params, samples, &mut engine_callbacks)?;
        drop(engine_callbacks);

        Ok(TranscribeResult {
            segments: segments.iter().map(|segment| convert(segment, vocab)).collect(),
        })
    }
}

fn convert(segment: &FullSegment, vocab: &Vocab) -> Segment {
    Segment {
        start: segment.t0,
        end: segment.t1,
        text: segment.text.clone(),
        no_speech_prob: segment.no_speech_prob,
        words: words(segment, vocab),
    }
}

/// Groups a segment's text tokens into words: a token whose bytes open with a
/// space starts a new word. Bytes are joined before decoding, since a BPE token
/// can hold half of a multi-byte character. Empty unless every text token has
/// a timestamp, which `token_timestamps` computes and `full_params` always asks for.
fn words(segment: &FullSegment, vocab: &Vocab) -> Vec<Word> {
    let tokens = segment
        .tokens
        .iter()
        .filter(|token| token.id < vocab.token_eot)
        .collect::<Vec<_>>();
    if tokens.is_empty() || tokens.iter().any(|token| token.t0 < 0 || token.t1 < 0) {
        return Vec::new();
    }
    let mut words = Vec::new();
    let mut bytes = Vec::new();
    let (mut start, mut end) = (tokens[0].t0, tokens[0].t1);
    for token in tokens {
        let piece = vocab.token_bytes(token.id);
        if piece.first() == Some(&b' ') && !bytes.is_empty() {
            words.push(Word {
                start,
                end,
                text: String::from_utf8_lossy(&bytes).into_owned(),
            });
            bytes.clear();
            start = token.t0;
        }
        bytes.extend_from_slice(piece);
        end = token.t1.max(start);
    }
    if !bytes.is_empty() {
        words.push(Word {
            start,
            end,
            text: String::from_utf8_lossy(&bytes).into_owned(),
        });
    }
    words
}

/// The stable-timestamps path: VAD the audio, transcribe each speech segment
/// on its own 30-second-free window and shift the timestamps back. Ported
/// from the previous `stable.rs`.
fn transcribe_stable_timestamps(
    whisper: &mut Whisper,
    vocab: &Vocab,
    samples: &[f32],
    options: TranscribeOptions,
    mut callbacks: StreamCallbacks<'_>,
) -> Result<TranscribeResult> {
    let vad_model_path = options.vad_model_path.as_deref().ok_or(Error::MissingVadModel)?;
    let mut vad = vad_rs::Vad::new(vad_model_path, vad_rs::Options::stable_timestamps())
        .map_err(|error| Error::Message(error.to_string()))?;
    let mut cancelled = || callbacks.should_abort.as_mut().is_some_and(|should_abort| should_abort());
    let vad_segments = vad
        .segments_cancellable(samples, &mut cancelled)
        .map_err(|error| match error {
            vad_rs::Error::Cancelled => Error::Aborted,
            error => Error::Message(error.to_string()),
        })?;
    // The first stretch of a run reads what the one before left behind; see `sampling::no_speech_prob`.
    let mut carried_no_speech = match &options.resume {
        Some(Checkpoint::Region { no_speech, .. }) => *no_speech,
        _ => None,
    };
    let resume = options.resume.clone().map(vad_rs::RegionCheckpoint::try_from).transpose()?;
    let done = resume
        .map_or(Ok(0), |checkpoint| checkpoint.done(&vad_segments, samples.len()))
        .map_err(|_| Error::Checkpoint)?;
    if vad_segments.is_empty() {
        if let Some(on_progress) = callbacks.on_progress.as_mut() {
            on_progress(100);
        }
        return Ok(TranscribeResult::default());
    }

    let speech_end = vad_segments[vad_segments.len() - 1].end_sample;
    let mut params = full_params(&options);
    if !params.detect_language && matches!(params.language.as_deref(), None | Some("" | "auto")) {
        // Once for the recording, from its first 30 s of speech: left to each chunk, a short
        // one could come out in another language.
        let window = first_speech(samples, &vad_segments, CHUNK_SIZE * SAMPLE_RATE);
        let detect = FullParams {
            detect_language: true,
            ..params.clone()
        };
        whisper.full(&detect, &window)?;
        params.language = Whisper::lang_str(whisper.lang_id()).map(str::to_string);
    }
    let n_vad_segments = vad_segments.len();
    let mut result = TranscribeResult {
        segments: Vec::with_capacity(n_vad_segments),
    };

    for (index, vad_segment) in vad_segments.iter().copied().enumerate().skip(done) {
        if let Some(should_abort) = callbacks.should_abort.as_mut() {
            if should_abort() {
                return Err(Error::Aborted);
            }
        }

        let t0cs = vad_segment.start_centiseconds();
        let region = &samples[vad_segment.start_sample..vad_segment.end_sample];
        let mut decode = |window: &[f32]| {
            let mut engine_callbacks = FullCallbacks::default();
            if let Some(should_abort) = callbacks.should_abort.as_mut() {
                engine_callbacks.should_abort = Some(Box::new(&mut **should_abort));
            }
            params.carried_no_speech = carried_no_speech.take();
            let segments = whisper.full_stream(&params, window, &mut engine_callbacks)?;
            Ok::<_, Error>(segments.iter().map(|segment| convert(segment, vocab)).collect::<Vec<_>>())
        };
        let before = index.checked_sub(1).map(|before| vad_segments[before]);
        let mut decoded = Vec::new();
        if let Some(lone) = before.and_then(|before| Lone::after(before, vad_segment, samples)) {
            decoded = decode(&lone.audio)?;
            decoded = decoded.into_iter().filter_map(|segment| lone.keep(segment)).collect();
        }
        if decoded.is_empty() {
            decoded = decode(region)?;
        }

        for mut segment in decoded {
            segment.start += t0cs;
            segment.end += t0cs;
            for word in &mut segment.words {
                word.start += t0cs;
                word.end += t0cs;
            }
            if let Some(on_segment) = callbacks.on_segment.as_mut() {
                on_segment(segment.clone());
            }
            result.segments.push(segment);
        }

        if let Some(on_checkpoint) = callbacks.on_checkpoint.as_mut() {
            on_checkpoint(Checkpoint::Region {
                start_sample: vad_rs::RegionCheckpoint::after(&vad_segments, index, samples.len(), None).start_sample,
                last_frame: None,
                no_speech: whisper.leftover_no_speech(),
            });
        }
        if let Some(on_progress) = callbacks.on_progress.as_mut() {
            on_progress((vad_segment.end_sample * 100 / speech_end) as i32);
        }
    }

    Ok(result)
}

/// The first `limit` samples of speech, without the silence between the regions.
fn first_speech(samples: &[f32], regions: &[vad_rs::SpeechSegment], limit: usize) -> Vec<f32> {
    let speech = regions
        .iter()
        .flat_map(|region| &samples[region.start_sample..region.end_sample]);
    speech.take(limit).copied().collect()
}

/// Maps the historical `TranscribeOptions` onto the engine's `FullParams`,
/// mirroring the previous `full_params` over `whisper_full_default_params`.
fn full_params(options: &TranscribeOptions) -> FullParams {
    let mut params = FullParams {
        strategy: if !options.sampling_greedy && options.beam_size > 0 {
            SamplingStrategy::BeamSearch
        } else {
            SamplingStrategy::Greedy
        },
        ..FullParams::default()
    };
    params.print_special = options.verbose;
    params.detect_language = options.detect_language;
    params.translate = options.translate;
    // Token timestamps are computed on every run, so every segment carries its
    // words. They only annotate tokens: text, boundaries and times stay as they
    // were. Wrapping segments to `max_segment_len` is what a caller sees, so it
    // stays behind `word_timestamps`, and a length sent without it stays inert.
    params.token_timestamps = true;
    params.split_on_word = options.word_timestamps;

    if options.threads > 0 {
        params.n_threads = options.threads;
    }
    if options.max_text_ctx > 0 {
        params.n_max_text_ctx = options.max_text_ctx;
    }
    if options.word_timestamps && options.max_segment_len > 0 {
        params.max_len = options.max_segment_len;
    }
    if options.temperature > 0.0 {
        params.temperature = options.temperature;
    }
    // Older settings and API/CLI callers can exceed the decoder pool. Cap both
    // values: beam search also uses best_of during temperature fallback.
    if options.best_of > 0 {
        params.greedy_best_of = options.best_of.min(crate::state::MAX_DECODERS as i32);
    }
    if options.beam_size > 0 {
        params.beam_size = options.beam_size.min(crate::state::MAX_DECODERS as i32);
    }

    params.language = options.language.clone();
    params.initial_prompt = options.prompt.clone();
    params
}

/// Whether GGML's informational logging is forwarded to stderr.
/// Warnings and errors are always forwarded, whatever this is set to.
static VERBOSE: AtomicBool = AtomicBool::new(false);

pub fn set_verbose(verbose: bool) {
    VERBOSE.store(verbose, Ordering::Relaxed);
    install_abort_handler();
    unsafe { ffi::ggml_log_set(Some(ggml_log_callback), std::ptr::null_mut()) };
}

/// Registers the ggml abort hook so a `GGML_ASSERT` message reaches stderr
/// before the process dies. ggml calls `abort()` right after the hook
/// returns, so this only records the message.
pub(crate) fn install_abort_handler() {
    static INSTALLED: Once = Once::new();

    INSTALLED.call_once(|| {
        unsafe { ffi::ggml_set_abort_callback(Some(ggml_abort_callback)) };
    });
}

extern "C" fn ggml_log_callback(level: ffi::ggml_log_level, text: *const c_char, _user_data: *mut c_void) {
    if text.is_null() || !should_log(level) {
        return;
    }
    eprint!("{}", unsafe { CStr::from_ptr(text) }.to_string_lossy());
    let _ = std::io::stderr().flush();
}

/// Warnings and errors always get through; everything else needs `--verbose`.
/// A `CONT` line continues whichever line was logged before it, so it follows
/// the same decision.
fn should_log(level: ffi::ggml_log_level) -> bool {
    static LAST_LOGGED: AtomicBool = AtomicBool::new(false);

    let logged = match level {
        ffi::ggml_log_level_GGML_LOG_LEVEL_WARN | ffi::ggml_log_level_GGML_LOG_LEVEL_ERROR => true,
        ffi::ggml_log_level_GGML_LOG_LEVEL_CONT => LAST_LOGGED.load(Ordering::Relaxed),
        _ => VERBOSE.load(Ordering::Relaxed),
    };
    if level != ffi::ggml_log_level_GGML_LOG_LEVEL_CONT {
        LAST_LOGGED.store(logged, Ordering::Relaxed);
    }
    logged
}

/// GPU gating carried over from the previous implementation: Vulkan is only
/// attempted when the runtime library is present (Windows), and always
/// considered available elsewhere (macOS uses Metal).
#[cfg(windows)]
fn vulkan_available() -> bool {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryA;

    let handle = unsafe { LoadLibraryA(c"vulkan-1.dll".as_ptr().cast()) };
    if handle.is_null() {
        return false;
    }
    unsafe { FreeLibrary(handle) };
    true
}

#[cfg(not(windows))]
fn vulkan_available() -> bool {
    true
}

extern "C" fn ggml_abort_callback(message: *const c_char) {
    let message = if message.is_null() {
        "(no message)".to_string()
    } else {
        unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned()
    };
    // ggml aborts as soon as this returns, so the message has to be flushed now.
    eprintln!("ggml fatal error: {}", message.trim_end());
    let _ = std::io::stderr().flush();
    tracing::error!(target: "whisper_rs", "ggml fatal error: {}", message.trim_end());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_is_heard_in_speech_and_not_in_the_silence_after_a_first_word() {
        let samples = (0..100).map(|index| index as f32).collect::<Vec<_>>();
        let regions = [(1, 3), (50, 60), (90, 100)].map(|(start_sample, end_sample)| vad_rs::SpeechSegment {
            start_sample,
            end_sample,
        });
        assert_eq!(first_speech(&samples, &regions, 5), [1.0, 2.0, 50.0, 51.0, 52.0]);
        assert_eq!(first_speech(&samples, &regions, 1000).len(), 22);
    }

    #[test]
    fn decoder_options_are_capped_for_both_sampling_strategies() {
        for sampling_greedy in [true, false] {
            // Include a hidden oversized best_of with a valid visible beam_size.
            for (best_of, beam_size, expected_best_of, expected_beam_size) in [
                (10, 10, 8, 8),
                (9, 5, 8, 5),
                (5, 9, 5, 8),
                (8, 8, 8, 8),
                (1, 3, 1, 3),
                (i32::MAX, i32::MAX, 8, 8),
            ] {
                let params = full_params(&TranscribeOptions {
                    sampling_greedy,
                    best_of,
                    beam_size,
                    ..Default::default()
                });
                assert_eq!(params.greedy_best_of, expected_best_of);
                assert_eq!(params.beam_size, expected_beam_size);
                assert_eq!(
                    params.strategy,
                    if sampling_greedy {
                        SamplingStrategy::Greedy
                    } else {
                        SamplingStrategy::BeamSearch
                    }
                );
            }
        }
    }

    #[test]
    fn token_timestamps_are_always_on_but_wrapping_needs_word_timestamps() {
        // A segment length sent without word_timestamps is inert.
        let params = full_params(&TranscribeOptions {
            max_segment_len: 40,
            ..Default::default()
        });
        assert!(params.token_timestamps);
        assert_eq!(params.max_len, 0);
        assert!(!params.split_on_word);

        let params = full_params(&TranscribeOptions {
            word_timestamps: true,
            max_segment_len: 40,
            ..Default::default()
        });
        assert!(params.token_timestamps);
        assert_eq!(params.max_len, 40);
        assert!(params.split_on_word);

        // word_timestamps alone wraps nothing: max_len stays 0.
        let params = full_params(&TranscribeOptions {
            word_timestamps: true,
            ..Default::default()
        });
        assert!(params.token_timestamps);
        assert_eq!(params.max_len, 0);
    }

    #[test]
    fn non_positive_decoder_options_keep_engine_defaults() {
        let defaults = FullParams::default();
        for value in [0, -1] {
            let params = full_params(&TranscribeOptions {
                best_of: value,
                beam_size: value,
                ..Default::default()
            });
            assert_eq!(params.greedy_best_of, defaults.greedy_best_of);
            assert_eq!(params.beam_size, defaults.beam_size);
        }
    }
}
