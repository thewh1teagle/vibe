//! Searches over TinyASR's transducer head: greedy and beam, for models that
//! predict token durations (TDT) and for those that do not (RNN-T).
//!
//! Rewritten for this crate after TinyASR, https://github.com/dkaraush/tinyasr
//! (Apache-2.0, see `LICENSE-TINYASR`).

use std::sync::Arc;

use rayon::prelude::*;

use crate::hybrid::{Hybrid, Language, State, BLANK};
use crate::Token;

pub(crate) const BEAM: usize = 4;
/// Tokens of no duration on one frame before the search is moved on.
const MAX_STILL_TOKENS: usize = 5;
/// Tokens per frame of the greedy RNN-T search.
const MAX_SYMBOLS: usize = 3;

#[derive(Clone)]
struct Hypothesis {
    state: Arc<State>,
    score: f32,
    tokens: Vec<Token>,
    /// The last token is not in `state` yet: only survivors are advanced.
    pending: bool,
}

/// Decodes `encoder`, `[frames][encoder dim]`.
pub(crate) fn decode(model: &Hybrid, language: &Language, encoder: &[f32], beam: usize) -> Vec<Token> {
    let frames = model.project_encoder(encoder);
    if frames.is_empty() {
        return Vec::new();
    }
    let timed = model.duration.is_some();
    let greedy = if timed {
        greedy_tdt(model, language, &frames)
    } else {
        greedy_rnnt(model, language, &frames)
    };
    if beam <= 1 {
        return greedy;
    }
    let best = if timed {
        beam_tdt(model, language, &frames, beam)
    } else {
        beam_rnnt(model, language, &frames, beam)
    };
    // The beam compares whole texts, and on a clip it is unsure of writing
    // nothing can beat every single spelling.
    if best.len() * 2 < greedy.len() {
        greedy
    } else {
        best
    }
}

fn token(id: u32, frame: usize) -> Token {
    Token {
        id,
        frame,
        duration_frames: 1,
    }
}

/// Index of the first maximum from `start` on.
fn argmax(scores: &[f32], start: usize) -> usize {
    (start..scores.len()).fold(start, |best, index| if scores[index] > scores[best] { index } else { best })
}

fn greedy_tdt(model: &Hybrid, language: &Language, frames: &[Vec<f32>]) -> Vec<Token> {
    let mut state = model.start(language);
    let mut tokens = Vec::new();
    let (mut frame, mut still) = (0, 0);
    while frame < frames.len() {
        let (pieces, durations) = model.join(&frames[frame], &state, language);
        let id = language.pieces[argmax(&pieces, 0)];
        if id == BLANK {
            frame += argmax(&durations, 1);
            still = 0;
            continue;
        }
        tokens.push(token(id, frame));
        model.advance(&mut state, id, language);
        let duration = argmax(&durations, 0);
        still = if duration == 0 { still + 1 } else { 0 };
        frame += duration;
        if still == MAX_STILL_TOKENS {
            frame += 1;
            still = 0;
        }
    }
    tokens
}

fn greedy_rnnt(model: &Hybrid, language: &Language, frames: &[Vec<f32>]) -> Vec<Token> {
    let mut state = model.start(language);
    let mut tokens = Vec::new();
    for (frame, encoded) in frames.iter().enumerate() {
        for _ in 0..MAX_SYMBOLS {
            let id = language.pieces[argmax(&model.join(encoded, &state, language).0, 0)];
            if id == BLANK {
                break;
            }
            tokens.push(token(id, frame));
            model.advance(&mut state, id, language);
        }
    }
    tokens
}

fn log_softmax(scores: &mut [f32]) {
    let peak = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let total = scores.iter().map(|score| (score - peak).exp()).sum::<f32>().ln();
    scores.iter_mut().for_each(|score| *score = *score - peak - total);
}

/// The `count` best of `candidates`, best first, earlier ones winning ties.
fn top<T: Copy>(candidates: impl Iterator<Item = (f32, T)>, count: usize) -> Vec<(f32, T)> {
    let mut best: Vec<(f32, T)> = Vec::with_capacity(count + 1);
    for candidate in candidates {
        if best.len() == count && best.last().is_some_and(|last| candidate.0 <= last.0) {
            continue;
        }
        let at = best.partition_point(|other| other.0 >= candidate.0);
        best.insert(at, candidate);
        best.truncate(count);
    }
    best
}

/// Adds `hypothesis`, joining it with one that has the same text.
fn merge(list: &mut Vec<Hypothesis>, hypothesis: Hypothesis) {
    let same = |other: &&mut Hypothesis| {
        other.tokens.len() == hypothesis.tokens.len() && other.tokens.iter().zip(&hypothesis.tokens).all(|(a, b)| a.id == b.id)
    };
    if let Some(other) = list.iter_mut().find(same) {
        let (high, low) = (other.score.max(hypothesis.score), other.score.min(hypothesis.score));
        other.score = high + (low - high).exp().ln_1p();
    } else {
        list.push(hypothesis);
    }
}

fn settle(model: &Hybrid, language: &Language, hypothesis: &mut Hypothesis) {
    if std::mem::take(&mut hypothesis.pending) {
        if let Some(last) = hypothesis.tokens.last() {
            model.advance(Arc::make_mut(&mut hypothesis.state), last.id, language);
        }
    }
}

/// Brings every hypothesis up to date, then scores its next piece and duration on one frame.
fn score(model: &Hybrid, language: &Language, frame: &[f32], current: &mut [Hypothesis]) -> Vec<(Vec<f32>, Vec<f32>)> {
    let one = |hypothesis: &mut Hypothesis| {
        settle(model, language, hypothesis);
        let (mut pieces, mut durations) = model.join(frame, &hypothesis.state, language);
        log_softmax(&mut pieces);
        log_softmax(&mut durations);
        (pieces, durations)
    };
    match current {
        [only] => vec![one(only)],
        _ => current.par_iter_mut().map(one).collect(),
    }
}

fn extend(from: &Hypothesis, score: f32, id: u32, frame: usize) -> Hypothesis {
    let mut next = from.clone();
    next.score = score;
    if id != BLANK {
        next.tokens.push(token(id, frame));
        next.pending = true;
    }
    next
}

fn first(model: &Hybrid, language: &Language) -> Vec<Hypothesis> {
    vec![Hypothesis {
        state: Arc::new(model.start(language)),
        score: 0.0,
        tokens: Vec::new(),
        pending: false,
    }]
}

fn best(hypotheses: Vec<Hypothesis>) -> Vec<Token> {
    let best = hypotheses.into_iter().max_by(|a, b| a.score.total_cmp(&b.score));
    best.map(|hypothesis| hypothesis.tokens).unwrap_or_default()
}

/// Hypotheses wait at the frame their last token's duration took them to.
fn beam_tdt(model: &Hybrid, language: &Language, frames: &[Vec<f32>], beam: usize) -> Vec<Token> {
    let end = frames.len();
    // The last bucket collects everything that ran past the audio.
    let mut waiting = vec![Vec::new(); end + 1];
    waiting[0] = first(model, language);
    for frame in 0..end {
        let mut current = std::mem::take(&mut waiting[frame]);
        for _ in 0..=MAX_STILL_TOKENS {
            current.sort_by(|a, b| b.score.total_cmp(&a.score));
            current.truncate(beam);
            let mut still = Vec::new();
            let scores = score(model, language, &frames[frame], &mut current);
            for (hypothesis, (pieces, durations)) in current.iter().zip(scores) {
                let pairs = top(pieces.iter().copied().zip(0..), beam)
                    .into_iter()
                    .flat_map(|(score, piece): (f32, usize)| {
                        let id = language.pieces[piece];
                        let least = usize::from(id == BLANK);
                        let durations = durations.iter().enumerate().skip(least);
                        durations.map(move |(duration, lasting)| (score + lasting, (id, duration)))
                    });
                for (score, (id, duration)) in top(pairs, beam) {
                    let next = extend(hypothesis, hypothesis.score + score, id, frame);
                    if duration == 0 {
                        merge(&mut still, next);
                    } else {
                        merge(&mut waiting[(frame + duration).min(end)], next);
                    }
                }
            }
            current = still;
        }
        for mut hypothesis in current {
            settle(model, language, &mut hypothesis);
            merge(&mut waiting[frame + 1], hypothesis);
        }
    }
    best(waiting.pop().unwrap_or_default())
}

/// At most one token per frame.
fn beam_rnnt(model: &Hybrid, language: &Language, frames: &[Vec<f32>], beam: usize) -> Vec<Token> {
    let mut current = first(model, language);
    for (frame, encoded) in frames.iter().enumerate() {
        let mut scored = Vec::new();
        let scores = score(model, language, encoded, &mut current);
        for (index, (hypothesis, (pieces, _))) in current.iter().zip(scores).enumerate() {
            let extended = pieces
                .iter()
                .enumerate()
                .map(|(piece, score)| (hypothesis.score + score, (index, piece)));
            scored.extend(top(extended, beam));
        }
        let mut next = Vec::new();
        for (score, (index, piece)) in top(scored.into_iter(), beam) {
            merge(&mut next, extend(&current[index], score, language.pieces[piece], frame));
        }
        current = next;
    }
    best(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_keeps_the_best_in_order_and_the_first_of_equals() {
        let scores = [1.0f32, 5.0, 3.0, 5.0, 4.0];
        let kept = top(scores.iter().copied().zip(0..), 3);
        assert_eq!(kept, [(5.0, 1), (5.0, 3), (4.0, 4)]);
        assert_eq!(top(scores.iter().copied().zip(0..), 9).len(), 5);
    }

    #[test]
    fn log_softmax_sums_to_one() {
        let mut scores = [1000.0f32, 1001.0, 999.0];
        log_softmax(&mut scores);
        assert!((scores.iter().map(|score| score.exp()).sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn argmax_can_skip_the_zero_duration() {
        assert_eq!(argmax(&[9.0, 1.0, 2.0, 2.0], 1), 2);
        assert_eq!(argmax(&[9.0, 1.0], 0), 0);
    }
}
