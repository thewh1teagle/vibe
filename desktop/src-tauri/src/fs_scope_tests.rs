//! The webview's file access, checked against the app's real config and capabilities.

use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{get_ipc_response, mock_builder, MockRuntime, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::WebviewWindow;

fn call(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    body: InvokeBody,
    headers: http::HeaderMap,
) -> Result<(), serde_json::Value> {
    let request = InvokeRequest {
        cmd: format!("plugin:fs|{command}"),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: if cfg!(windows) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        }
        .parse()
        .unwrap(),
        body,
        headers,
        invoke_key: INVOKE_KEY.to_string(),
    };
    get_ipc_response(window, request).map(|_| ())
}

/// A folder picked in Settings works whether or not part of its path starts with a dot (#1638).
#[test]
fn projects_can_be_saved_inside_a_hidden_folder() {
    let app = mock_builder()
        .plugin(tauri_plugin_fs::init())
        .build(tauri::generate_context!(test = true))
        .unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let root = std::env::temp_dir().join(format!("vibe-fs-scope-{}", crate::ffmpeg::random_string(10)));

    for folder in ["projects", ".notes/projects"] {
        let project = root.join(folder).join("Record-1");
        let arguments = serde_json::json!({ "path": project, "options": { "recursive": true } });
        call(&window, "mkdir", InvokeBody::Json(arguments), Default::default())
            .unwrap_or_else(|error| panic!("mkdir in {folder}: {error}"));

        let file = project.join("transcript.vibe.json");
        let mut headers = http::HeaderMap::new();
        let encoded = urlencoding::encode(file.to_str().unwrap()).into_owned();
        headers.insert("path", encoded.parse().unwrap());
        call(&window, "write_text_file", InvokeBody::Raw(b"{}".to_vec()), headers)
            .unwrap_or_else(|error| panic!("write in {folder}: {error}"));
        assert_eq!(std::fs::read(&file).unwrap(), b"{}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}
