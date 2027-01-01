//! Fewer speakers than the model found: keep the most active, hand the others' turns to them.
//!
//! Needs the whole recording, since who talked the most is only known at its end.

use std::cmp::Reverse;
use std::num::NonZeroUsize;

use crate::segment::Run;

/// 0.2 s, about a syllable: less than that says nothing about whose voice it is.
const MIN_ALONE_FRAMES: usize = 20;

/// Keeps the `max` speakers with the most speech and gives every turn of the others to the kept
/// speaker `probs` (`[frames, speakers]`) makes most likely there. The rest are then numbered
/// without gaps, by first arrival. `runs` with no more than `max` speakers come back unchanged.
///
/// Talk time cannot tell an invented speaker from a quiet one: when one voice was split into two
/// long ones, a real person who said less is given away. Joining the two likeliest to be one person
/// instead was tried on the model's probabilities, which do not show it reliably (#1882).
///
/// A turn moves whole: picking per 10 ms frame would cut one voice into slivers wherever two
/// unlikely speakers are close.
pub(crate) fn to_most_active(mut runs: Vec<Run>, probs: &[f32], speakers: usize, threshold: f32, max: NonZeroUsize) -> Vec<Run> {
    let mut active_frames = vec![0usize; speakers];
    for run in &runs {
        active_frames[run.speaker] += run.end - run.start;
    }
    let mut kept = (0..speakers)
        .filter(|&speaker| active_frames[speaker] > 0)
        .collect::<Vec<_>>();
    tracing::info!(found = kept.len(), limit = max, "speaker limit");
    if kept.len() <= max.get() {
        return runs;
    }
    // Most speech first, the earlier arrival on a tie.
    kept.sort_by_key(|&speaker| (Reverse(active_frames[speaker]), speaker));
    kept.truncate(max.get());

    for run in &mut runs {
        if !kept.contains(&run.speaker) {
            run.speaker = most_likely(run, &kept, probs, speakers, threshold);
        }
    }
    renumber(join_touching(runs))
}

/// The speaker of `kept` with the highest total probability over `run`. Frames where one of them
/// talks at the same time say who interrupted, not whose voice this is, so they are left out as long
/// as [`MIN_ALONE_FRAMES`] others remain. With fewer, the whole turn decides: next to nothing of it
/// was said alone, so it belongs with the speech it overlaps.
fn most_likely(run: &Run, kept: &[usize], probs: &[f32], speakers: usize, threshold: f32) -> usize {
    let mut alone = vec![0.0f64; kept.len()];
    let mut whole = vec![0.0f64; kept.len()];
    let mut alone_frames = 0;
    for frame in probs[run.start * speakers..run.end * speakers].chunks_exact(speakers) {
        let is_alone = kept.iter().all(|&speaker| frame[speaker] <= threshold);
        alone_frames += usize::from(is_alone);
        for (index, &speaker) in kept.iter().enumerate() {
            let probability = f64::from(frame[speaker]);
            whole[index] += probability;
            if is_alone {
                alone[index] += probability;
            }
        }
    }
    let totals = if alone_frames >= MIN_ALONE_FRAMES { alone } else { whole };
    let mut best = 0;
    for (index, total) in totals.iter().enumerate() {
        // Strictly more: a tie stays with whoever talked the most.
        if *total > totals[best] {
            best = index;
        }
    }
    kept[best]
}

/// Joins runs of one speaker that overlap or meet, which a moved turn can do with its new speaker's own.
fn join_touching(mut runs: Vec<Run>) -> Vec<Run> {
    runs.sort_by_key(|run| (run.speaker, run.start));
    let mut joined: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs {
        match joined.last_mut() {
            Some(last) if last.speaker == run.speaker && run.start <= last.end => last.end = last.end.max(run.end),
            _ => joined.push(run),
        }
    }
    joined
}

fn renumber(mut runs: Vec<Run>) -> Vec<Run> {
    runs.sort_by_key(|run| (run.start, run.speaker));
    let mut arrivals: Vec<usize> = Vec::new();
    for run in &mut runs {
        run.speaker = arrivals
            .iter()
            .position(|&speaker| speaker == run.speaker)
            .unwrap_or_else(|| {
                arrivals.push(run.speaker);
                arrivals.len() - 1
            });
    }
    runs.sort_by_key(|run| (run.start, run.speaker));
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::extract;

    /// `(frames, probability of each speaker)` stretches, one after the other.
    fn probs<const N: usize>(stretches: &[(usize, [f32; N])]) -> Vec<f32> {
        stretches.iter().flat_map(|(frames, row)| row.repeat(*frames)).collect()
    }

    /// `(speaker, start, end)` in frames.
    fn spans<const N: usize>(stretches: &[(usize, [f32; N])], max: Option<usize>) -> Vec<(usize, usize, usize)> {
        let probs = probs(stretches);
        let max = max.map(|max| NonZeroUsize::new(max).unwrap());
        extract(&probs, N, probs.len() / N, 1.0, 0.5, max)
            .iter()
            .map(|s| (s.speaker_id, s.start as usize, s.end as usize))
            .collect()
    }

    const THREE: [(usize, [f32; 3]); 4] = [
        (50, [0.9, 0.0, 0.1]),
        (10, [0.1, 0.9, 0.3]),
        (40, [0.0, 0.1, 0.9]),
        (20, [0.9, 0.0, 0.0]),
    ];

    #[test]
    fn a_limit_nobody_exceeds_changes_nothing() {
        let all = spans(&THREE, None);
        assert_eq!(all, [(0, 0, 50), (1, 50, 60), (2, 60, 100), (0, 100, 120)]);
        for max in [3, 4, 100] {
            assert_eq!(spans(&THREE, Some(max)), all);
        }
        // Not even numbers that skip a slot the model left silent.
        let skipped = [(10, [0.9, 0.0, 0.0]), (10, [0.0, 0.4, 0.9])];
        assert_eq!(spans(&skipped, Some(2)), [(0, 0, 10), (2, 10, 20)]);
    }

    #[test]
    fn the_quietest_goes_to_the_most_likely_kept_speaker_and_leaves_no_gap() {
        // Speaker 1 talked least and sounds more like 2 than 0, though 0 talked the most.
        assert_eq!(spans(&THREE, Some(2)), [(0, 0, 50), (1, 50, 100), (0, 100, 120)]);
    }

    #[test]
    fn a_short_invented_speaker_goes_and_a_quiet_participant_stays() {
        // 1 says little, but more than 2, which is 0 in another tone.
        let stretches = [
            (400, [0.9, 0.0, 0.0]),
            (60, [0.0, 0.9, 0.0]),
            (30, [0.3, 0.0, 0.9]),
            (400, [0.9, 0.0, 0.0]),
        ];
        assert_eq!(spans(&stretches, Some(2)), [(0, 0, 400), (1, 400, 460), (0, 460, 890)]);
    }

    /// Not what anyone wants, but what talk time does: see [`to_most_active`].
    #[test]
    fn a_voice_split_into_two_long_ones_pushes_out_a_quieter_person() {
        // 0 and 2 are one voice, 1 is somebody else.
        let stretches = [(400, [0.9, 0.0, 0.2]), (60, [0.1, 0.9, 0.0]), (150, [0.2, 0.0, 0.9])];
        assert_eq!(spans(&stretches, Some(2)), [(0, 0, 460), (1, 460, 610)]);
        // Without a limit that person is still there.
        assert_eq!(spans(&stretches, None).len(), 3);
    }

    #[test]
    fn one_speaker_gets_everything() {
        assert_eq!(spans(&THREE, Some(1)), [(0, 0, 120)]);
        let paused = [(10, [0.9, 0.0]), (5, [0.0, 0.0]), (4, [0.0, 0.9])];
        assert_eq!(spans(&paused, Some(1)), [(0, 0, 10), (0, 15, 19)]);
    }

    #[test]
    fn totals_count_the_whole_recording_not_the_first_to_arrive() {
        // The one who opens talks least: who is kept is only known at the end.
        let late = [(10, [0.9, 0.0, 0.2]), (30, [0.0, 0.9, 0.0]), (40, [0.0, 0.0, 0.9])];
        // Speaker 2 takes the opening, so it arrives first and becomes speaker 0.
        assert_eq!(spans(&late, Some(2)), [(0, 0, 10), (1, 10, 40), (0, 40, 80)]);
    }

    #[test]
    fn a_turn_moves_whole_when_two_kept_speakers_are_close() {
        let mut stretches = vec![(50, [0.9, 0.0, 0.0]), (50, [0.0, 0.9, 0.0])];
        for _ in 0..5 {
            stretches.extend([(1, [0.11, 0.10, 0.9]), (1, [0.10, 0.13, 0.9])]);
        }
        assert_eq!(spans(&stretches, Some(2)), [(0, 0, 50), (1, 50, 110)]);
    }

    #[test]
    fn overlap_with_a_kept_speaker_does_not_decide_whose_voice_it_is() {
        // 2 starts over 0 and goes on alone, sounding like 1.
        let stretches = [
            (50, [0.9, 0.0, 0.0]),
            (10, [0.9, 0.0, 0.9]),
            (20, [0.0, 0.3, 0.9]),
            (40, [0.0, 0.9, 0.0]),
        ];
        // The two still overlap, now as 0 and 1.
        assert_eq!(spans(&stretches, Some(2)), [(0, 0, 60), (1, 50, 120)]);
    }

    #[test]
    fn a_moment_alone_does_not_decide_a_whole_turn() {
        // 2 talks over 0 all along but for the last frames, where 1 is a little likelier.
        let turn = |alone| {
            [
                (50, [0.9, 0.0, 0.0]),
                (30, [0.9, 0.0, 0.9]),
                (alone, [0.0, 0.3, 0.9]),
                (60, [0.0, 0.9, 0.0]),
            ]
        };
        assert_eq!(spans(&turn(19), Some(2)), [(0, 0, 99), (1, 99, 159)]);
        assert_eq!(spans(&turn(20), Some(2)), [(0, 0, 80), (1, 50, 160)]);
    }

    #[test]
    fn a_turn_inside_a_kept_speakers_turn_joins_it() {
        let stretches = [
            (20, [0.9, 0.0, 0.0]),
            (5, [0.9, 0.1, 0.9]),
            (20, [0.9, 0.0, 0.0]),
            (20, [0.0, 0.9, 0.0]),
        ];
        assert_eq!(spans(&stretches, Some(2)), [(0, 0, 45), (1, 45, 65)]);
    }

    #[test]
    fn a_tie_keeps_the_earlier_arrival() {
        let stretches = [(10, [0.9, 0.0, 0.0]), (10, [0.0, 0.9, 0.0]), (10, [0.0, 0.0, 0.9])];
        // With nothing to tell 0 and 1 apart for 2's turn, it goes to the first of them.
        assert_eq!(spans(&stretches, Some(2)), [(0, 0, 10), (1, 10, 20), (0, 20, 30)]);
    }

    #[test]
    fn padding_and_silence_stay_silent() {
        let data = probs(&[(5, [0.0, 0.0]), (5, [0.9, 0.9])]);
        let max = NonZeroUsize::new(1);
        assert!(extract(&data, 2, 5, 1.0, 0.5, max).is_empty());
        assert!(extract(&[], 2, 0, 1.0, 0.5, max).is_empty());
    }
}
