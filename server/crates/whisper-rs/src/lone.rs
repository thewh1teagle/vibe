//! Regions with next to no speech in them: a "yes" between two long silences. Given such a word
//! and nothing else, Whisper guesses, and often writes "thank you". It is decoded together with
//! the end of the speech before it, and only the segments that begin after that are kept.

use vad_rs::SpeechSegment;

use crate::mel::SAMPLE_RATE;
use crate::Segment;

/// A region shorter than this is not decoded on its own.
const SHORT: usize = 2 * SAMPLE_RATE;
/// How much of the speech before it is given along.
const LEAD: usize = 10 * SAMPLE_RATE;
/// How much of the silence between them is left: a pause that Whisper ends a segment at.
const PAUSE: usize = SAMPLE_RATE;

pub(crate) struct Lone {
    pub audio: Vec<f32>,
    /// Where the region begins in `audio`, and the middle of the pause before it, in centiseconds.
    start: i64,
    seam: i64,
}

impl Lone {
    /// `None` if `region` holds enough speech to stand on its own.
    pub fn after(before: SpeechSegment, region: SpeechSegment, samples: &[f32]) -> Option<Self> {
        if region.end_sample - region.start_sample >= SHORT {
            return None;
        }
        let silence = region.start_sample.saturating_sub(before.end_sample);
        let half = silence.min(PAUSE) / 2;
        let from = before.start_sample.max(before.end_sample.saturating_sub(LEAD));
        // The pause is the recording's own background from both ends of the silence.
        let mut audio = samples[from..before.end_sample + half].to_vec();
        let seam = centiseconds(audio.len());
        audio.extend_from_slice(&samples[region.start_sample - half..region.end_sample]);
        let start = centiseconds(audio.len() - (region.end_sample - region.start_sample));
        Some(Self { audio, start, seam })
    }

    /// `segment` timed from the region's start, or `None` if it began in the speech before it.
    /// A segment over both is not split: its word times are too rough to tell whose word it is.
    pub fn keep(&self, segment: Segment) -> Option<Segment> {
        (segment.start >= self.seam).then(|| self.shift(segment))
    }

    fn shift(&self, mut segment: Segment) -> Segment {
        let shift = |time: i64| (time - self.start).max(0);
        segment.start = shift(segment.start);
        segment.end = shift(segment.end);
        for word in &mut segment.words {
            word.start = shift(word.start);
            word.end = shift(word.end);
        }
        segment
    }
}

fn centiseconds(samples: usize) -> i64 {
    (samples * 100 / SAMPLE_RATE) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Word;

    fn region(start: f32, end: f32) -> SpeechSegment {
        SpeechSegment {
            start_sample: (start * SAMPLE_RATE as f32) as usize,
            end_sample: (end * SAMPLE_RATE as f32) as usize,
        }
    }

    fn segment(words: &[(i64, i64, &str)]) -> Segment {
        Segment {
            start: words[0].0,
            end: words[words.len() - 1].1,
            text: words.iter().map(|word| word.2).collect(),
            no_speech_prob: 0.0,
            words: words
                .iter()
                .map(|&(start, end, text)| Word {
                    start,
                    end,
                    text: text.into(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_lone_word_is_heard_after_the_end_of_the_speech_before_it() {
        // Every sample says which second it is from.
        let samples = (0..60 * SAMPLE_RATE)
            .map(|index| (index / SAMPLE_RATE) as f32)
            .collect::<Vec<_>>();
        let before = region(1.0, 30.0);
        assert!(Lone::after(before, region(40.0, 42.0), &samples).is_none());

        let lone = Lone::after(before, region(40.0, 41.0), &samples).unwrap();
        // 20-30 s, half a second of silence from each side, and the word.
        assert_eq!(lone.audio.len(), 12 * SAMPLE_RATE);
        assert_eq!((lone.audio[0], lone.seam, lone.start), (20.0, 1050, 1100));
        let at = |second: f32| lone.audio[(second * SAMPLE_RATE as f32) as usize];
        assert_eq!((at(10.2), at(10.7), at(11.5)), (30.0, 39.0, 40.0));
        // Less speech before it than that, right at the start of the recording.
        let lone = Lone::after(region(0.0, 1.0), region(40.0, 41.0), &samples).unwrap();
        assert_eq!((lone.seam, lone.start), (150, 200));
    }

    #[test]
    fn only_what_was_said_in_the_region_is_kept() {
        let samples = vec![0.0; 60 * SAMPLE_RATE];
        let lone = Lone::after(region(1.0, 30.0), region(40.0, 41.0), &samples).unwrap();
        assert!(lone.keep(segment(&[(100, 200, " See"), (900, 1000, " you.")])).is_none());

        let kept = lone.keep(segment(&[(1095, 1150, " Yes.")])).unwrap();
        assert_eq!((kept.start, kept.end, kept.text.as_str()), (0, 50, " Yes."));
        assert_eq!((kept.words[0].start, kept.words[0].end), (0, 50));

        // One segment over both sides says nothing sure about the word.
        assert!(lone.keep(segment(&[(900, 1000, " you."), (1110, 1160, " Yes.")])).is_none());
    }
}
