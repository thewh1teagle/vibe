//! Per-frame speaker probabilities to speech segments (`extract_speaker_dict`).

use std::num::NonZeroUsize;

use crate::limit;

/// One speaker's contiguous speech. Overlapping speech gives overlapping segments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    /// Seconds.
    pub start: f64,
    /// Seconds.
    pub end: f64,
    /// Speakers are numbered in order of first arrival.
    pub speaker_id: usize,
}

/// A [`Segment`] still counted in frames, `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub start: usize,
    pub end: usize,
    pub speaker: usize,
}

/// Thresholds `probs` (`[frames, speakers]`) per speaker; frames from `num_valid` on are padding.
/// With `max_speakers`, the speech of everyone past that many goes to those who talked the most.
pub(crate) fn extract(
    probs: &[f32],
    speakers: usize,
    num_valid: usize,
    frame_seconds: f64,
    threshold: f32,
    max_speakers: Option<NonZeroUsize>,
) -> Vec<Segment> {
    let mut runs = active_runs(probs, speakers, num_valid, threshold);
    if let Some(max) = max_speakers {
        runs = limit::to_most_active(runs, probs, speakers, threshold, max);
    }
    runs.into_iter()
        .map(|run| Segment {
            start: run.start as f64 * frame_seconds,
            end: run.end as f64 * frame_seconds,
            speaker_id: run.speaker,
        })
        .collect()
}

fn active_runs(probs: &[f32], speakers: usize, num_valid: usize, threshold: f32) -> Vec<Run> {
    let frames = (probs.len() / speakers).min(num_valid);
    let mut runs = Vec::new();
    for speaker in 0..speakers {
        let mut start = None;
        for frame in 0..=frames {
            let active = frame < frames && probs[frame * speakers + speaker] > threshold;
            match (active, start) {
                (true, None) => start = Some(frame),
                (false, Some(begin)) => {
                    runs.push(Run {
                        start: begin,
                        end: frame,
                        speaker,
                    });
                    start = None;
                }
                _ => {}
            }
        }
    }
    runs.sort_by_key(|run| (run.start, run.speaker));
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_runs_per_speaker() {
        // 2 speakers, 5 frames.
        let probs = [0.9, 0.1, 0.9, 0.1, 0.1, 0.8, 0.1, 0.8, 0.9, 0.9];
        let segments = extract(&probs, 2, 5, 0.01, 0.5, None);
        let spans = segments
            .iter()
            .map(|s| (s.speaker_id, (s.start * 100.0).round(), (s.end * 100.0).round()))
            .collect::<Vec<_>>();
        assert_eq!(spans, [(0, 0.0, 2.0), (1, 2.0, 5.0), (0, 4.0, 5.0)]);
    }

    #[test]
    fn padding_frames_are_ignored() {
        let probs = [0.9, 0.9, 0.9];
        let segments = extract(&probs, 1, 2, 0.01, 0.5, None);
        assert_eq!(segments.len(), 1);
        assert!((segments[0].end - 0.02).abs() < 1e-9);
    }
}
