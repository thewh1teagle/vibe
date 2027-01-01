use axum::http::{header, HeaderMap};
use axum::response::IntoResponse;

const TEMPLATE: &str = r#"# vibe-server Local Transcription API

You are using vibe-server, a local transcription HTTP API on ggml.

Base URL: {{base_url}}
OpenAPI schema: {{base_url}}/openapi.json
Swagger docs: {{base_url}}/docs

Before calling the API, fetch the OpenAPI schema from /openapi.json and use it as the source of truth for routes, request fields, response shapes, errors, and supported options.

Recommended flow:

1. Call GET /health.
2. Call GET /ready.
3. If the server is not ready, load a model with the model loading endpoint described in /openapi.json.
4. Transcribe audio with the transcription endpoint described in /openapi.json.
5. Prefer the OpenAPI schema over this document whenever details differ.

Audio is sent to POST /v1/audio/transcriptions as the multipart `file` part. A client on the server's own machine can send the multipart text field `path` instead, holding the absolute path of the file, which the server then reads in place; this works only when the server was started with VIBE_SERVER_ALLOW_LOCAL_PATH=1 and is refused with invalid_request otherwise.

Errors are JSON, `{"error": {"code", "message"}}`. Codes worth acting on: `no_model` (load a model first), `busy` (another transcription held the model for 15 s; try again later), `gpu_error` and `gpu_out_of_memory` (load the model again with `"no_gpu": true` and retry), `out_of_memory` (pick a smaller model, or split a long file), `disk_full` (free space in the temporary folder named in the message), `invalid_audio` (the file could not be decoded).

Example:

~~~sh
curl {{base_url}}/health
curl {{base_url}}/openapi.json
~~~

If the API returns no_model, ask the user for a local whisper.cpp ggml model path and load it before transcribing.
"#;

#[utoipa::path(
    get,
    path = "/skill",
    responses((status = 200, description = "Agent instructions", content_type = "text/markdown"))
)]
pub(in crate::server) async fn skill(headers: HeaderMap) -> impl IntoResponse {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("127.0.0.1");
    (
        [("content-type", "text/markdown; charset=utf-8")],
        TEMPLATE.replace("{{base_url}}", &format!("http://{host}")),
    )
}
