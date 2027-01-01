//! Facts about the transcription in progress that the webview does not know or cannot report:
//! which engine and device it runs on, and that it was still going when the app quit.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use serde_json::{json, Map, Value};

const ENGINES: &[&str] = &["whisper", "parakeet", "nemotron", "zipformer"];

/// The words the names of distributed models are made of. A name with any other word in it is
/// somebody's own and is reported as `custom`. A test holds this against the bundled catalog.
const MODEL_WORDS: &[&str] = &[
    "ggml",
    "whisper",
    "large",
    "medium",
    "small",
    "base",
    "tiny",
    "distil",
    "turbo",
    "en",
    "v1",
    "v2",
    "v3",
    "q4",
    "q5",
    "q8",
    "0",
    "2",
    "1",
    "k",
    "m",
    "parakeet",
    "tdt",
    "orukeet",
    "nemotron",
    "asr",
    "streaming",
    "diarization",
    "zipformer2",
    "66m",
    "6b",
    "3",
    "5",
    "silero",
    "v6",
    "nb",
    "kb",
    "he",
    "sk",
    "model",
    "bin",
    "gguf",
];

/// The languages in the names of the TinyASR models, `tinyasr-en-ru-uk.tzf.gz`. Apart from the words
/// above: many of them are ordinary words that somebody's own file could be made of.
const TINYASR_LANGUAGES: &str = "am ar az af as ba be bg bn bs cs da de el en es et fa fi fr gu he hi hr hu hy id is it ja ka kk km kn ko ku ky lo lt lv mk ml mn mr ms my nl no or pa pl pt ro ru si sk sl sq sr sv ta te tg th tk tr tt uk ur uz vi yue zh";

/// How many finished attempts are remembered, for starts that arrive after their own outcome.
const MAX_ENDED: usize = 256;

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

#[derive(Default)]
struct State {
    /// Model path to engine, as the server named it. Paths stay here; only the engine is sent.
    engines: HashMap<String, &'static str>,
    loaded: Option<Loaded>,
    attempts: HashMap<String, Attempt>,
    ended: VecDeque<String>,
}

struct Loaded {
    engine: &'static str,
    device: &'static str,
}

struct Attempt {
    props: Map<String, Value>,
    started: Instant,
}

/// The server told which engine runs this model.
pub fn remember_engine(model_path: &str, engine: &str) {
    let Some(engine) = ENGINES.iter().find(|known| **known == engine) else {
        return;
    };
    if let Ok(mut state) = STATE.lock() {
        state.engines.insert(model_path.to_string(), engine);
    }
}

/// A model is about to be loaded, with the GPU allowed or not. `gpu` means allowed: the server
/// does not say when it found no usable GPU and ran on the CPU anyway.
pub fn model_loading(model_path: &str, gpu: bool) {
    if let Ok(mut state) = STATE.lock() {
        state.loading(model_path, gpu);
    }
}

/// `model_load_failed`: the code and message of the failure, and what was being loaded.
pub fn model_load_failed_props(error_code: &str, error_message: &str) -> Value {
    let mut props = Map::from_iter([
        ("error_code".to_string(), error_code.into()),
        ("error_message".to_string(), error_message.into()),
    ]);
    if let Ok(state) = STATE.lock() {
        state.add_engine(&mut props);
    }
    Value::Object(props)
}

/// Follow a webview event on its way out: starts and failures get the engine and device.
pub fn observe(event_name: &str, props: &mut Value) {
    if let (Ok(mut state), Some(props)) = (STATE.lock(), props.as_object_mut()) {
        state.observe(event_name, props);
    }
}

/// The props of a `transcribe_cancelled` for every attempt the app is quitting under.
pub fn take_unfinished() -> Vec<Value> {
    STATE.lock().map(|mut state| state.take_unfinished()).unwrap_or_default()
}

impl State {
    fn loading(&mut self, model_path: &str, gpu: bool) {
        let engine = self
            .engines
            .get(model_path)
            .copied()
            .unwrap_or_else(|| engine_from_name(model_path));
        let device = if gpu { "gpu" } else { "cpu" };
        self.loaded = Some(Loaded { engine, device });
    }

    fn add_engine(&self, props: &mut Map<String, Value>) {
        if let Some(loaded) = &self.loaded {
            props.insert("engine".to_string(), loaded.engine.into());
            props.insert("device".to_string(), loaded.device.into());
        }
    }

    fn observe(&mut self, event_name: &str, props: &mut Map<String, Value>) {
        if matches!(event_name, "transcribe_started" | "transcribe_failed") {
            self.add_engine(props);
        }
        let Some(id) = props.get("attempt_id").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        if event_name != "transcribe_started" {
            self.attempts.remove(&id);
            self.ended.push_back(id);
            if self.ended.len() > MAX_ENDED {
                self.ended.pop_front();
            }
        } else if !self.ended.contains(&id) {
            // The start waits for the audio's duration, so a short run can end before it arrives.
            let kept = ["attempt_id", "source", "file_ext"];
            let props = kept
                .iter()
                .filter_map(|key| props.get(*key).map(|value| (key.to_string(), value.clone())))
                .collect();
            let started = Instant::now();
            self.attempts.insert(id, Attempt { props, started });
        }
    }

    fn take_unfinished(&mut self) -> Vec<Value> {
        self.attempts
            .drain()
            .map(|(_, attempt)| {
                let mut props = attempt.props;
                props.insert("reason".to_string(), json!("quit"));
                props.insert("elapsed_seconds".to_string(), attempt.started.elapsed().as_secs().into());
                Value::Object(props)
            })
            .collect()
    }
}

fn file_name(model_path: &str) -> String {
    model_path.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase()
}

/// For a model the server never described, such as one that does not load. Anything that is not
/// GGUF goes to Whisper, as in the server.
fn engine_from_name(model_path: &str) -> &'static str {
    let name = file_name(model_path);
    if name.contains("orukeet") {
        return "parakeet";
    }
    if name.contains("tinyasr") {
        return "zipformer";
    }
    if let Some(engine) = ENGINES.iter().find(|engine| name.contains(**engine)) {
        return engine;
    }
    if name.ends_with(".bin") {
        "whisper"
    } else {
        "unknown"
    }
}

/// The model's file name when it is one that is distributed, `custom` otherwise. Never a path,
/// and never a name somebody gave their own file.
pub fn model_name(model_path: &str) -> String {
    let name = file_name(model_path);
    let distributed = name.len() <= 64 && name.split(['-', '_', '.']).all(|word| MODEL_WORDS.contains(&word));
    let tinyasr = name.strip_prefix("tinyasr-").is_some_and(|rest| {
        rest.trim_end_matches(".tzf.gz")
            .split('-')
            .all(|code| TINYASR_LANGUAGES.split(' ').any(|known| known == code))
    });
    if distributed || tinyasr {
        name
    } else {
        "custom".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observe(state: &mut State, name: &str, props: Value) -> Value {
        let mut props = props.as_object().unwrap().clone();
        state.observe(name, &mut props);
        Value::Object(props)
    }

    #[test]
    fn starts_and_failures_say_what_ran_and_never_which_file() {
        let mut state = State::default();
        let path = "/Users/alice/models/alice therapy.gguf";
        state.loading(path, true);
        let start = observe(&mut state, "transcribe_started", json!({ "attempt_id": "a" }));
        assert_eq!(start, json!({ "attempt_id": "a", "engine": "unknown", "device": "gpu" }));

        state.engines.insert(path.to_string(), "parakeet");
        state.loading(path, false);
        let failure = observe(&mut state, "transcribe_failed", json!({ "attempt_id": "a" }));
        assert_eq!(failure, json!({ "attempt_id": "a", "engine": "parakeet", "device": "cpu" }));

        let success = observe(&mut state, "transcribe_succeeded", json!({ "attempt_id": "a" }));
        assert_eq!(success, json!({ "attempt_id": "a" }), "the start already says it");
    }

    #[test]
    fn quitting_reports_only_the_attempt_still_running() {
        let mut state = State::default();
        for (id, end) in [
            ("a", "transcribe_succeeded"),
            ("b", "transcribe_failed"),
            ("c", "transcribe_cancelled"),
            ("d", "gpu_out_of_memory"),
        ] {
            observe(&mut state, "transcribe_started", json!({ "attempt_id": id }));
            observe(&mut state, end, json!({ "attempt_id": id }));
        }
        // A start that arrives after its own outcome is not a run in progress.
        observe(&mut state, "transcribe_failed", json!({ "attempt_id": "late" }));
        observe(&mut state, "transcribe_started", json!({ "attempt_id": "late" }));
        assert!(state.take_unfinished().is_empty());

        observe(
            &mut state,
            "transcribe_started",
            json!({ "attempt_id": "e", "source": "main", "file_ext": "mp3", "audio_duration_seconds": 9 }),
        );
        assert_eq!(
            state.take_unfinished(),
            [json!({ "attempt_id": "e", "source": "main", "file_ext": "mp3", "reason": "quit", "elapsed_seconds": 0 })]
        );
        assert!(state.take_unfinished().is_empty(), "reported once");
    }

    #[test]
    fn the_engine_is_guessed_from_the_name_only_as_a_family() {
        assert_eq!(
            engine_from_name("/Users/whisper/models/mine.gguf"),
            "unknown",
            "not from a folder"
        );
        assert_eq!(engine_from_name("C:\\models\\ggml-medium.bin"), "whisper");
        assert_eq!(engine_from_name("/m/orukeet-0.6b.gguf"), "parakeet");
        assert_eq!(engine_from_name("/m/tinyasr-he.tzf.gz"), "zipformer");
        assert_eq!(engine_from_name("/m/nemotron-3.5-asr-streaming-0.6b.gguf"), "nemotron");
    }

    #[test]
    fn model_name_never_leaks_a_path_or_a_personal_filename() {
        assert_eq!(
            model_name("/Users/alice/models/ggml-large-v3-turbo.bin"),
            "ggml-large-v3-turbo.bin"
        );
        assert_eq!(model_name("C:\\Users\\alice\\ggml-medium-q5_0.bin"), "ggml-medium-q5_0.bin");
        assert_eq!(model_name("/m/tinyasr-en-ru-uk.tzf.gz"), "tinyasr-en-ru-uk.tzf.gz");
        for path in [
            "/models/alice's therapy notes model.bin",
            "/models/ggml-alice.bin",
            "/models/acme-internal-v3.gguf",
            "/models/ggml-19850412.bin",
            "/models/tinyasr-alice.tzf.gz",
            "/models/модель.bin",
            "",
        ] {
            assert_eq!(model_name(path), "custom", "{path}");
        }
        assert_eq!(model_name(&format!("/models/{}bin", "ggml-".repeat(20))), "custom");
    }

    #[test]
    fn every_catalog_model_is_known_by_name() {
        let catalog: Value = serde_json::from_str(include_str!("../../../../website/public/models.json")).unwrap();
        let models = catalog["models"].as_array().unwrap();
        assert!(!models.is_empty());
        for model in models {
            let id = model["id"].as_str().unwrap();
            assert_ne!(model_name(id), "custom", "add the words of {id} to MODEL_WORDS");
            assert_ne!(engine_from_name(id), "unknown", "{id}");
        }
        for helper in catalog["helperModels"].as_array().into_iter().flatten() {
            let name = helper["filename"].as_str().unwrap();
            assert_ne!(model_name(name), "custom", "add the words of {name} to MODEL_WORDS");
        }
    }
}
