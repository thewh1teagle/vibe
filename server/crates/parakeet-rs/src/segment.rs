use crate::{Token, Tokenizer, Transcription};

pub(crate) fn split_sentences(tokens: Vec<Token>, tokenizer: &Tokenizer) -> Vec<Transcription> {
    split_with(
        tokens,
        |slice| {
            let ids = slice.iter().map(|token| token.id).collect::<Vec<_>>();
            tokenizer.decode_clean(&ids)
        },
        |token| tokenizer.decode(&[token.id]),
    )
}

/// `decode` gives a run's trimmed text, `piece` one token's text with its leading space.
fn split_with(tokens: Vec<Token>, decode: impl Fn(&[Token]) -> String, piece: impl Fn(&Token) -> String) -> Vec<Transcription> {
    let mut segments = Vec::new();
    let mut start = 0;
    for end in 1..=tokens.len() {
        let text = decode(&tokens[start..end]);
        let continues = || tokens.get(end).is_some_and(|next| continues_sentence(&text, &piece(next)));
        if ends_sentence(&text) && !continues() {
            segments.push(Transcription {
                text,
                tokens: tokens[start..end].to_vec(),
            });
            start = end;
        }
    }
    if start < tokens.len() {
        let text = decode(&tokens[start..]);
        if !text.is_empty() {
            segments.push(Transcription {
                text,
                tokens: tokens[start..].to_vec(),
            });
        }
    }
    segments
}

/// Quotes and brackets that close after the sentence's own punctuation.
const CLOSING: &str = "\"')]”’»」』）";

fn ends_sentence(text: &str) -> bool {
    let text = text.trim_end().trim_end_matches(|c| CLOSING.contains(c));
    matches!(text.chars().last(), Some('.' | '?' | '!' | '。' | '？' | '！'))
}

/// Whether `next`, the piece after `text`, still belongs to its last word or sentence, so
/// `text` is not closed yet: the rest of "...", "?!" or `."`, or of "3.5", "U.S." and
/// "example.com". A piece opening a new word starts with a space and never does.
fn continues_sentence(text: &str, next: &str) -> bool {
    let Some(next) = next.chars().next() else { return false };
    ".?!,;:。？！…".contains(next) || CLOSING.contains(next) || (text.ends_with('.') && next.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_sentence_punctuation_and_preserves_timestamps() {
        let tokens = (0..5)
            .map(|index| Token {
                id: index as u32,
                frame: index * 10,
                duration_frames: 1,
            })
            .collect();
        let pieces = ["Hello", " world.", " How", " are", " you?"];
        let result = split_with(
            tokens,
            |slice| {
                let text = slice.iter().map(|token| pieces[token.id as usize]).collect::<String>();
                text.trim().to_string()
            },
            |token| pieces[token.id as usize].to_string(),
        );

        assert_eq!(result.len(), 2);
        assert_eq!(result[0].text, "Hello world.");
        assert_eq!(result[0].tokens.first().unwrap().frame, 0);
        assert_eq!(result[0].tokens.last().unwrap().frame, 10);
        assert_eq!(result[1].text, "How are you?");
        assert_eq!(result[1].tokens.first().unwrap().frame, 20);
        assert_eq!(result[1].tokens.last().unwrap().frame, 40);
    }

    #[test]
    fn keeps_unpunctuated_remainder() {
        let tokens = vec![
            Token {
                id: 0,
                frame: 4,
                duration_frames: 1,
            },
            Token {
                id: 1,
                frame: 8,
                duration_frames: 1,
            },
        ];
        let pieces = ["still", " talking"];
        let result = split_with(
            tokens,
            |slice| slice.iter().map(|token| pieces[token.id as usize]).collect(),
            |token| pieces[token.id as usize].to_string(),
        );

        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "still talking");
    }
    fn sentences(pieces: &[&str]) -> Vec<String> {
        let tokens = (0..pieces.len())
            .map(|index| Token {
                id: index as u32,
                frame: index * 10,
                duration_frames: 1,
            })
            .collect();
        let decode = |slice: &[Token]| {
            let text = slice.iter().map(|token| pieces[token.id as usize]).collect::<String>();
            text.trim().to_string()
        };
        let result = split_with(tokens, decode, |token| pieces[token.id as usize].to_string());
        assert_eq!(result.iter().map(|segment| segment.tokens.len()).sum::<usize>(), pieces.len());
        result.into_iter().map(|segment| segment.text).collect()
    }

    #[test]
    fn repeated_and_closing_punctuation_stays_with_its_sentence() {
        assert_eq!(sentences(&[" So", ".", ".", ".", " Well", "."]), ["So...", "Well."]);
        assert_eq!(sentences(&[" What", "?", "!", " No", "!", "!"]), ["What?!", "No!!"]);
        assert_eq!(sentences(&[" \"", "Go", ".", "\"", " Yes", "."]), ["\"Go.\"", "Yes."]);
    }

    #[test]
    fn a_dot_inside_a_word_does_not_end_the_sentence() {
        assert_eq!(sentences(&[" 3", ".", "5", "%", ".", " Then"]), ["3.5%.", "Then"]);
        assert_eq!(sentences(&[" example", ".", "com", " now", "."]), ["example.com now."]);
    }

    #[test]
    fn sentences_without_a_space_between_them_still_split() {
        assert_eq!(sentences(&["そう", "。", "はい", "？", "OK"]), ["そう。", "はい？", "OK"]);
    }
}
