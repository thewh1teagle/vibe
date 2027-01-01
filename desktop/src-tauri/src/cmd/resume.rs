//! Continuing a stopped transcription: what the app is told, and how an engine that cannot is caught.

use serde::Serialize;

use crate::cmd::transcribe::TranscribeOptions;
use crate::cmd::CommandError;
use crate::server::ServerEvent;

/// The engine cannot go on from the checkpoint: the file or an option changed, or it predates them.
const CANNOT_RESUME: &str = "cannot_resume";

/// Told to the main window when everything streamed so far is done and can be continued from.
#[derive(Debug, Clone, Serialize)]
pub(super) struct CheckpointReached {
    /// Opaque; goes back as `resume_from`.
    pub state: String,
    /// Seconds of audio behind it.
    pub time: f64,
    /// How many segments this run has streamed before it.
    pub segments: usize,
}

/// Whether the engine started the file over although it was asked to continue. Its first progress
/// or segment would otherwise be joined to text it is about to repeat.
pub(super) fn started_over(options: &TranscribeOptions, resumed: bool, event: &ServerEvent) -> bool {
    options.resume_from.is_some()
        && !resumed
        && matches!(
            event,
            ServerEvent::Progress { .. }
                | ServerEvent::Segment { .. }
                | ServerEvent::Checkpoint { .. }
                | ServerEvent::Result { .. }
        )
}

pub(super) fn engine_too_old() -> CommandError {
    CommandError {
        code: CANNOT_RESUME.to_string(),
        message: "the engine does not support continuing a transcription".to_string(),
    }
}

/// A run that continues does not go on in another setup, like the CPU after the GPU failed: the two
/// do not write quite the same text. The app starts the file over, or asks when it was edited.
pub(super) fn refused_in_new_setup(options: &TranscribeOptions) -> Option<CommandError> {
    options.resume_from.as_ref().map(|_| CommandError {
        code: CANNOT_RESUME.to_string(),
        message: "the model was loaded in another setup".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_run_that_continues_is_refused_after_the_model_moved_to_the_cpu() {
        let options = |resume_from: Option<&str>| -> TranscribeOptions {
            serde_json::from_value(serde_json::json!({ "path": "/a.wav", "resume_from": resume_from })).unwrap()
        };
        let refused = refused_in_new_setup(&options(Some("state"))).unwrap();
        assert_eq!(refused.code, "cannot_resume");
        assert!(refused_in_new_setup(&options(None)).is_none());
    }

    #[test]
    fn an_engine_that_ignores_the_checkpoint_is_caught_before_its_first_line() {
        let options = |resume_from: Option<&str>| -> TranscribeOptions {
            serde_json::from_value(serde_json::json!({ "path": "/a.wav", "resume_from": resume_from })).unwrap()
        };
        let asked = options(Some("state"));
        let progress = ServerEvent::Progress { progress: 0 };
        let result = ServerEvent::Result { text: String::new() };
        let stage = ServerEvent::Stage {
            stage: "preparing".into(),
        };
        assert!(started_over(&asked, false, &progress));
        assert!(started_over(&asked, false, &result));
        assert!(!started_over(&asked, false, &stage), "it may still say it resumed");
        assert!(!started_over(&asked, true, &progress));
        assert!(!started_over(&options(None), false, &progress));
    }
}
