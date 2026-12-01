use super::{decode_event_reader, ServerEvent};
use bytes::Bytes;
use futures_util::{stream, StreamExt};
use tokio_util::io::StreamReader;

const EVENTS: &str = concat!(
    "{\"type\":\"progress\",\"progress\":25}\n",
    "{\"type\":\"segment\",\"start\":0.0,\"end\":1.5,\"text\":\"hello\",\"speaker\":null}\n",
    "{\"type\":\"result\",\"text\":\"hello\"}\n",
);

#[tokio::test]
async fn decodes_events_across_arbitrary_chunk_boundaries() {
    for chunk_size in 1..EVENTS.len() {
        let chunks = EVENTS
            .as_bytes()
            .chunks(chunk_size)
            .map(|chunk| Ok::<_, std::io::Error>(Bytes::copy_from_slice(chunk)))
            .collect::<Vec<_>>();
        let events = decode_event_reader(StreamReader::new(stream::iter(chunks)))
            .collect::<Vec<_>>()
            .await;

        assert_eq!(events.len(), 3, "chunk size {chunk_size}");
        assert!(matches!(events[0], Ok(ServerEvent::Progress { progress: 25 })));
        assert!(matches!(events[1], Ok(ServerEvent::Segment { ref text, .. }) if text == "hello"));
        assert!(matches!(events[2], Ok(ServerEvent::Result { ref text }) if text == "hello"));
    }
}

#[test]
fn a_segment_line_parses_with_and_without_words() {
    // An older server sends no `words` at all.
    let old = r#"{"type":"segment","start":0.0,"end":1.5,"text":"hello","no_speech_prob":0.1}"#;
    let Ok(ServerEvent::Segment { words, speaker, .. }) = serde_json::from_str(old) else {
        panic!("segment without words did not parse");
    };
    assert!(words.is_none());
    assert!(speaker.is_none());

    let new = concat!(
        r#"{"type":"segment","start":1.2,"end":2.5,"text":"Hello world.","no_speech_prob":0.0,"speaker":1,"#,
        r#""words":[{"start":1.2,"end":1.7,"text":" Hello"},{"start":1.8,"end":2.5,"text":" world."}]}"#,
    );
    let Ok(ServerEvent::Segment { words, speaker, .. }) = serde_json::from_str(new) else {
        panic!("segment with words did not parse");
    };
    assert_eq!(speaker, Some(1));
    assert_eq!(
        words.unwrap(),
        [
            super::ServerWord {
                start: 1.2,
                end: 1.7,
                text: " Hello".into(),
            },
            super::ServerWord {
                start: 1.8,
                end: 2.5,
                text: " world.".into(),
            },
        ]
    );
}

#[tokio::test]
async fn reports_invalid_json_instead_of_dropping_it() {
    let chunks = stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(b"not json\n"))]);
    let events = decode_event_reader(StreamReader::new(chunks)).collect::<Vec<_>>().await;

    assert_eq!(events.len(), 1);
    assert!(events[0].is_err());
}

#[tokio::test]
async fn accepts_result_lines_larger_than_the_default_codec_limit() {
    let text = "a".repeat(16 * 1024);
    let line = format!("{{\"type\":\"result\",\"text\":\"{text}\"}}\n");
    let chunks = stream::iter([Ok::<_, std::io::Error>(Bytes::from(line))]);
    let events = decode_event_reader(StreamReader::new(chunks)).collect::<Vec<_>>().await;

    assert!(matches!(events.as_slice(), [Ok(ServerEvent::Result { text: result })] if result == &text));
}

#[test]
fn stderr_tail_keeps_the_newest_output() {
    let mut tail = super::StderrTail::default();
    for index in 0..2000 {
        tail.push(&format!("line {index}\n"));
    }
    let snapshot = tail.snapshot();

    assert!(snapshot.len() <= super::StderrTail::LIMIT);
    // The crash message is the last thing a dying child writes, so that is the
    // end that has to survive the cap.
    assert!(snapshot.ends_with("line 1999"), "{snapshot}");
    assert!(!snapshot.contains("line 0\n"), "{snapshot}");
}

#[test]
fn stderr_tail_reports_a_read_failure_instead_of_looking_empty() {
    let mut tail = super::StderrTail::default();
    tail.finish(Some("stream did not contain valid UTF-8".to_string()));

    assert!(tail.is_finished());
    assert!(tail.snapshot().contains("stream did not contain valid UTF-8"));
}

#[test]
fn audio_is_sent_as_an_absolute_path() {
    let absolute = std::env::temp_dir().join("meeting recording.m4a");
    assert_eq!(
        super::local_path_field(&absolute).as_deref(),
        Some(absolute.to_str().unwrap())
    );
    // A relative path is resolved against the working directory rather than uploaded.
    let relative = super::local_path_field(std::path::Path::new("clip.wav")).unwrap();
    assert!(std::path::Path::new(&relative).is_absolute(), "{relative}");
    assert!(relative.ends_with("clip.wav"));
    // Nothing to make absolute: the upload is the fallback.
    assert_eq!(super::local_path_field(std::path::Path::new("")), None);
}

#[cfg(unix)]
#[test]
fn a_path_that_is_not_utf8_falls_back_to_an_upload() {
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new("/tmp").join(std::ffi::OsStr::from_bytes(b"rec-\xff.wav"));
    assert_eq!(super::local_path_field(&path), None);
}

#[test]
fn a_failed_load_keeps_the_servers_error_code() {
    let error = super::LoadError::from_response_body(r#"{"error":{"code":"gpu_error","message":"vulkan device lost"}}"#);
    assert_eq!((error.code.as_str(), error.died), ("gpu_error", false));
    assert_eq!(error.message, "vulkan device lost");

    let coded = super::LoadError::from_response_body(r#"{"error":{"message":"no code"}}"#);
    assert_eq!(coded.code, "internal_error");

    let plain = super::LoadError::from_response_body("<html>502</html>");
    assert_eq!(plain.code, "internal_error");
    assert!(plain.message.contains("<html>502</html>"));

    let died = super::LoadError::died("vibe-server process died during model loading (exited with code 1)".into());
    assert!(died.died);
}

#[test]
fn only_a_server_from_before_local_paths_gets_an_upload() {
    let error = |code: &str, message: &str| super::ServerApiError {
        code: code.to_string(),
        message: message.to_string(),
    };
    // What vibe-server 0.6.17 answers a request without a `file` part.
    assert!(super::predates_local_paths(&error(
        "invalid_request",
        "missing or invalid 'file' field"
    )));
    assert!(!super::predates_local_paths(&error(
        "invalid_request",
        "path is not an existing regular file"
    )));
    assert!(!super::predates_local_paths(&error(
        "invalid_audio",
        "missing or invalid 'file' field"
    )));
    assert!(!super::predates_local_paths(&error(
        "busy",
        "another transcription is running"
    )));
}
