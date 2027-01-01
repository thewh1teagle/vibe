use crate::audio::OutOfMemory;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub speaker_id: usize,
}

/// Who speaks when. Running out of memory is the file's failure: a transcript that quietly
/// lacks the speakers it was asked for looks finished.
#[cfg(feature = "diarize")]
pub fn diarize(model_path: &str, samples: &[f32], no_gpu: bool) -> Result<Vec<Segment>, OutOfMemory> {
    // A session loaded on the CPU stays off the GPU here too: whatever made the
    // transcription model avoid the device applies to this one as well.
    let result =
        nemotron_diarize_rs::Diarizer::new_with(model_path, !no_gpu).and_then(|mut diarizer| diarizer.diarize_samples(samples));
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
        Err(err) => {
            tracing::warn!("diarization failed, skipping speakers: {err}");
            Ok(Vec::new())
        }
    }
}

#[cfg(not(feature = "diarize"))]
pub fn diarize(model_path: &str, _samples: &[f32], _no_gpu: bool) -> Result<Vec<Segment>, OutOfMemory> {
    tracing::warn!("diarization support is not enabled, skipping model: {model_path}");
    Ok(Vec::new())
}

#[cfg(all(test, feature = "diarize"))]
mod tests {
    use super::*;
    use nemotron_diarize_rs::Error;

    #[test]
    fn only_running_out_of_memory_fails_the_file() {
        let error = outcome(Err(Error::OutOfMemory), 86_400_000).unwrap_err();
        let (_, code, _) = crate::server::transcription::audio_error(&error.into());
        assert_eq!(code, "out_of_memory");
        assert!(outcome(Err(Error::Load("model.gguf".into())), 16_000).unwrap().is_empty());
    }
}
