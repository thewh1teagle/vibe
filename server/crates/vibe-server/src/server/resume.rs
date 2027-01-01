//! Continuing a transcription an earlier request did not finish.
//!
//! With `checkpoints=true` a stream carries a `checkpoint` event after every stretch of audio that
//! is done. Its `state` is opaque to the client, which keeps the segments that came before it and
//! sends it back as `resume_from` to get the rest. The state is the engine's own, so the two halves
//! are what one run would have written; everything that could make that untrue (other audio,
//! another model, option, device or engine version, other speaker turns) is refused as `cannot_resume`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use whisper_rs::Checkpoint;

use crate::server::diarization;

/// Form fields that do not change what is transcribed.
const NEUTRAL_FIELDS: [&str; 5] = ["stream", "response_format", "n_threads", "checkpoints", "resume_from"];
/// Form fields that name a model file. What is in it counts, not where it is.
const PATH_FIELDS: [&str; 2] = ["vad_model", "diarize_model"];

/// How much of a model file is read to recognize it: blocks spread evenly, the first and last included.
const HASHED_BLOCKS: u64 = 16;
const HASHED_BLOCK_BYTES: u64 = 64 * 1024;

/// What the loaded model runs on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(super) struct Setup {
    /// `file_hash` of the model.
    pub model: u64,
    /// The GPU it runs on, `None` on the CPU: the two do not compute exactly the same numbers.
    pub gpu: Option<i32>,
}

/// What both halves of a continued transcription must have in common.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Origin {
    engine: u64,
    setup: Setup,
    request: u64,
    audio: u64,
    speakers: u64,
}

#[derive(Serialize, Deserialize)]
struct State {
    origin: Origin,
    checkpoint: Checkpoint,
}

#[derive(Debug, PartialEq, thiserror::Error)]
#[error("the transcription cannot be continued: {0}")]
pub(super) struct CannotResume(&'static str);

impl Origin {
    pub fn new(form: &HashMap<String, String>, setup: Setup, samples: &[f32], turns: &[diarization::Segment]) -> Self {
        Self {
            engine: engine_hash(),
            setup,
            request: request_hash(form),
            audio: audio_hash(samples),
            speakers: turns_hash(turns),
        }
    }

    /// The `state` of a checkpoint event. A string: its numbers do not fit a JSON client's floats.
    pub fn state(&self, checkpoint: Checkpoint) -> String {
        let state = State {
            origin: self.clone(),
            checkpoint,
        };
        serde_json::to_string(&state).expect("a checkpoint is plain data")
    }

    /// The checkpoint in `state`, when it belongs to this very request.
    pub fn checkpoint(&self, state: &str) -> Result<Checkpoint, CannotResume> {
        let State { origin, checkpoint } =
            serde_json::from_str(state).map_err(|_| CannotResume("the checkpoint is from another version"))?;
        if origin.engine != self.engine {
            return Err(CannotResume("the checkpoint is from another version"));
        }
        if origin.audio != self.audio {
            return Err(CannotResume("the audio is not the same"));
        }
        if origin.setup.gpu != self.setup.gpu {
            return Err(CannotResume("the model runs on another device"));
        }
        if origin.setup.model != self.setup.model || origin.request != self.request {
            return Err(CannotResume("the model or the options are not the same"));
        }
        if origin.speakers != self.speakers {
            return Err(CannotResume("the speakers were recognized differently"));
        }
        Ok(checkpoint)
    }
}

/// FNV-1a over 64-bit words, with a rotation so high bits reach the low ones. It tells files apart,
/// it does not protect against a forged one.
struct Hash(u64);

impl Hash {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn word(&mut self, word: u64) {
        self.0 = (self.0 ^ word).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    }

    fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.word(bytes.len() as u64);
        bytes.iter().for_each(|byte| self.word(u64::from(*byte)));
    }
}

/// The running engine: its release, or for a local build, which has no version, the program itself.
fn engine_hash() -> u64 {
    static ENGINE: OnceLock<u64> = OnceLock::new();
    *ENGINE.get_or_init(|| {
        let mut hash = Hash::new();
        hash.text(crate::cli::VERSION);
        if crate::cli::VERSION == "dev" {
            hash.word(std::env::current_exe().map_or(0, |path| file_hash(&path)));
        }
        hash.0
    })
}

/// Tells one version of a file from another without reading gigabytes: its size and a few blocks.
/// Its name and dates do not count, so a moved or copied model is still the same one.
pub(super) fn file_hash(path: &Path) -> u64 {
    let read = || -> std::io::Result<u64> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut hash = Hash::new();
        hash.word(size);
        let last = size.saturating_sub(HASHED_BLOCK_BYTES);
        let mut block = Vec::with_capacity(HASHED_BLOCK_BYTES as usize);
        for index in 0..HASHED_BLOCKS {
            block.clear();
            file.seek(SeekFrom::Start(last * index / (HASHED_BLOCKS - 1)))?;
            (&mut file).take(HASHED_BLOCK_BYTES).read_to_end(&mut block)?;
            hash.bytes(&block);
        }
        Ok(hash.0)
    };
    read().unwrap_or(0)
}

fn audio_hash(samples: &[f32]) -> u64 {
    let mut hash = Hash::new();
    hash.word(samples.len() as u64);
    for pair in samples.chunks(2) {
        let high = pair.get(1).map_or(0, |sample| sample.to_bits());
        hash.word(u64::from(high) << 32 | u64::from(pair[0].to_bits()));
    }
    hash.0
}

fn turns_hash(turns: &[diarization::Segment]) -> u64 {
    let mut hash = Hash::new();
    for turn in turns {
        hash.word(turn.start.to_bits());
        hash.word(turn.end.to_bits());
        hash.word(turn.speaker_id as u64);
    }
    hash.0
}

/// Every option counts unless it is known not to matter, so a new one is safe by default.
fn request_hash(form: &HashMap<String, String>) -> u64 {
    let mut fields = form
        .iter()
        .filter(|(name, _)| !NEUTRAL_FIELDS.contains(&name.as_str()))
        .collect::<Vec<_>>();
    fields.sort();
    let mut hash = Hash::new();
    for (name, value) in fields {
        hash.text(name);
        if PATH_FIELDS.contains(&name.as_str()) {
            hash.word(file_hash(Path::new(value)));
        } else {
            hash.text(value);
        }
    }
    hash.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(fields: &[(&str, &str)]) -> HashMap<String, String> {
        fields
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    fn turn(speaker_id: usize) -> diarization::Segment {
        diarization::Segment {
            start: 0.0,
            end: 1.5,
            speaker_id,
        }
    }

    const CHECKPOINT: Checkpoint = Checkpoint::Region {
        start_sample: 32_000,
        last_frame: Some(24),
        no_speech: None,
    };

    const GPU: Setup = Setup { model: 1, gpu: Some(-1) };

    /// Same name, same size, other weights: what a model replaced in its folder looks like.
    #[test]
    fn a_replaced_model_file_is_another_model() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("model.gguf");
        let mut weights = (0..3_000_000u32).map(|value| value as u8).collect::<Vec<_>>();
        std::fs::write(&path, &weights).unwrap();
        let first = file_hash(&path);
        let moved = folder.path().join("renamed.gguf");
        std::fs::copy(&path, &moved).unwrap();
        assert_eq!(file_hash(&moved), first);

        // The header is often the same in both; the tensors after it are not.
        weights[100_000..].iter_mut().for_each(|value| *value ^= 1);
        std::fs::write(&path, &weights).unwrap();
        assert_ne!(file_hash(&path), first);
        std::fs::write(&path, b"short").unwrap();
        assert_ne!(file_hash(&path), 0, "a file smaller than a block is hashed too");
    }

    #[test]
    fn another_voice_detection_model_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("vad.bin");
        let options = form(&[("vad_model", path.to_str().unwrap())]);
        std::fs::write(&path, b"old").unwrap();
        let state = Origin::new(&options, GPU, &[0.5], &[]).state(CHECKPOINT);
        assert!(Origin::new(&options, GPU, &[0.5], &[]).checkpoint(&state).is_ok());
        std::fs::write(&path, b"new").unwrap();
        assert!(Origin::new(&options, GPU, &[0.5], &[]).checkpoint(&state).is_err());
    }

    #[test]
    fn the_same_request_gets_its_checkpoint_back() {
        let samples = [0.25f32, -0.5, 0.125];
        let first = form(&[("language", "en"), ("vad_model", "/a/vad.bin"), ("stream", "true")]);
        let state = Origin::new(&first, GPU, &samples, &[turn(0)]).state(CHECKPOINT);
        // Another folder, another thread count, and the field itself: the same transcription.
        let second = form(&[
            ("language", "en"),
            ("vad_model", "/b/vad.bin"),
            ("n_threads", "8"),
            ("resume_from", &state),
        ]);
        let origin = Origin::new(&second, GPU, &samples, &[turn(0)]);
        assert_eq!(origin.checkpoint(&state), Ok(CHECKPOINT));
    }

    #[test]
    fn anything_that_changes_the_text_is_refused() {
        let samples = [0.25f32, -0.5, 0.125];
        let options = form(&[("language", "en")]);
        let origin = Origin::new(&options, GPU, &samples, &[turn(0)]);
        let state = origin.state(CHECKPOINT);
        let others = [
            Origin::new(&form(&[("language", "he")]), GPU, &samples, &[turn(0)]),
            Origin::new(
                &form(&[("language", "en"), ("translate", "true")]),
                GPU,
                &samples,
                &[turn(0)],
            ),
            Origin::new(
                &form(&[("language", "en"), ("new_option", "1")]),
                GPU,
                &samples,
                &[turn(0)],
            ),
            Origin::new(&options, Setup { model: 2, ..GPU }, &samples, &[turn(0)]),
            Origin::new(&options, Setup { gpu: None, ..GPU }, &samples, &[turn(0)]),
            Origin::new(&options, Setup { gpu: Some(1), ..GPU }, &samples, &[turn(0)]),
            Origin {
                engine: origin.engine + 1,
                ..origin.clone()
            },
            Origin::new(&options, GPU, &[0.25, -0.5, 0.25], &[turn(0)]),
            Origin::new(&options, GPU, &samples[..2], &[turn(0)]),
            Origin::new(&options, GPU, &samples, &[turn(1)]),
            Origin::new(&options, GPU, &samples, &[]),
        ];
        for other in others {
            assert!(other.checkpoint(&state).is_err(), "{other:?}");
        }
        assert!(origin.checkpoint("").is_err());
        assert!(origin.checkpoint("{}").is_err());
    }
}
