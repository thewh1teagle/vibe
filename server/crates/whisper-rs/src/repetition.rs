//! Guards against the decoder looping on a line it already produced (#1023).
//! Two things feed a loop: the looping window's own tokens, carried into the
//! next window's prompt, and a stretch of music or noise that decodes to the
//! same sentence window after window. Both guards only ever withhold: speech
//! that really repeats is kept.

use crate::vocab::Vocab;
use crate::TokenData;

/// Whether an accepted window may condition the next one. A window that needed
/// a hot temperature, or whose text is still more repetitive than the gate
/// allows after the whole ladder, is the start of a loop more often than not,
/// and the prompt is how a loop spreads. openai-whisper resets the prompt the
/// same way above temperature 0.5.
pub(crate) fn feeds_prompt(temperature: f32, compression_ratio: f32, compression_ratio_thold: f32, cutoff: f32) -> bool {
    temperature < cutoff && !(compression_ratio_thold > 0.0 && compression_ratio > compression_ratio_thold)
}

/// The window's text for comparison: text tokens only, lower-cased, with
/// punctuation dropped and runs of whitespace collapsed, so "Thank you." and
/// " thank you" are the same line.
pub(crate) fn normalized_text(vocab: &Vocab, tokens: &[TokenData]) -> String {
    let mut bytes = Vec::new();
    for token in tokens.iter().filter(|token| token.id < vocab.token_eot) {
        bytes.extend_from_slice(vocab.token_bytes(token.id));
    }
    normalize(&String::from_utf8_lossy(&bytes))
}

fn normalize(text: &str) -> String {
    let words = text
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Emit the window.
    Keep,
    /// Decode it once more, from the base temperature and without history.
    Retry,
    /// Emit nothing for it: the same line again, over audio the model itself
    /// rates as probably not speech.
    Drop,
}

/// Remembers the last emitted window's text and judges the next against it.
#[derive(Debug, Default)]
pub(crate) struct RepeatGuard {
    previous: String,
}

impl RepeatGuard {
    /// `fresh` says the window was already decoded without history (a retry, or
    /// a request with no context), so decoding it again would change nothing.
    /// Equal text alone never drops a window: a speaker may say the same thing
    /// twice, and then the no-speech probability is low.
    pub(crate) fn judge(&self, text: &str, fresh: bool, no_speech_prob: f32, no_speech_thold: f32) -> Verdict {
        if !self.repeats(text) {
            Verdict::Keep
        } else if !fresh {
            Verdict::Retry
        } else if no_speech_prob > no_speech_thold {
            Verdict::Drop
        } else {
            Verdict::Keep
        }
    }

    pub(crate) fn previous(&self) -> &str {
        &self.previous
    }

    pub(crate) fn repeats(&self, text: &str) -> bool {
        !text.is_empty() && text == self.previous
    }

    /// Records an emitted window. A dropped or silent one leaves the memory
    /// alone, so a loop over a long silence is caught on every window.
    pub(crate) fn emitted(&mut self, text: String) {
        if !text.is_empty() {
            self.previous = text;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUTOFF: f32 = 0.5;
    const NO_SPEECH: f32 = 0.6;

    /// A multilingual vocabulary holding only `words`; ids past them are the
    /// synthesized specials and timestamps.
    fn vocab(words: &[&str]) -> Vocab {
        Vocab::new(words.iter().map(|word| word.as_bytes().to_vec()).collect(), 51865)
    }

    fn token(id: i32) -> TokenData {
        TokenData {
            id,
            tid: 0,
            p: 1.0,
            plog: 0.0,
            pt: 0.0,
            ptsum: 0.0,
            t0: -1,
            t1: -1,
            vlen: 0.0,
        }
    }

    /// `<|0.00|> words... <|t|>` the way a decoded window arrives.
    fn window(vocab: &Vocab, ids: &[i32]) -> Vec<TokenData> {
        let mut tokens = vec![token(vocab.token_beg + 1)];
        tokens.extend(ids.iter().map(|&id| token(id)));
        tokens.push(token(vocab.token_beg + 100));
        tokens
    }

    #[test]
    fn a_hot_or_repetitive_window_does_not_feed_the_prompt() {
        assert!(feeds_prompt(0.0, 1.3, 2.4, CUTOFF));
        assert!(feeds_prompt(0.4, 2.4, 2.4, CUTOFF));
        // Accepted only after the ladder climbed past the cutoff.
        assert!(!feeds_prompt(0.6, 1.3, 2.4, CUTOFF));
        assert!(!feeds_prompt(1.0, 1.3, 2.4, CUTOFF));
        // The last temperature is accepted whatever it produced; a loop must not travel on.
        assert!(!feeds_prompt(0.0, 6.1, 2.4, CUTOFF));
        // The gate switched off leaves the temperature rule only.
        assert!(feeds_prompt(0.0, 6.1, 0.0, CUTOFF));
    }

    #[test]
    fn a_looping_token_stream_is_kept_out_of_the_prompt() {
        let vocab = vocab(&[" I", " can't", " wait", " till", " tomorrow", ",", " baby", "."]);
        let line = [0, 1, 2, 3, 4, 5, 6, 7];
        let looped = window(&vocab, &line.repeat(6));
        let ratio = crate::compression::window_compression_ratio(&vocab, &looped);
        assert!(ratio > 2.4, "ratio {ratio}");
        assert!(!feeds_prompt(0.0, ratio, 2.4, CUTOFF));

        let once = window(&vocab, &line);
        let ratio = crate::compression::window_compression_ratio(&vocab, &once);
        assert!(feeds_prompt(0.0, ratio, 2.4, CUTOFF), "ratio {ratio}");
    }

    #[test]
    fn text_is_compared_without_case_punctuation_or_timestamps() {
        let vocab = vocab(&[" Thank", " you", ".", " thank", "  you", "!", " very"]);
        let first = normalized_text(&vocab, &window(&vocab, &[0, 1, 2]));
        assert_eq!(first, "thank you");
        assert_eq!(normalized_text(&vocab, &window(&vocab, &[3, 4, 5])), first);
        assert_ne!(normalized_text(&vocab, &window(&vocab, &[0, 1, 6])), first);
        // Timestamps and specials alone are no text at all.
        assert_eq!(normalized_text(&vocab, &window(&vocab, &[])), "");
        assert_eq!(normalize("Спасибо,  ВАМ."), "спасибо вам");
    }

    #[test]
    fn a_repeated_window_is_retried_then_dropped_only_over_non_speech() {
        let vocab = vocab(&[" Thank", " you", ".", " Next", " slide"]);
        let thanks = window(&vocab, &[0, 1, 2]);
        let mut guard = RepeatGuard::default();

        // Nothing came before: emitted as it is.
        let text = normalized_text(&vocab, &thanks);
        assert_eq!(guard.judge(&text, false, 0.9, NO_SPEECH), Verdict::Keep);
        guard.emitted(text.clone());

        // The same line again, decoded with history: once more without it.
        assert_eq!(guard.judge(&text, false, 0.9, NO_SPEECH), Verdict::Retry);
        // Still the same line and the model doubts there is speech: a loop.
        assert_eq!(guard.judge(&text, true, 0.9, NO_SPEECH), Verdict::Drop);
        // The drop leaves the memory alone, so the next window is caught too.
        assert_eq!(guard.judge(&text, false, 0.95, NO_SPEECH), Verdict::Retry);
        assert_eq!(guard.judge(&text, true, 0.95, NO_SPEECH), Verdict::Drop);

        // The retry produced something else: that is what gets emitted.
        let other = normalized_text(&vocab, &window(&vocab, &[3, 4]));
        assert_eq!(guard.judge(&other, true, 0.9, NO_SPEECH), Verdict::Keep);
    }

    #[test]
    fn speech_that_really_repeats_is_kept() {
        let vocab = vocab(&[" Thank", " you", "."]);
        let text = normalized_text(&vocab, &window(&vocab, &[0, 1, 2]));
        let mut guard = RepeatGuard::default();
        guard.emitted(text.clone());
        // Identical after the retry too, but clearly speech: never deleted on equality alone.
        assert_eq!(guard.judge(&text, false, 0.05, NO_SPEECH), Verdict::Retry);
        assert_eq!(guard.judge(&text, true, 0.05, NO_SPEECH), Verdict::Keep);
        assert_eq!(guard.judge(&text, true, NO_SPEECH, NO_SPEECH), Verdict::Keep);
    }

    #[test]
    fn empty_windows_never_count_as_a_repeat() {
        let mut guard = RepeatGuard::default();
        assert_eq!(guard.judge("", false, 0.99, NO_SPEECH), Verdict::Keep);
        guard.emitted("hello there".into());
        guard.emitted(String::new());
        assert!(guard.repeats("hello there"));
        assert_eq!(guard.judge("", true, 0.99, NO_SPEECH), Verdict::Keep);
    }
}
