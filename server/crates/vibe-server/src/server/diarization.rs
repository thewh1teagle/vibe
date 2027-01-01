use std::num::NonZeroUsize;

use crate::audio::OutOfMemory;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub speaker_id: usize,
}

/// Who speaks when. Running out of memory is the file's failure: a transcript that quietly
/// lacks the speakers it was asked for looks finished. Once `cancel` returns true it stops early
/// with nothing: the caller holds the model all along, and the next request is waiting for it.
#[cfg(feature = "diarize")]
pub fn diarize(
    model_path: &str,
    samples: &[f32],
    max_speakers: Option<NonZeroUsize>,
    no_gpu: bool,
    cancel: &dyn Fn() -> bool,
) -> Result<Vec<Segment>, OutOfMemory> {
    // A session loaded on the CPU stays off the GPU here too: whatever made the
    // transcription model avoid the device applies to this one as well.
    let result = nemotron_diarize_rs::Diarizer::new_with(model_path, !no_gpu).and_then(|diarizer| {
        diarizer
            .with_max_speakers(max_speakers)
            .diarize_samples_cancellable(samples, cancel)
    });
    outcome(result, samples.len())
}

#[cfg(feature = "diarize")]
fn outcome(
    result: nemotron_diarize_rs::Result<Vec<nemotron_diarize_rs::Segment>>,
    samples: usize,
) -> Result<Vec<Segment>, OutOfMemory> {
    match result {
        Ok(segments) => Ok(segments
            .into_iter()
            .map(|segment| Segment {
                start: segment.start,
                end: segment.end,
                speaker_id: segment.speaker_id,
            })
            .collect()),
        Err(nemotron_diarize_rs::Error::OutOfMemory) => Err(OutOfMemory { samples }),
        Err(nemotron_diarize_rs::Error::Cancelled) => Ok(Vec::new()),
        Err(err) => {
            tracing::warn!("diarization failed, skipping speakers: {err}");
            Ok(Vec::new())
        }
    }
}

#[cfg(not(feature = "diarize"))]
pub fn diarize(
    model_path: &str,
    _samples: &[f32],
    _max_speakers: Option<NonZeroUsize>,
    _no_gpu: bool,
    _cancel: &dyn Fn() -> bool,
) -> Result<Vec<Segment>, OutOfMemory> {
    tracing::warn!("diarization support is not enabled, skipping model: {model_path}");
    Ok(Vec::new())
}

#[cfg(all(test, feature = "diarize"))]
mod tests {
    use super::*;
    use nemotron_diarize_rs::Error;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn only_running_out_of_memory_fails_the_file() {
        let error = outcome(Err(Error::OutOfMemory), 86_400_000).unwrap_err();
        let (_, code, _) = crate::server::transcription::audio_error(&error.into());
        assert_eq!(code, "out_of_memory");
        assert!(outcome(Err(Error::Load("model.gguf".into())), 16_000).unwrap().is_empty());
    }

    /// A cancelled request kept the model until the whole file was diarized, and the next one
    /// was turned away as busy. The model is not in the repository.
    #[test]
    #[ignore = "needs the diarization model; set VIBE_TEST_DIARIZE_MODEL"]
    fn a_cancelled_diarization_stops_at_the_next_chunk() {
        let model = std::env::var("VIBE_TEST_DIARIZE_MODEL").expect("set VIBE_TEST_DIARIZE_MODEL");
        let samples: Vec<f32> = (0..16_000 * 600).map(|i| (i as f32 * 0.05).sin() * 0.2).collect();
        let polls = AtomicUsize::new(0);
        let segments = diarize(&model, &samples, None, true, &|| polls.fetch_add(1, Ordering::SeqCst) >= 1).unwrap();
        assert!(segments.is_empty());
        assert_eq!(
            polls.load(Ordering::SeqCst),
            2,
            "asked again after the chunk that was cancelled"
        );
    }
}
