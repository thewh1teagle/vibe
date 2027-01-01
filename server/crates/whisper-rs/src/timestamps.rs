//! Heuristic token-level timestamps, ported from
//! `whisper_exp_compute_token_level_timestamps`, plus `get_signal_energy`,
//! `voice_length` and `whisper_wrap_segment`.

use crate::mel::SAMPLE_RATE;
use crate::vocab::Vocab;
use crate::FullSegment;

/// `get_signal_energy`: moving average of |signal|. Each output sample depends only on its own
/// window, so the signal is cut into bands computed on separate cores, with the same result.
pub(crate) fn signal_energy(signal: &[f32], half_window: i32) -> Vec<f32> {
    let n = signal.len() as i32;
    let hw = half_window;
    let mut result = vec![0.0f32; signal.len()];
    let workers = std::thread::available_parallelism().map_or(1, |count| count.get());
    let band = signal.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        for (index, out) in result.chunks_mut(band).enumerate() {
            scope.spawn(move || {
                let first = (index * band) as i32;
                for (at, value) in out.iter_mut().enumerate() {
                    let i = first + at as i32;
                    let mut sum = 0.0f32;
                    for j in -hw..=hw {
                        if i + j >= 0 && i + j < n {
                            sum += signal[(i + j) as usize].abs();
                        }
                    }
                    *value = sum / (2 * hw + 1) as f32;
                }
            });
        }
    });
    result
}

/// `voice_length`: hand-tuned per-character speaking-time weight.
pub(crate) fn voice_length(text: &str) -> f32 {
    let mut res = 0.0f32;
    for cp in text.chars() {
        match cp {
            ' ' | '\u{3000}' => res += 0.01,
            ',' | '\u{FF0C}' | '\u{3001}' | '\u{FF1B}' | '\u{FF1A}' => res += 2.0,
            '.' | '!' | '?' | '\u{3002}' | '\u{FF0E}' | '\u{FF01}' | '\u{FF1F}' | '\u{2026}' => res += 3.0,
            c if c.is_ascii_digit() || ('\u{FF10}'..='\u{FF19}').contains(&c) => res += 3.0,
            _ => res += 1.0,
        }
    }
    res
}

/// The sample a timestamp falls on. Timestamps and the energy signal both count from the start of
/// the audio handed to `full`, so no segment offset applies.
fn timestamp_to_sample(t: i64, n_samples: usize) -> usize {
    let sample = (t * SAMPLE_RATE as i64) / 100;
    sample.clamp(0, n_samples as i64 - 1) as usize
}

fn sample_to_timestamp(i_sample: usize) -> i64 {
    (100 * i_sample as i64) / SAMPLE_RATE as i64
}

pub(crate) struct TimestampState {
    pub t_beg: i64,
    pub t_last: i64,
    pub tid_last: i32,
}

/// Port of `whisper_exp_compute_token_level_timestamps` for one segment.
#[allow(clippy::needless_range_loop)]
pub(crate) fn compute_token_level_timestamps(
    vocab: &Vocab,
    energy: &[f32],
    ts: &mut TimestampState,
    segment: &mut FullSegment,
    thold_pt: f32,
    thold_ptsum: f32,
) {
    let n_samples = energy.len();
    if n_samples == 0 {
        tracing::error!("no signal data available for token timestamps");
        return;
    }

    let t0 = segment.t0;
    let t1 = segment.t1;
    let n = segment.tokens.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        segment.tokens[0].t0 = t0;
        segment.tokens[0].t1 = t1;
        return;
    }

    let tokens = &mut segment.tokens;

    for j in 0..n {
        if j == 0 {
            if tokens[j].id == vocab.token_beg {
                tokens[0].t0 = t0;
                tokens[0].t1 = t0;
                tokens[1].t0 = t0;
                ts.t_beg = t0;
                ts.t_last = t0;
                ts.tid_last = vocab.token_beg;
            } else {
                // whisper.cpp starts at `t_last` alone. After a pause that puts the
                // segment's first words in the silence, or at the end of the previous
                // turn, and diarization then gives them to the previous speaker.
                tokens[0].t0 = ts.t_last.min(t1).max(t0);
            }
        }

        let tt = ts.t_beg + 2 * i64::from(tokens[j].tid - vocab.token_beg);

        tokens[j].vlen = voice_length(&vocab.token_str(tokens[j].id));

        // An anchor before the segment would pull its first words back into the pause.
        if tokens[j].pt > thold_pt
            && tokens[j].ptsum > thold_ptsum
            && tokens[j].tid > ts.tid_last
            && (tokens[0].t0..=t1).contains(&tt)
        {
            if j > 0 {
                tokens[j - 1].t1 = tt;
            }
            tokens[j].t0 = tt;
            ts.tid_last = tokens[j].tid;
        }
    }

    tokens[n - 2].t1 = t1;
    tokens[n - 1].t0 = t1;
    tokens[n - 1].t1 = t1;
    ts.t_last = t1;

    // fill unknown timestamps proportionally to the voice lengths
    {
        let mut p0 = 0usize;
        let mut p1 = 0usize;
        loop {
            while p1 < n && tokens[p1].t1 < 0 {
                p1 += 1;
            }
            if p1 >= n {
                p1 = n - 1;
            }
            if p1 > p0 {
                let mut psum = 0.0f64;
                for j in p0..=p1 {
                    psum += f64::from(tokens[j].vlen);
                }
                let dt = (tokens[p1].t1 - tokens[p0].t0) as f64;
                for j in p0 + 1..=p1 {
                    let ct = tokens[j - 1].t0 as f64 + dt * f64::from(tokens[j - 1].vlen) / psum;
                    tokens[j - 1].t1 = ct as i64;
                    tokens[j].t0 = ct as i64;
                }
            }
            p1 += 1;
            p0 = p1;
            if p1 >= n {
                break;
            }
        }
    }

    // fix up overlaps
    for j in 0..n - 1 {
        if tokens[j].t1 < 0 {
            tokens[j + 1].t0 = tokens[j].t1;
        }
        if j > 0 && tokens[j - 1].t1 > tokens[j].t0 {
            tokens[j].t0 = tokens[j - 1].t1;
            tokens[j].t1 = tokens[j].t0.max(tokens[j].t1);
        }
    }

    // expand or contract to voice activity
    {
        let hw = SAMPLE_RATE / 8;
        for j in 0..n {
            if tokens[j].id >= vocab.token_eot {
                continue;
            }
            let mut s0 = timestamp_to_sample(tokens[j].t0, n_samples);
            let mut s1 = timestamp_to_sample(tokens[j].t1, n_samples);
            let ss0 = s0.saturating_sub(hw);
            let ss1 = (s1 + hw).min(n_samples);
            let ns = ss1 - ss0;
            let mut sum = 0.0f32;
            for k in ss0..ss1 {
                sum += energy[k];
            }
            let thold = 0.5 * sum / ns as f32;

            {
                let mut k = s0;
                if energy[k] > thold && j > 0 {
                    while k > 0 && energy[k] > thold {
                        k -= 1;
                    }
                    tokens[j].t0 = sample_to_timestamp(k);
                    if tokens[j].t0 < tokens[j - 1].t1 {
                        tokens[j].t0 = tokens[j - 1].t1;
                    } else {
                        s0 = k;
                    }
                } else {
                    while energy[k] < thold && k < s1 {
                        k += 1;
                    }
                    s0 = k;
                    tokens[j].t0 = sample_to_timestamp(k);
                }
            }

            {
                let mut k = s1;
                if energy[k] > thold {
                    while k < n_samples - 1 && energy[k] > thold {
                        k += 1;
                    }
                    tokens[j].t1 = sample_to_timestamp(k);
                    if j < n - 1 && tokens[j].t1 > tokens[j + 1].t0 {
                        tokens[j].t1 = tokens[j + 1].t0;
                    } else {
                        s1 = k;
                    }
                } else {
                    while energy[k] < thold && k > s0 {
                        k -= 1;
                    }
                    let _ = s1;
                    tokens[j].t1 = sample_to_timestamp(k);
                }
            }
        }
    }

    // Voice activity can carry the last word past the segment, and a segment that starts
    // after the audio ends has its words pulled back to that end. Wrapped lines take
    // their times from these, so either one could end a line before it starts.
    let mut from = t0;
    for token in tokens.iter_mut() {
        token.t0 = token.t0.min(t1).max(from);
        token.t1 = token.t1.min(t1).max(token.t0);
        from = token.t1;
    }
}

/// Characters in a token's bytes, counted by lead byte as whisper.cpp does: a token can
/// hold part of a character.
fn utf8_len(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte & 0xC0 != 0x80).count()
}

/// The character `bytes` open with; `None` when they start inside one.
fn first_char(bytes: &[u8]) -> Option<char> {
    let head = &bytes[..bytes.len().min(4)];
    let head = match std::str::from_utf8(head) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&head[..error.valid_up_to()]).ok()?,
    };
    head.chars().next()
}

/// Whether a line can open with `c` although no space comes before it: Chinese and
/// Japanese put none between words. Closing punctuation, small kana and the marks that
/// extend the character before them stay on its line.
fn opens_cjk_line(c: char) -> bool {
    let small_kana = "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶ";
    match c {
        '「' | '『' | '（' | '【' | '《' | '〈' | '〇' => true,
        '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}' => !small_kana.contains(c),
        // Half-width katakana without its small kana, length mark and voicing marks.
        '\u{FF66}' | '\u{FF71}'..='\u{FF9D}' => true,
        '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}' => true,
        _ => false,
    }
}

/// Whether a line can end after `line` and the next one open with `rest`.
fn should_split_on_word(line: &[u8], rest: &[u8], split_on_word: bool) -> bool {
    let after_opening_bracket = || {
        ["「", "『", "（", "【", "《", "〈", "“", "‘", "("]
            .iter()
            .any(|open| line.ends_with(open.as_bytes()))
    };
    !split_on_word || rest.first() == Some(&b' ') || (first_char(rest).is_some_and(opens_cjk_line) && !after_opening_bracket())
}

/// Whether a phrase likely opens with `rest`: kanji or katakana after hiragana or a
/// comma or full stop. Breaking there keeps an ending on its stem (食べる) and a
/// particle on its noun (先生に), which a break at any other character cuts off. お and
/// ご are left out: before kanji they open the word (お礼).
fn opens_cjk_phrase(line: &[u8], rest: &[u8]) -> bool {
    let hiragana = |c: char| ('\u{3041}'..='\u{3096}').contains(&c);
    let after = std::str::from_utf8(line).ok().and_then(|line| line.chars().next_back());
    let after_phrase = after.is_some_and(|c| hiragana(c) && !matches!(c, 'お' | 'ご') || "、。，！？".contains(c));
    after_phrase && first_char(rest).is_some_and(|c| opens_cjk_line(c) && !hiragana(c))
}

/// Port of `whisper_wrap_segment`: wrap the last segment in `result` to
/// `max_len` characters. Returns the number of segments it became.
pub(crate) fn wrap_segment(vocab: &Vocab, result: &mut Vec<FullSegment>, max_len: i32, split_on_word: bool) -> usize {
    let mut segment = result.last().cloned().expect("wrap_segment on empty result");
    let mut res = 1usize;
    let mut acc = 0i32;
    // Joined as bytes: a character can be split across two tokens.
    let mut text: Vec<u8> = Vec::new();
    // The last phrase to open in the second half of the line: its token and where its
    // text starts. A full Japanese line breaks there instead of inside a word.
    let mut phrase: Option<(usize, usize)> = None;

    let mut i = 0usize;
    while i < segment.tokens.len() {
        let token = segment.tokens[i].clone();
        if token.id >= vocab.token_eot {
            i += 1;
            continue;
        }
        let txt = vocab.token_bytes(token.id);
        let cur = utf8_len(txt) as i32;
        let rest = || {
            let following = segment.tokens[i..].iter().filter(|token| token.id < vocab.token_eot);
            following
                .flat_map(|token| vocab.token_bytes(token.id))
                .copied()
                .take(4)
                .collect::<Vec<_>>()
        };

        if split_on_word && acc * 2 >= max_len && opens_cjk_phrase(&text, &rest()) {
            phrase = Some((i, text.len()));
        }

        if acc + cur > max_len && !text.is_empty() && should_split_on_word(&text, &rest(), split_on_word) {
            let token = match phrase.take() {
                Some((at, length)) => {
                    i = at;
                    text.truncate(length);
                    segment.tokens[at].clone()
                }
                None => token,
            };
            {
                let last = result.last_mut().unwrap();
                last.text = String::from_utf8_lossy(&std::mem::take(&mut text)).into_owned();
                last.t1 = token.t0;
                last.tokens.truncate(i);
                last.speaker_turn_next = false;
            }
            let mut new_segment = FullSegment {
                t0: token.t0,
                t1: segment.t1,
                text: String::new(),
                no_speech_prob: segment.no_speech_prob,
                tokens: segment.tokens[i..].to_vec(),
                speaker_turn_next: segment.speaker_turn_next,
            };
            // Match the C++: `segment = state.result_all.back()` then `i = -1`.
            new_segment.no_speech_prob = segment.no_speech_prob;
            result.push(new_segment.clone());
            acc = 0;
            segment = new_segment;
            i = 0;
            res += 1;
            continue;
        }

        acc += cur;
        text.extend_from_slice(txt);
        i += 1;
    }

    result.last_mut().unwrap().text = String::from_utf8_lossy(&text).into_owned();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TokenData;

    /// A segment of one-word tokens closed by its end timestamp, over audio loud from
    /// `t0` to `t1` and silent before. `anchors` are `(token, centiseconds)` pairs the
    /// model is sure of.
    fn word_times(t_last: i64, t0: i64, t1: i64, anchors: &[(usize, i64)]) -> Vec<(i64, i64)> {
        let (_, segment) = timed_segment(t_last, t0, t1, anchors, t1 + 100);
        segment.tokens[..4].iter().map(|token| (token.t0, token.t1)).collect()
    }

    /// The segment behind [`word_times`], over audio that ends at `audio_end`.
    fn timed_segment(t_last: i64, t0: i64, t1: i64, anchors: &[(usize, i64)], audio_end: i64) -> (Vocab, FullSegment) {
        let vocab = Vocab::new([" And", " did", " they", " say"].map(|word| word.into()).to_vec(), 51_864);
        let timestamp = |t: i64| vocab.token_beg + (t / 2) as i32;
        let mut tokens = (0..4)
            .map(|id| TokenData {
                id,
                ..TokenData::empty()
            })
            .chain([TokenData {
                id: timestamp(t1),
                tid: timestamp(t1),
                ..TokenData::empty()
            }])
            .collect::<Vec<_>>();
        for &(index, t) in anchors {
            tokens[index].tid = timestamp(t);
            tokens[index].pt = 1.0;
            tokens[index].ptsum = 1.0;
        }
        let mut segment = FullSegment {
            t0,
            t1,
            text: " And did they say".into(),
            no_speech_prob: 0.0,
            tokens,
            speaker_turn_next: false,
        };
        let loud = t0..t1;
        let energy = (0..160 * audio_end)
            .map(|sample| if loud.contains(&(sample / 160)) { 1.0 } else { 0.0 })
            .collect::<Vec<_>>();
        let mut state = TimestampState {
            t_beg: 0,
            t_last,
            tid_last: vocab.token_beg,
        };
        compute_token_level_timestamps(&vocab, &energy, &mut state, &mut segment, 0.01, 0.01);
        assert_eq!(state.t_last, t1);
        (vocab, segment)
    }

    /// The lines of a segment wrapped at every word, as `(start, end)`.
    fn line_times((vocab, segment): (Vocab, FullSegment)) -> Vec<(i64, i64)> {
        let mut lines = vec![segment];
        wrap_segment(&vocab, &mut lines, 1, true);
        lines.iter().map(|line| (line.t0, line.t1)).collect()
    }

    #[test]
    fn no_line_ends_before_it_starts() {
        for (case, segment) in [
            (
                "anchor in the pause before",
                timed_segment(5708, 5816, 5900, &[(1, 5744)], 6000),
            ),
            ("starts after the audio ends", timed_segment(476, 584, 784, &[], 500)),
            ("has no length", timed_segment(476, 584, 584, &[], 700)),
            ("ends before the last one did", timed_segment(900, 584, 784, &[], 1000)),
        ] {
            let times = line_times(segment);
            assert_eq!(times.len(), 4, "{case}: {times:?}");
            assert!(times.iter().all(|(start, end)| start <= end), "{case}: {times:?}");
            assert!(times.windows(2).all(|pair| pair[0].1 == pair[1].0), "{case}: {times:?}");
        }
    }

    #[test]
    fn the_last_word_ends_with_its_segment() {
        let vocab = Vocab::new(vec![b" And".to_vec(), b" did".to_vec()], 51_864);
        let token = |id| TokenData {
            id,
            ..TokenData::empty()
        };
        let mut segment = FullSegment {
            t0: 100,
            t1: 200,
            text: " And did".into(),
            no_speech_prob: 0.0,
            // No closing timestamp, and speech that goes on after the segment.
            tokens: vec![token(0), token(1)],
            speaker_turn_next: false,
        };
        let mut energy = vec![1.0; 160 * 400];
        energy[160 * 300..].fill(0.0);
        let mut state = TimestampState {
            t_beg: 0,
            t_last: 100,
            tid_last: vocab.token_beg,
        };
        compute_token_level_timestamps(&vocab, &energy, &mut state, &mut segment, 0.01, 0.01);
        assert_eq!((segment.tokens[0].t0, segment.tokens[1].t1), (100, 200));
    }

    #[test]
    fn the_first_word_after_a_pause_starts_with_its_segment() {
        let times = word_times(476, 584, 784, &[]);
        assert!(times[0].0 >= 583 && times[0].1 > 600, "{times:?}");
        assert!(times.windows(2).all(|pair| pair[0].1 <= pair[1].0), "{times:?}");
    }

    #[test]
    fn an_anchor_in_the_pause_before_the_segment_is_ignored() {
        assert_eq!(word_times(476, 584, 784, &[(1, 500)]), word_times(476, 584, 784, &[]));
        // One inside the segment still counts.
        assert_ne!(word_times(476, 584, 784, &[(1, 700)]), word_times(476, 584, 784, &[]));
    }

    #[test]
    fn a_segment_that_follows_without_a_pause_starts_where_the_last_ended() {
        assert_eq!(word_times(600, 584, 784, &[])[0].0, 600);
    }

    /// The lines `pieces`, one token each, wrap into.
    fn wrapped(pieces: &[&[u8]], max_len: i32) -> Vec<String> {
        let vocab = Vocab::new(pieces.iter().map(|piece| piece.to_vec()).collect(), 51_864);
        let tokens = (0..pieces.len() as i32).map(|id| TokenData {
            id,
            t0: i64::from(id) * 10,
            t1: i64::from(id) * 10 + 10,
            ..TokenData::empty()
        });
        let mut result = vec![FullSegment {
            t0: 0,
            t1: pieces.len() as i64 * 10,
            text: String::from_utf8_lossy(&pieces.concat()).into_owned(),
            no_speech_prob: 0.0,
            tokens: tokens.collect(),
            speaker_turn_next: false,
        }];
        assert_eq!(wrap_segment(&vocab, &mut result, max_len, true), result.len());
        assert!(result.windows(2).all(|pair| pair[0].t1 == pair[1].t0));
        result.into_iter().map(|segment| segment.text).collect()
    }

    fn wrapped_text(pieces: &[&str], max_len: i32) -> Vec<String> {
        wrapped(&pieces.iter().map(|piece| piece.as_bytes()).collect::<Vec<_>>(), max_len)
    }

    #[test]
    fn japanese_and_chinese_wrap_without_spaces() {
        let pieces = [
            "今日",
            "は",
            "とても",
            "いい",
            "天気",
            "です",
            "。",
            "散歩",
            "に",
            "行き",
            "ましょう",
            "。",
        ];
        assert_eq!(
            wrapped_text(&pieces, 8),
            ["今日はとてもいい", "天気です。散歩に", "行きましょう。"]
        );
        assert_eq!(
            wrapped_text(&["我们", "明天", "早上", "去", "公园"], 4),
            ["我们明天", "早上去", "公园"]
        );
    }

    #[test]
    fn a_line_never_opens_with_what_belongs_to_the_one_before() {
        assert_eq!(wrapped_text(&["行く", "。", "ちょ", "っと"], 2), ["行く。", "ちょっと"]);
        assert_eq!(wrapped_text(&["コ", "ー", "ヒ", "ー"], 1), ["コー", "ヒー"]);
        assert_eq!(
            wrapped_text(&["彼は", "「", "はい", "」", "と"], 3),
            ["彼は", "「はい」", "と"]
        );
    }

    #[test]
    fn a_full_japanese_line_breaks_between_phrases() {
        assert_eq!(
            wrapped_text(&["料理", "を", "食", "べる", "こと"], 5),
            ["料理を", "食べること"]
        );
        assert_eq!(
            wrapped_text(&["今日", "に", "は", "会", "って", "お", "礼"], 8),
            ["今日には", "会ってお礼"]
        );
        // Too early in the line to be worth it: the line fills up instead.
        assert_eq!(
            wrapped_text(&["木", "の", "図書", "館", "員", "達"], 5),
            ["木の図書館", "員達"]
        );
    }

    #[test]
    fn a_first_word_longer_than_the_line_leaves_no_empty_line() {
        let vocab = Vocab::new(vec![b" Hello".to_vec()], 51_864);
        let token = |id| TokenData {
            id,
            t0: 0,
            t1: 50,
            ..TokenData::empty()
        };
        let mut result = vec![FullSegment {
            t0: 0,
            t1: 50,
            text: " Hello".into(),
            no_speech_prob: 0.0,
            tokens: vec![token(vocab.token_beg), token(0)],
            speaker_turn_next: false,
        }];
        assert_eq!(wrap_segment(&vocab, &mut result, 1, true), 1);
        assert_eq!(result[0].text, " Hello");
    }

    #[test]
    fn a_character_split_across_tokens_stays_whole() {
        let bytes = "食".as_bytes();
        let pieces: [&[u8]; 4] = ["今日".as_bytes(), &bytes[..2], &bytes[2..], "べる".as_bytes()];
        assert_eq!(wrapped(&pieces, 2), ["今日", "食", "べる"]);
    }

    #[test]
    fn text_with_spaces_wraps_only_at_them() {
        assert_eq!(wrapped_text(&[" Hel", "lo", " wor", "ld", "."], 6), [" Hello", " world."]);
        assert_eq!(
            wrapped_text(&[" 안녕", "하세요", " 여러", "분"], 4),
            [" 안녕하세요", " 여러분"]
        );
    }
}
