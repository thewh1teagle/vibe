//! Picking a transcription up where an earlier run stopped.

#[cfg(feature = "ffi")]
use crate::{repetition::RepeatGuard, sampling::no_speech_prob, state::State, vocab::Vocab, Error};

/// Everything one step of a run hands to the next, taken between two steps. A run continued from
/// it decodes what an uninterrupted run would have decoded: it is not an approximation.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Checkpoint {
    /// Whisper's sliding window.
    Window(WindowCheckpoint),
    /// Engines, and Whisper with stable timestamps, that decode each VAD region on its own.
    Region {
        start_sample: usize,
        last_frame: Option<usize>,
        /// As in `WindowCheckpoint`; only Whisper has one.
        no_speech: Option<f32>,
    },
}

impl Checkpoint {
    /// Where the next step starts, in centiseconds.
    pub fn centiseconds(&self) -> i64 {
        match self {
            Self::Window(window) => i64::from(window.seek),
            Self::Region { start_sample, .. } => *start_sample as i64 * 100 / 16_000,
        }
    }
}

#[cfg(feature = "ffi")]
impl From<vad_rs::RegionCheckpoint> for Checkpoint {
    fn from(region: vad_rs::RegionCheckpoint) -> Self {
        Self::Region {
            start_sample: region.start_sample,
            last_frame: region.last_frame,
            no_speech: None,
        }
    }
}

#[cfg(feature = "ffi")]
impl TryFrom<Checkpoint> for vad_rs::RegionCheckpoint {
    type Error = Error;

    fn try_from(checkpoint: Checkpoint) -> Result<Self, Error> {
        match checkpoint {
            Checkpoint::Region {
                start_sample,
                last_frame,
                ..
            } => Ok(Self {
                start_sample,
                last_frame,
            }),
            Checkpoint::Window(_) => Err(Error::Checkpoint),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WindowCheckpoint {
    /// Start of the next window, in centiseconds.
    pub(crate) seek: i32,
    /// The text tokens that condition the next window.
    pub(crate) prompt: Vec<i32>,
    /// The last emitted window's text, which the repetition guard compares against.
    pub(crate) previous: String,
    /// The word-timing allocator: `t_beg`, `t_last`, `tid_last`.
    pub(crate) timing: (i64, i64, i32),
    /// How many numbers each decoder's generator has drawn.
    pub(crate) draws: Vec<u64>,
    /// What the next window reads as its no-speech probability; see `sampling::no_speech_prob`.
    pub(crate) no_speech: Option<f32>,
}

/// More draws than days of audio need; a larger count is not one of ours.
#[cfg(feature = "ffi")]
const MAX_DRAWS: u64 = 100_000_000;

#[cfg(feature = "ffi")]
impl WindowCheckpoint {
    pub(crate) fn take(state: &State, guard: &RepeatGuard, seek: i32, vocab: &Vocab) -> Self {
        Self {
            seek,
            prompt: state.prompt_past1.clone(),
            previous: guard.previous().to_owned(),
            timing: (state.t_beg, state.t_last, state.tid_last),
            draws: state.decoders.iter().map(|decoder| decoder.rng.draws()).collect(),
            no_speech: (!state.logits.is_empty()).then(|| no_speech_prob(&state.logits, vocab)),
        }
    }

    /// Puts a freshly started run in this state and returns where it goes on.
    pub(crate) fn restore(&self, state: &mut State, guard: &mut RepeatGuard, n_vocab: i32) -> Result<i32, Error> {
        let valid = self.seek >= 0
            && self.draws.len() == state.decoders.len()
            && self.draws.iter().all(|&draws| draws <= MAX_DRAWS)
            && self.prompt.iter().all(|token| (0..n_vocab).contains(token));
        if !valid {
            return Err(Error::Checkpoint);
        }
        state.prompt_past1 = self.prompt.clone();
        (state.t_beg, state.t_last, state.tid_last) = self.timing;
        for (decoder, &draws) in state.decoders.iter_mut().zip(&self.draws) {
            decoder.rng.skip(draws);
        }
        guard.emitted(self.previous.clone());
        Ok(self.seek)
    }
}

#[cfg(all(test, feature = "ffi"))]
mod tests {
    use crate::state::Rng;

    #[test]
    fn a_generator_goes_on_from_its_draw_count() {
        let mut whole = Rng::new(3);
        for _ in 0..1_000 {
            whole.next_f64();
        }
        let mut continued = Rng::new(3);
        continued.skip(whole.draws());
        assert_eq!(continued.draws(), 1_000);
        for _ in 0..1_000 {
            assert_eq!(whole.next_f64().to_bits(), continued.next_f64().to_bits());
        }
    }
}
