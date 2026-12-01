//! Turning one decoded window into segments: the tail of each pass through
//! `whisper_full_with_state`'s main loop, split on the timestamp tokens.

use crate::model::Model;
use crate::state::State;
use crate::timestamps::{compute_token_level_timestamps, wrap_segment, TimestampState};
use crate::{FullParams, FullSegment, TokenData};

/// Appends the segments of the window at `seek` to `result_all`. A segment ends
/// at each timestamp token; text after the last one runs to `seek + seek_delta`.
pub(crate) fn emit_window(
    model: &Model,
    state: &mut State,
    params: &FullParams,
    seek: i32,
    seek_delta: i32,
    tokens_cur: &[TokenData],
    result_all: &mut Vec<FullSegment>,
) {
    if tokens_cur.is_empty() {
        return;
    }
    let mut i0 = 0usize;
    let mut t0 = i64::from(seek) + 2 * i64::from(tokens_cur[0].tid - model.vocab.token_beg);

    let mut text: Vec<u8> = Vec::new();
    let mut speaker_turn_next = false;

    let mut i = 0usize;
    while i < tokens_cur.len() {
        let token = &tokens_cur[i];
        if params.print_special || token.id < model.vocab.token_eot {
            text.extend_from_slice(model.vocab.token_bytes(token.id));
        }

        if params.tdrz_enable && token.id == model.vocab.token_solm {
            speaker_turn_next = true;
        }

        if token.id > model.vocab.token_beg && !params.single_segment {
            let t1 = i64::from(seek) + 2 * i64::from(token.tid - model.vocab.token_beg);
            if !text.is_empty() {
                let segment = FullSegment {
                    t0,
                    t1,
                    text: String::from_utf8_lossy(&text).into_owned(),
                    no_speech_prob: state.no_speech_prob,
                    tokens: tokens_cur[i0..=i].to_vec(),
                    speaker_turn_next,
                };
                push_segment(model, state, params, segment, result_all);
            }
            text.clear();
            let mut t_next = t1;
            while i + 1 < tokens_cur.len() && tokens_cur[i + 1].id > model.vocab.token_beg {
                i += 1;
                if params.print_special {
                    text.extend_from_slice(model.vocab.token_bytes(tokens_cur[i].id));
                }
                t_next = i64::from(seek) + 2 * i64::from(tokens_cur[i].tid - model.vocab.token_beg);
            }
            t0 = t_next;
            i0 = i + 1;
            speaker_turn_next = false;
        }
        i += 1;
    }

    if !text.is_empty() {
        let segment = FullSegment {
            t0,
            t1: i64::from(seek + seek_delta),
            text: String::from_utf8_lossy(&text).into_owned(),
            no_speech_prob: state.no_speech_prob,
            tokens: tokens_cur[i0..].to_vec(),
            speaker_turn_next,
        };
        push_segment(model, state, params, segment, result_all);
    }
}

fn push_segment(model: &Model, state: &mut State, params: &FullParams, segment: FullSegment, result_all: &mut Vec<FullSegment>) {
    tracing::info!(t0 = segment.t0, t1 = segment.t1, text = %segment.text, "segment");
    result_all.push(segment);
    if !params.token_timestamps {
        return;
    }
    let mut ts = TimestampState {
        t_beg: state.t_beg,
        t_last: state.t_last,
        tid_last: state.tid_last,
    };
    compute_token_level_timestamps(
        &model.vocab,
        &state.energy,
        &mut ts,
        result_all.last_mut().unwrap(),
        params.thold_pt,
        params.thold_ptsum,
    );
    state.t_beg = ts.t_beg;
    state.t_last = ts.t_last;
    state.tid_last = ts.tid_last;
    if params.max_len > 0 {
        wrap_segment(&model.vocab, result_all, params.max_len, params.split_on_word);
    }
}
