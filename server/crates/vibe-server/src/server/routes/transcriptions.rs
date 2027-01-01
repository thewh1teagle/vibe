use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::multipart::Field;
use axum::extract::{Multipart, State};
use axum::http::StatusCode;
use axum::response::Response;
use tokio::io::AsyncWriteExt;

use crate::server::transcription::{AudioSource, TranscriptionRequest};
use crate::server::{error, AppState, MAX_UPLOAD_SIZE};

/// Every form field but `file` is a short option (a language, a path, a prompt).
const MAX_FIELD_SIZE: usize = 64 << 10;

/// How long a request waits for the model before it is turned away as busy: long enough
/// for a cancelled transcription to notice and let go, short enough that a client queued
/// behind a real one hears about it.
const MODEL_WAIT: Duration = Duration::from_secs(15);

/// Set to `1` by a client on the same machine (the desktop app does) to let requests name
/// the audio by `path` instead of uploading it. Off by default: the field makes the server
/// open any file its user can read, which a server reachable by others must not offer.
const ALLOW_LOCAL_PATH_ENV: &str = "VIBE_SERVER_ALLOW_LOCAL_PATH";

#[derive(Clone, Copy)]
struct Limits {
    file: usize,
    field: usize,
    local_path: bool,
}

impl Limits {
    /// `path` is for a client on this machine. A web page whose hostname was rebound to
    /// 127.0.0.1 also reaches the server, but its requests carry that hostname: only a
    /// loopback `Host` (or none, as HTTP/1.0 tools send) may name a local file.
    fn for_host(mut self, headers: &axum::http::HeaderMap) -> Self {
        self.local_path &= headers
            .get(axum::http::header::HOST)
            .is_none_or(|host| host.to_str().is_ok_and(is_loopback_host));
        self
    }
}

/// Whether a `Host` header names this machine by a loopback literal or `localhost`.
fn is_loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn limits() -> Limits {
    Limits {
        file: MAX_UPLOAD_SIZE,
        field: MAX_FIELD_SIZE,
        local_path: std::env::var(ALLOW_LOCAL_PATH_ENV).as_deref() == Ok("1"),
    }
}

/// The multipart form of a transcription request. Exactly one of `file` and `path` names
/// the audio; every other field is optional.
#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
pub(in crate::server) struct TranscriptionForm {
    /// The audio or video to transcribe, uploaded.
    #[schema(value_type = Option<String>, format = Binary)]
    file: Option<String>,
    /// Instead of `file`: the absolute path of an audio or video file on the server's own
    /// machine, read in place with no upload and no temporary copy. Accepted only when the
    /// server was started with `VIBE_SERVER_ALLOW_LOCAL_PATH=1`; otherwise `invalid_request`.
    path: Option<String>,
    /// `true` answers with newline-delimited JSON events (`stage`, `progress`, `segment`,
    /// `result`, `error`) as the work advances.
    stream: Option<bool>,
    /// `json` (default), `verbose_json`, `text`, `srt` or `vtt`.
    response_format: Option<String>,
    language: Option<String>,
    detect_language: Option<bool>,
    translate: Option<bool>,
    prompt: Option<String>,
    temperature: Option<f32>,
    n_threads: Option<i32>,
    max_text_ctx: Option<i32>,
    word_timestamps: Option<bool>,
    max_segment_len: Option<i32>,
    /// `greedy` (default) or `beam_search`.
    sampling_strategy: Option<String>,
    best_of: Option<i32>,
    beam_size: Option<i32>,
    /// Path of a VAD model on the server's machine. Required by every engine but Whisper,
    /// and by `stable_timestamps`.
    vad_model: Option<String>,
    stable_timestamps: Option<bool>,
    /// Path of a diarization model on the server's machine; adds speakers to the result.
    diarize_model: Option<String>,
    /// The most speakers to tell apart, at least 1. Those who talked the most are kept, and the
    /// speech of anyone else goes to the most likely of them, so a quiet person can be lost when
    /// one voice was taken for two. A limit, not an exact count: fewer may be found. Without it, as
    /// many as the diarization model knows. Only used with `diarize_model`.
    #[schema(minimum = 1)]
    max_speakers: Option<u32>,
    enhance_audio: Option<bool>,
}

#[utoipa::path(
    post,
    path = "/v1/audio/transcriptions",
    request_body(content = TranscriptionForm, content_type = "multipart/form-data"),
    responses(
        (status = 200, description = "Transcription result"),
        (status = 400, description = "Invalid request (`invalid_request`) or audio (`invalid_audio`)", body = crate::server::ErrorResponse),
        (status = 429, description = "`busy`: another transcription still held the model after a 15 s wait", body = crate::server::ErrorResponse),
        (status = 500, description = "`gpu_error` (a GPU backend failed; the same request may work after reloading the model with `no_gpu`), `gpu_out_of_memory`, `out_of_memory` or `internal_error`", body = crate::server::ErrorResponse),
        (status = 503, description = "`no_model`: no model loaded", body = crate::server::ErrorResponse),
        (status = 507, description = "`disk_full`: no room in the temporary folder for the upload or the converted audio", body = crate::server::ErrorResponse)
    )
)]
pub(in crate::server) async fn transcriptions(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    multipart: Multipart,
) -> Response {
    // From here until the response is done the model is in use, as far as the idle timer
    // is concerned: an upload or a conversion longer than the timeout must not find it gone.
    let activity = state.unload_timeout.begin_request();
    // The upload is read before the model is taken: a slow upload must not hold the lock
    // and keep every other request waiting while the bytes trickle in.
    let request = match parse_multipart(multipart, limits().for_host(&headers), &std::env::temp_dir()).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let lease = state.unload_timeout.acquire_within(state.inner.clone(), activity, MODEL_WAIT);
    let Some(model) = lease.await else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "busy",
            "server is busy with another transcription",
        );
    };
    match crate::server::transcription::transcribe(state.config, model, request).await {
        Ok(response) => response,
        Err(response) => response,
    }
}

fn invalid(message: &str) -> Response {
    error(StatusCode::BAD_REQUEST, "invalid_request", message)
}

/// Read the form. The `file` field goes straight to a temp file as it arrives, so the
/// upload is never held in memory; that file is deleted when the returned request drops,
/// and on every early return here, including a client that disconnects mid-upload (the
/// handler future is dropped, and the temp path with it). A `path` field names a local
/// file instead, which is only ever read.
async fn parse_multipart(mut multipart: Multipart, limits: Limits, dir: &Path) -> Result<TranscriptionRequest, Response> {
    let mut file = None;
    let mut form = HashMap::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|err| invalid(&format!("invalid multipart form: {err}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        if name == "file" {
            // A repeated field replaces the earlier one, whose temp file is removed here.
            file = Some(save_to_temp_file(field, limits.file, dir).await?);
        } else {
            let value = read_text(field, limits.field)
                .await
                .map_err(|message| invalid(&format!("form field '{name}': {message}")))?;
            form.insert(name, value);
        }
    }

    let file = match (file, form.remove("path").filter(|path| !path.is_empty())) {
        (Some(_), Some(_)) => return Err(invalid("send the audio as 'file' or as 'path', not both")),
        (Some(upload), None) => AudioSource::Upload(upload),
        (None, Some(path)) => AudioSource::Local(local_path(&path, limits.local_path).map_err(|message| invalid(&message))?),
        (None, None) => return Err(invalid("missing or invalid 'file' field")),
    };
    Ok(TranscriptionRequest { file, form })
}

/// The `path` field, checked: allowed at all, absolute, and a regular file right now.
fn local_path(value: &str, allowed: bool) -> Result<PathBuf, String> {
    if !allowed {
        return Err(format!(
            "'path' is not enabled on this server; upload the audio as 'file', or start the server with {ALLOW_LOCAL_PATH_ENV}=1"
        ));
    }
    let path = PathBuf::from(value);
    if !path.is_absolute() {
        return Err("'path' must be an absolute path".to_string());
    }
    if !path.is_file() {
        return Err(format!("'path' is not an existing file: {}", path.display()));
    }
    Ok(path)
}

async fn save_to_temp_file(mut field: Field<'_>, limit: usize, dir: &Path) -> Result<tempfile::TempPath, Response> {
    let failed = |err: std::io::Error| {
        tracing::error!("failed to store upload in {}: {err}", dir.display());
        if crate::failure::is_disk_full(&err) {
            return error(
                StatusCode::INSUFFICIENT_STORAGE,
                "disk_full",
                &format!(
                    "not enough disk space in the temporary folder {} to store the uploaded file",
                    dir.display()
                ),
            );
        }
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &format!("failed to store uploaded file: {err}"),
        )
    };
    let (file, path) = tempfile::Builder::new()
        .prefix("vibe-upload-")
        .tempfile_in(dir)
        .map_err(failed)?
        .into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut size = 0usize;
    while let Some(chunk) = field
        .chunk()
        .await
        .map_err(|err| invalid(&format!("missing or invalid 'file' field: {err}")))?
    {
        size = size.saturating_add(chunk.len());
        if size > limit {
            return Err(invalid("uploaded file is too large"));
        }
        file.write_all(&chunk).await.map_err(failed)?;
    }
    file.flush().await.map_err(failed)?;
    // Close the handle before ffmpeg opens the path (Windows sharing rules).
    drop(file.into_std().await);
    Ok(path)
}

async fn read_text(mut field: Field<'_>, limit: usize) -> Result<String, String> {
    let mut value = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(|err| err.to_string())? {
        if value.len() + chunk.len() > limit {
            return Err(format!("larger than {limit} bytes"));
        }
        value.extend_from_slice(&chunk);
    }
    // As before, a value that is not text reads as empty, i.e. not set.
    Ok(String::from_utf8(value).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use axum::body::{Body, Bytes};
    use axum::extract::FromRequest;
    use axum::http::Request;

    use super::*;

    const BOUNDARY: &str = "vibe-test-boundary";

    fn part(name: &str, filename: Option<&str>, body: &[u8]) -> Vec<u8> {
        let disposition = match filename {
            Some(filename) => format!("form-data; name=\"{name}\"; filename=\"{filename}\""),
            None => format!("form-data; name=\"{name}\""),
        };
        let mut out = format!("--{BOUNDARY}\r\nContent-Disposition: {disposition}\r\n\r\n").into_bytes();
        out.extend_from_slice(body);
        out.extend_from_slice(b"\r\n");
        out
    }

    fn end() -> Vec<u8> {
        format!("--{BOUNDARY}--\r\n").into_bytes()
    }

    async fn multipart(body: Body) -> Multipart {
        let request = Request::post("/")
            .header("content-type", format!("multipart/form-data; boundary={BOUNDARY}"))
            .body(body)
            .unwrap();
        Multipart::from_request(request, &()).await.unwrap()
    }

    const SMALL: Limits = Limits {
        file: 1024,
        field: 64,
        local_path: false,
    };
    const LOCAL: Limits = Limits {
        file: 1024,
        field: 4096,
        local_path: true,
    };

    #[allow(clippy::result_large_err)]
    async fn parse_path(value: &str, limits: Limits) -> Result<TranscriptionRequest, Response> {
        let dir = tempfile::tempdir().unwrap();
        let mut body = part("language", None, b"en");
        body.extend(part("path", None, value.as_bytes()));
        body.extend(end());
        let result = parse_multipart(multipart(Body::from(body)).await, limits, dir.path()).await;
        assert!(is_empty(&dir), "a path request wrote to the temp folder");
        result
    }

    async fn message(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "invalid_request");
        body["error"]["message"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn a_local_path_is_read_in_place_and_left_alone() {
        let audio = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(audio.path(), b"RIFF-not-really").unwrap();
        let request = parse_path(audio.path().to_str().unwrap(), LOCAL).await.ok().unwrap();
        assert!(matches!(&request.file, AudioSource::Local(path) if path == audio.path()));
        assert_eq!(request.file.path(), audio.path());
        // `path` named the audio; it is not an option for the engine.
        assert!(!request.form.contains_key("path"));
        assert_eq!(request.form.get("language").map(String::as_str), Some("en"));
        drop(request);
        assert!(audio.path().exists(), "the user's file was deleted with the request");
    }

    #[test]
    fn only_a_loopback_host_may_name_a_local_file() {
        for host in ["127.0.0.1:3022", "localhost:3022", "LOCALHOST", "[::1]:3022", "127.0.0.1"] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in [
            "evil.example:3022",
            "127.0.0.1.evil.example",
            "192.168.1.5:3022",
            "",
            "localhost.evil.example:80",
        ] {
            assert!(!is_loopback_host(host), "{host}");
        }
        let allowed = Limits {
            file: 1,
            field: 1,
            local_path: true,
        };
        let mut headers = axum::http::HeaderMap::new();
        assert!(allowed.for_host(&headers).local_path);
        headers.insert(axum::http::header::HOST, "rebound.example:3022".parse().unwrap());
        assert!(!allowed.for_host(&headers).local_path);
        headers.insert(axum::http::header::HOST, "127.0.0.1:3022".parse().unwrap());
        assert!(allowed.for_host(&headers).local_path);
    }

    #[tokio::test]
    async fn a_local_path_needs_the_server_to_allow_it() {
        let audio = tempfile::NamedTempFile::new().unwrap();
        let response = parse_path(audio.path().to_str().unwrap(), SMALL).await.err().unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(message(response).await.contains("VIBE_SERVER_ALLOW_LOCAL_PATH=1"));
    }

    #[tokio::test]
    async fn a_local_path_must_be_an_absolute_existing_file() {
        let relative = parse_path("recordings/a.wav", LOCAL).await.err().unwrap();
        assert_eq!(relative.status(), StatusCode::BAD_REQUEST);
        assert!(message(relative).await.contains("absolute"));

        let dir = tempfile::tempdir().unwrap();
        let folder = parse_path(dir.path().to_str().unwrap(), LOCAL).await.err().unwrap();
        assert!(message(folder).await.contains("not an existing file"));
        let missing = dir.path().join("gone.wav");
        let missing = parse_path(missing.to_str().unwrap(), LOCAL).await.err().unwrap();
        assert!(message(missing).await.contains("not an existing file"));
    }

    #[tokio::test]
    async fn a_file_and_a_path_together_are_refused() {
        let audio = tempfile::NamedTempFile::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut body = part("path", None, audio.path().to_str().unwrap().as_bytes());
        body.extend(part("file", Some("a.wav"), b"data"));
        body.extend(end());
        let response = parse_multipart(multipart(Body::from(body)).await, LOCAL, dir.path())
            .await
            .err()
            .unwrap();
        assert!(message(response).await.contains("not both"));
        assert!(is_empty(&dir), "temp file left behind after a refused request");
    }

    #[tokio::test]
    async fn file_and_fields_are_read_and_the_temp_file_goes_with_the_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut body = part("language", None, b"en");
        body.extend(part("file", Some("a.wav"), b"RIFF-not-really"));
        body.extend(end());
        let request = parse_multipart(multipart(Body::from(body)).await, SMALL, dir.path())
            .await
            .ok()
            .unwrap();
        assert_eq!(request.form.get("language").map(String::as_str), Some("en"));
        assert!(matches!(request.file, AudioSource::Upload(_)));
        let path: PathBuf = request.file.path().to_path_buf();
        assert_eq!(std::fs::read(&path).unwrap(), b"RIFF-not-really");
        drop(request);
        assert!(!path.exists(), "temp file left behind after success");
        assert!(is_empty(&dir));
    }

    /// The body is a 25 MB stream against a 1 KiB limit; it must be refused a little past
    /// the limit, not after pulling (and holding) the whole thing. Chunks arrive one per poll
    /// as they would off a socket (multer drains whatever is ready at once).
    #[tokio::test]
    async fn an_oversized_file_is_rejected_while_streaming() {
        let pulled = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&pulled);
        let head = part("file", Some("big.bin"), b"");
        let head = Bytes::from(head[..head.len() - 2].to_vec());
        let chunks = futures_util::stream::iter(0..100_000usize).then(move |i| {
            counter.fetch_add(1, Ordering::SeqCst);
            let head = head.clone();
            async move {
                tokio::task::yield_now().await;
                Ok::<_, std::io::Error>(if i == 0 { head } else { Bytes::from(vec![b'x'; 256]) })
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let result = parse_multipart(multipart(Body::from_stream(chunks)).await, SMALL, dir.path()).await;
        let response = result.err().expect("oversized upload accepted");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(
            pulled.load(Ordering::SeqCst) < 50,
            "read {} chunks",
            pulled.load(Ordering::SeqCst)
        );
        assert!(is_empty(&dir), "temp file left behind after error");
    }

    #[tokio::test]
    async fn a_body_that_ends_mid_file_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut body = part("file", Some("a.wav"), b"partial");
        body.truncate(body.len() - 2);
        let result = parse_multipart(multipart(Body::from(body)).await, SMALL, dir.path()).await;
        assert!(result.is_err());
        assert!(is_empty(&dir), "temp file left behind after a cut-off upload");
    }

    #[tokio::test]
    async fn an_oversized_form_field_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut body = part("prompt", None, &[b'a'; 65]);
        body.extend(part("file", Some("a.wav"), b"data"));
        body.extend(end());
        let response = parse_multipart(multipart(Body::from(body)).await, SMALL, dir.path())
            .await
            .err()
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_missing_file_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut body = part("language", None, b"en");
        body.extend(end());
        let response = parse_multipart(multipart(Body::from(body)).await, SMALL, dir.path())
            .await
            .err()
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    /// A client that goes away mid-upload: the server drops the handler future while the
    /// file is half written, and the temp file must go with it.
    #[tokio::test]
    async fn a_disconnect_mid_upload_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let head = Bytes::from(part("file", Some("a.wav"), b"first bytes"));
        let head = head.slice(..head.len() - 2);
        let chunks = futures_util::stream::iter([Ok::<_, std::io::Error>(head)]).chain(futures_util::stream::pending());
        let parse = parse_multipart(multipart(Body::from_stream(chunks)).await, SMALL, dir.path());
        let mut parse = Box::pin(parse);
        let pending = tokio::time::timeout(std::time::Duration::from_millis(100), &mut parse).await;
        assert!(pending.is_err(), "upload finished without its end");
        assert!(!is_empty(&dir), "upload was not being written to disk");
        drop(parse);
        assert!(is_empty(&dir), "temp file left behind after a disconnect");
    }

    fn is_empty(dir: &tempfile::TempDir) -> bool {
        std::fs::read_dir(dir.path()).unwrap().next().is_none()
    }

    use futures_util::StreamExt;
}
