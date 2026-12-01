//! Language detection: one encoder pass and one decoder step over the start
//! of the audio, reading the language tokens' logits.

use crate::decode::decode;
use crate::encode::{encode, Runtime};
use crate::lang;
use crate::model::Model;
use crate::state::State;
use crate::Error;

/// `whisper_lang_auto_detect_with_state`.
pub(crate) fn lang_auto_detect(model: &Model, state: &mut State, rt: &mut Runtime, n_threads: i32) -> Result<i32, Error> {
    let span = tracing::info_span!("lang_detect");
    let _guard = span.enter();

    if state.mel.n_len_org <= 0 {
        return Err(Error::LanguageDetection);
    }
    encode(model, state, rt, 0, n_threads)?;

    state.kv_self.seq_rm(0, 0, -1);
    state.batch.prep_prompt(&[model.vocab.token_sot], 0, 0);
    let batch = std::mem::take(&mut state.batch);
    decode(model, state, rt, &batch, n_threads)?;
    state.batch = batch;

    let mut best = (f32::NEG_INFINITY, -1i32);
    for id in 0..lang::LANGUAGES.len() {
        let logit = state.logits[model.vocab.token_lang(id) as usize];
        if logit > best.0 {
            best = (logit, id as i32);
        }
    }
    if best.1 < 0 {
        return Err(Error::LanguageDetection);
    }
    tracing::info!(lang = lang::lang_str(best.1 as usize), "auto-detected language");
    Ok(best.1)
}
