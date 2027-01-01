use std::num::NonZeroUsize;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub speaker_id: usize,
}

#[cfg(feature = "diarize")]
pub fn diarize(model_path: &str, samples: &[f32], max_speakers: Option<NonZeroUsize>, no_gpu: bool) -> Vec<Segment> {
    // A session loaded on the CPU stays off the GPU here too: whatever made the
    // transcription model avoid the device applies to this one as well.
    match nemotron_diarize_rs::Diarizer::new_with(model_path, !no_gpu)
        .and_then(|diarizer| diarizer.with_max_speakers(max_speakers).diarize_samples(samples))
    {
        Ok(segments) => segments
            .into_iter()
            .map(|segment| Segment {
                start: segment.start,
                end: segment.end,
                speaker_id: segment.speaker_id,
            })
            .collect(),
        Err(err) => {
            tracing::warn!("diarization failed, skipping speakers: {err}");
            Vec::new()
        }
    }
}

#[cfg(not(feature = "diarize"))]
pub fn diarize(model_path: &str, _samples: &[f32], _max_speakers: Option<NonZeroUsize>, _no_gpu: bool) -> Vec<Segment> {
    tracing::warn!("diarization support is not enabled, skipping model: {model_path}");
    Vec::new()
}
