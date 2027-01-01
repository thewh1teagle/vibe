# vibe-server Architecture 🧩

This document describes how vibe-server is structured internally and how the runtime behaves.

vibe-server is intentionally simple: one process, one model, one transcription at a time.

---

## Overview

vibe-server is a single-process Rust binary with two operating modes:

- `vibe-server transcribe <model.bin> <audio>`  
  One-shot local transcription, no server.

- `vibe-server serve [model.bin] --port <n>`  
  Long-running HTTP runner with an OpenAI-compatible API.

The server follows a **runner model**, not a shared service model:

- one owner process spawns vibe-server
- the owner manages lifecycle
- communication happens over local HTTP

This keeps ownership, shutdown, and scaling explicit and predictable.

---

## Runtime Components 🧱

High-level layout of the codebase:

- `crates/vibe-server/src/cli.rs`  
  CLI entrypoints:
    - `transcribe`
    - `serve`
    - `pull`

- `crates/vibe-server/src/audio.rs`  
  Audio decoding and normalization:
    - Converts input to `16kHz` mono `float32`
    - Fallback to `ffmpeg` for all other formats

- `crates/whisper-rs`  
  Rust/bindgen wrapper over `whisper.cpp`:
    - Segment callbacks
    - Progress callbacks
    - Abort callbacks for cancellation
    - Stable timestamp/VAD support

- `crates/nemotron-diarize-rs`  
  In-process NVIDIA Nemotron-3-Diarization (up to 8 speakers).

- `crates/vibe-server/src/server`  
  HTTP layer:
    - routing
    - model lifecycle
    - concurrency control
    - graceful shutdown

---

## Server Lifecycle 🔄

1. `server::serve` binds a TCP port
    - `--port 0` is supported for auto-assigned ports

2. Once bound, vibe-server prints exactly one machine-readable line to stdout:

```json
{ "status": "ready", "port": 52341 }
```

3. HTTP server begins handling requests

4. On `SIGINT` / `SIGTERM`:
    - stop accepting new connections
    - unload model by dropping the whisper context
    - exit cleanly

This design makes vibe-server easy to supervise from another process.

---

## API Surface 🌐

Lifecycle endpoints:

- `GET /health`  
  Always returns `200` when the process is alive.

- `GET /ready`
    - `200` when a model is loaded
    - `503` when no model is loaded

Model management:

- `POST /v1/models/load`  
  Loads a model from disk, replacing any existing model. `"no_gpu": true` keeps every engine (Whisper, Parakeet, Nemotron, Zipformer) on the CPU, and diarization with it.

- `DELETE /v1/models`  
  Unloads the current model (idempotent).

- `GET /v1/models`  
  Returns an OpenAI-style model list with 0 or 1 entries.

Transcription:

- `POST /v1/audio/transcriptions`  
  Multipart form. The audio is the `file` part, or, for a client on the same machine, the text field `path`: the absolute path of a file the server reads in place, with no upload and no temp copy. `path` is accepted only when the server runs with `VIBE_SERVER_ALLOW_LOCAL_PATH=1` (the desktop app sets it) and is `400 invalid_request` otherwise. Options:
    - `response_format`: `json`, `text`, `verbose_json`, `srt`, `vtt`
    - `stream`: `true|false`
    - `language`
    - `detect_language`
    - `prompt`
    - `enhance_audio`
    - `checkpoints`, `resume_from`: see [Continuing a stopped transcription](#continuing-a-stopped-transcription)

Documentation endpoints:

- `/docs`
- `/openapi.json`

---

## Transcription Execution Flow 🧠

1. The idle-unload timer is paused the moment the request arrives, so an upload or conversion longer than the timeout cannot lose the model it is about to use
2. Multipart `file` is streamed to a temp file on disk as it arrives (max size: `15 GiB`; other fields max `64 KiB` each). The temp file is removed when the request ends, on every path. A `path` request skips this
3. The transcription service then waits up to 15 s for the global model mutex (a cancelled transcription needs a moment to let go); only after that does the request fail with `429 busy`
4. If no model is loaded, request fails with `503`
5. Audio is decoded from that path via `audio::read_file_with_options` (a 16 kHz mono s16 WAV directly, anything else through ffmpeg, which writes raw samples to a pipe; nothing touches the disk); ffmpeg is looked up in `VIBE_SERVER_FFMPEG_PATH`, then next to the executable, then on PATH
6. Transcription runs via `Context::transcribe_stream(...)`
    - non-stream requests still use the stream-capable path
    - client disconnect triggers the abort callback; in stream mode it also kills a running ffmpeg conversion and skips diarization and decoding that nobody waits for
7. Output is formatted based on `response_format`:
    - `json`: `{ "text": "..." }`
    - `verbose_json`: text + timestamped segments
    - `text`, `srt`, `vtt`: plain text responses

### Error codes

Errors are `{ "error": { "code", "message" } }`; the message carries the whole cause chain.

| code | HTTP | meaning |
|---|---|---|
| `gpu_error` | 500 | a ggml backend failed to allocate or compute a graph while the model was on a GPU; reloading with `no_gpu` may work |
| `gpu_out_of_memory` | 500 | the GPU ran out of memory |
| `out_of_memory` | 500 | system memory ran out |
| `disk_full` | 507 | no room in the temp folder for the upload; the message names the folder |
| `busy` | 429 | another transcription still held the model after the 15 s wait |
| `no_model` | 503 | no model loaded |
| `invalid_request`, `invalid_audio` | 400 | the form, or the file, is wrong |
| `cannot_resume` | in the stream | `resume_from` belongs to other audio, another model, engine version, device or other options |
| `internal_error` | 500 | everything else |

---

## Streaming Mode 📡

When `stream=true`, the response is:

- `Content-Type: application/x-ndjson`

Events are emitted as newline-delimited JSON objects:

- `progress`
    - `progress: 0–100`

- `segment`
    - `start`
    - `end`
    - `text`

- `checkpoint`, only with `checkpoints=true`
    - `time`: everything before it is done, and its segments have been sent
    - `state`: opaque, for `resume_from`

- `resumed`, only with `resume_from`
    - `time`: where the run goes on; comes before the first progress and segment

- `result`
    - final `text`

- `error`
    - `message` if inference fails before disconnect

### Continuing a stopped transcription

A client that wants to continue keeps the segments that came before the last `checkpoint` and its `state`, and sends the same request again with `resume_from=<state>`. It gets only the rest, on the whole file's timeline, and the two parts together are exactly what one run writes (`scripts/check_resume.py` measures that).

Each engine is stopped and continued at the one place where its memory is small: between two steps of its own loop. Nothing is cut or matched afterwards. The audio is always decoded whole, and VAD and speaker recognition run over all of it again, so regions, mel scaling and speaker numbers are those of the first run.

- Parakeet, Nemotron, Zipformer, and Whisper with `stable_timestamps` transcribe VAD regions one by one (at most about 30 s, except with `stable_timestamps`). The state is the next region's start, and the last token frame for regions that overlap.
- Whisper otherwise slides a 30 s window. The state is the next window's start, the text that conditions it, the repetition guard's last line, the word-timing position, the no-speech probability the next window reads, and how far each random generator has advanced.

The state also names the audio (a hash of the samples), the model files (size and a few blocks of their content), the engine release (a local build: the program file), the GPU or CPU it ran on, every option that can change the text, and the speaker turns. When any of them differ the answer is the error `cannot_resume`. A server from before this ignores both fields and starts over, without a `resumed` event: that is how a client tells.

Closing the client connection cancels inference immediately via the whisper abort callback.

---

## Concurrency Model 🔒

- A single mutex protects:
    - model state
    - inference execution

Effective behavior:

- only one model loaded at a time
- only one transcription running at a time
- concurrent transcription requests return `429`

Scaling is explicit and process-level:

- run multiple vibe-server instances if needed

---

## Build & Packaging 🛠️

- Whisper commit pinned via `.whispercpp-commit`
- Platform-specific static libs downloaded to `libs/lib` (ignored)
- Headers fetched to `libs/include` (checked in)
- Rust binary links against platform whisper / ggml libs
- Release packaging bundles:
    - `vibe-server`
    - `ffmpeg` binary (when applicable)

---

## Current Boundaries 🚧

vibe-server intentionally does **not** include:

- authentication or multi-tenant logic
- internal job queues or async job IDs
- daemon or service-manager integration
- in-process bindings for non-Rust runtimes

Integrations are expected to happen over HTTP.

This keeps vibe-server small, predictable, and easy to embed.
