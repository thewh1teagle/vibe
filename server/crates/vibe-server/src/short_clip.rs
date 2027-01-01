//! Clips too short for the GGUF engines: followed by silence on the way in, and their times
//! brought back inside the clip on the way out.

use whisper_rs::{Segment, StreamCallbacks, TranscribeResult};

const SAMPLE_RATE: usize = 16_000;

/// The least audio the GGUF engines are given: 1 s. A single word cut close is shorter, and
/// ending right on it they drop the word or its last letters.
const MIN_SAMPLES: usize = SAMPLE_RATE;

/// The shortest span, in centiseconds, left to a word heard in the padding: an encoder frame.
const MIN_SPAN_CS: i64 = 8;

pub struct ShortClip {
    pub padded: Vec<f32>,
    /// Where the clip itself ends, in centiseconds.
    end: i64,
}

impl ShortClip {
    /// `None` if `samples` need no padding.
    pub fn pad(samples: &[f32]) -> Option<Self> {
        if samples.is_empty() || samples.len() >= MIN_SAMPLES {
            return None;
        }
        let mut padded = samples.to_vec();
        padded.resize(MIN_SAMPLES, 0.0);
        Some(Self {
            padded,
            end: (samples.len() * 100 / SAMPLE_RATE) as i64,
        })
    }

    /// Callbacks for one pass over the clip, lent so that a second pass can have them too.
    pub fn trim_callbacks<'a>(&self, callbacks: &'a mut StreamCallbacks<'_>) -> StreamCallbacks<'a> {
        let end = self.end;
        let mut lent = StreamCallbacks::default();
        if let Some(on_progress) = callbacks.on_progress.as_mut() {
            lent.on_progress = Some(Box::new(on_progress));
        }
        if let Some(on_segment) = callbacks.on_segment.as_mut() {
            lent.on_segment = Some(Box::new(move |segment| on_segment(trim(segment, end))));
        }
        if let Some(should_abort) = callbacks.should_abort.as_mut() {
            lent.should_abort = Some(Box::new(should_abort));
        }
        lent
    }

    pub fn trim(&self, mut result: TranscribeResult) -> TranscribeResult {
        result.segments = result.segments.into_iter().map(|segment| trim(segment, self.end)).collect();
        result
    }
}

/// The engines emit a token some frames after its sound, so the last word can end, or even
/// start, in the padding.
fn trim(mut segment: Segment, clip_end: i64) -> Segment {
    let last_start = (clip_end - MIN_SPAN_CS).max(0);
    segment.start = segment.start.min(last_start);
    segment.end = segment.end.min(clip_end);
    for word in &mut segment.words {
        word.start = word.start.min(last_start);
        word.end = word.end.min(clip_end);
    }
    segment
}

#[cfg(test)]
mod tests {
    use super::*;
    use whisper_rs::Word;

    #[test]
    fn only_clips_under_a_second_are_padded() {
        let padded = ShortClip::pad(&[0.5; 7_000]).unwrap().padded;
        assert_eq!(padded.len(), MIN_SAMPLES);
        assert!(padded[..7_000].iter().all(|&sample| sample == 0.5));
        assert!(padded[7_000..].iter().all(|&sample| sample == 0.0));
        for length in [0, MIN_SAMPLES, MIN_SAMPLES + 1] {
            assert!(ShortClip::pad(&vec![0.5; length]).is_none());
        }
    }

    #[test]
    fn times_stay_within_the_clip_streamed_or_not() {
        let word = |start, end| Word {
            start,
            end,
            text: " word".into(),
        };
        let segment = Segment {
            start: 8,
            end: 72,
            text: "word word word".into(),
            no_speech_prob: 0.0,
            words: vec![word(8, 16), word(16, 40), word(48, 72)],
        };
        let clip = ShortClip::pad(&[0.5; 4_800]).unwrap();

        let mut streamed = Vec::new();
        let mut callbacks = StreamCallbacks {
            on_segment: Some(Box::new(|segment| streamed.push(segment))),
            ..StreamCallbacks::default()
        };
        clip.trim_callbacks(&mut callbacks).on_segment.unwrap()(segment.clone());
        drop(callbacks);
        let result = clip.trim(TranscribeResult { segments: vec![segment] });

        for segment in streamed.iter().chain(&result.segments) {
            assert_eq!((segment.start, segment.end), (8, 30));
            // The last word was heard wholly in the padding.
            assert_eq!(segment.words, [word(8, 16), word(16, 30), word(22, 30)]);
        }
        assert_eq!((streamed.len(), result.segments.len()), (1, 1));
    }
}
