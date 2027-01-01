//! The floating dictation indicator: shows what a dictation is doing, never takes focus.
//!
//! The commands only record what was asked and then have the main thread make the window match
//! ([`apply`]). They must stay async. A sync command runs on the main thread inside a WebView2
//! event handler, and building a webview there never returns on Windows
//! (<https://github.com/tauri-apps/wry/issues/583>): the whole app would freeze.

use crate::cmd::config::config_store;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const WINDOW_LABEL: &str = "dictation-indicator";
const ENABLED_KEY: &str = "dictation_indicator_enabled";
const WIDTH: f64 = 320.0;
const HEIGHT: f64 = 64.0;
const BOTTOM_MARGIN: f64 = 48.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationIndicatorPayload {
    pub session_id: u64,
    pub status: String,
    pub output: Option<String>,
    pub message: Option<String>,
    /// The microphone that records instead of the one that was asked for.
    pub replacement_microphone: Option<String>,
}

/// What was asked for last. [`apply`] reads it when it runs, so a request that was overtaken
/// before its turn on the main thread leaves no trace on screen.
#[derive(Default)]
struct Requests {
    current: Option<DictationIndicatorPayload>,
}

/// What the window has to look like now.
#[derive(Debug, PartialEq)]
enum Target {
    /// Turned off in Settings: no window.
    Closed,
    /// Nothing to say: the window is ready, out of sight.
    Hidden,
    Shown(DictationIndicatorPayload),
}

impl Requests {
    fn show(&mut self, state: DictationIndicatorPayload) {
        self.current = Some(state);
    }

    /// False when another session has taken the indicator over: its state stays.
    fn hide(&mut self, session_id: u64) -> bool {
        let ours = self.current.as_ref().is_some_and(|state| state.session_id == session_id);
        if ours {
            self.current = None;
        }
        ours
    }

    /// Turning the indicator off also forgets its state, so turning it on again shows nothing old.
    fn target(&mut self, enabled: bool) -> Target {
        if !enabled {
            self.current = None;
            return Target::Closed;
        }
        self.current.clone().map_or(Target::Hidden, Target::Shown)
    }
}

#[derive(Default)]
pub struct DictationIndicatorRuntime {
    /// Held only to read or change the value, never while touching a window: building one runs the
    /// message loop on Windows, and a command that arrives meanwhile takes this lock on the same
    /// thread.
    requests: Mutex<Requests>,
}

fn with_requests<T>(app: &tauri::AppHandle, work: impl FnOnce(&mut Requests) -> T) -> Result<T, String> {
    app.state::<DictationIndicatorRuntime>()
        .requests
        .lock()
        .map(|mut requests| work(&mut requests))
        .map_err(|error| error.to_string())
}

pub fn is_enabled(app: &tauri::AppHandle) -> bool {
    config_store(app)
        .ok()
        .and_then(|store| store.get(ENABLED_KEY))
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

fn create_window(app: &tauri::AppHandle) -> Result<WebviewWindow, String> {
    let window = WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        WebviewUrl::App("index.html?window=dictation-indicator".into()),
    )
    .inner_size(WIDTH, HEIGHT)
    .decorations(false)
    .resizable(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .focused(false)
    .focusable(false)
    .skip_taskbar(true)
    .transparent(true)
    .shadow(false)
    .visible(false)
    .on_navigation(crate::setup::navigation_guard(app))
    .build()
    .map_err(|error| error.to_string())?;

    window
        .set_size(LogicalSize::new(WIDTH, HEIGHT))
        .map_err(|error| error.to_string())?;

    #[cfg(target_os = "macos")]
    unsafe {
        use objc2_app_kit::{NSStatusWindowLevel, NSWindow, NSWindowCollectionBehavior};

        let native_window: &NSWindow = &*window.ns_window().map_err(|error| error.to_string())?.cast();
        native_window.setCollectionBehavior(
            native_window.collectionBehavior()
                | NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        native_window.setLevel(NSStatusWindowLevel);
        native_window.setOpaque(false);
    }
    position_window(app, &window)?;
    Ok(window)
}

pub fn initialize(app: &tauri::AppHandle) {
    tracing::info!("Initializing dictation indicator (enabled={})", is_enabled(app));
    if is_enabled(app) && app.get_webview_window(WINDOW_LABEL).is_none() {
        if let Err(error) = create_window(app) {
            tracing::error!("Could not initialize dictation indicator: {error}");
        } else {
            tracing::info!("Dictation indicator window initialized hidden");
        }
    }
}

fn position_window(app: &tauri::AppHandle, window: &WebviewWindow) -> Result<(), String> {
    let cursor = window.cursor_position().map_err(|error| error.to_string())?;
    let monitor = window
        .monitor_from_point(cursor.x, cursor.y)
        .map_err(|error| error.to_string())?
        .or_else(|| window.primary_monitor().ok().flatten());

    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let monitor_position = monitor.position();
        let monitor_size = monitor.size();
        let width = WIDTH * scale;
        let height = HEIGHT * scale;
        let x = monitor_position.x as f64 + (monitor_size.width as f64 - width) / 2.0;
        let y = monitor_position.y as f64 + monitor_size.height as f64 - height - BOTTOM_MARGIN * scale;
        window
            .set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32))
            .map_err(|error| error.to_string())?;
    } else if let Some(main) = app.get_webview_window("main") {
        window
            .set_position(main.outer_position().map_err(|error| error.to_string())?)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Make the window match the last request. Main thread only, which is also what keeps two requests
/// from building the window twice: the event loop runs one of these at a time, and none while
/// `initialize` is building it.
fn apply(app: &tauri::AppHandle) -> Result<(), String> {
    let enabled = is_enabled(app);
    let target = with_requests(app, |requests| requests.target(enabled))?;
    let window = app.get_webview_window(WINDOW_LABEL);
    match (target, window) {
        (Target::Closed, Some(window)) => window.close().map_err(|error| error.to_string()),
        (Target::Closed, None) => Ok(()),
        (Target::Hidden, Some(window)) => {
            window.hide().map_err(|error| error.to_string())?;
            // Nothing left to draw, so that no animation goes on in the hidden window.
            window
                .emit("dictation-indicator-state", None::<DictationIndicatorPayload>)
                .map_err(|error| error.to_string())
        }
        (Target::Hidden, None) => create_window(app).map(|_| ()),
        (Target::Shown(state), Some(window)) => show_window(app, &window, state),
        (Target::Shown(state), None) => show_window(app, &create_window(app)?, state),
    }
}

/// Run [`apply`] from the event loop and wait for its result. Fails, rather than waits forever,
/// when the app quits first.
///
/// Only for async commands: called on the main thread, `run_on_main_thread` would run it in place.
async fn update_window(app: &tauri::AppHandle) -> Result<(), String> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = sender.send(apply(&handle));
    })
    .map_err(|error| error.to_string())?;
    receiver.await.map_err(|error| error.to_string())?
}

fn show_window(app: &tauri::AppHandle, window: &WebviewWindow, state: DictationIndicatorPayload) -> Result<(), String> {
    window
        .set_size(LogicalSize::new(WIDTH, HEIGHT))
        .map_err(|error| error.to_string())?;
    if let Err(error) = position_window(app, window) {
        tracing::error!("Could not position dictation indicator: {error}");
    }
    window.show().map_err(|error| error.to_string())?;
    // Only once it is shown: on Linux a window that never was has no native window yet, and tao
    // panics on it.
    window.set_ignore_cursor_events(true).map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2_app_kit::{NSStatusWindowLevel, NSWindow};

        let native_window: &NSWindow = &*window.ns_window().map_err(|error| error.to_string())?.cast();
        native_window.setLevel(NSStatusWindowLevel);
        native_window.orderFrontRegardless();
    }
    if let Err(error) = window.emit("dictation-indicator-state", state) {
        tracing::error!("Could not update dictation indicator: {error}");
    }
    tracing::info!(
        "Dictation indicator shown (visible={:?}, position={:?}, size={:?}, title={:?}, url={:?})",
        window.is_visible(),
        window.outer_position(),
        window.outer_size(),
        window.title(),
        window.url()
    );
    Ok(())
}

#[tauri::command]
pub fn get_dictation_indicator_enabled(app: tauri::AppHandle) -> bool {
    is_enabled(&app)
}

#[tauri::command]
pub async fn set_dictation_indicator_enabled(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = config_store(&handle).map_err(|error| error.to_string())?;
        store.set(ENABLED_KEY, serde_json::Value::Bool(enabled));
        crate::cmd::config::save_store(&handle).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;
    update_window(&app).await
}

#[tauri::command]
pub async fn show_dictation_indicator(app: tauri::AppHandle, state: DictationIndicatorPayload) -> Result<(), String> {
    tracing::info!(
        "Showing dictation indicator: status={}, session={}",
        state.status,
        state.session_id
    );
    if !is_enabled(&app) {
        tracing::info!("Dictation indicator show skipped because it is disabled");
        return Ok(());
    }
    with_requests(&app, |requests| requests.show(state))?;
    update_window(&app).await
}

#[tauri::command]
pub fn get_dictation_indicator_state(app: tauri::AppHandle) -> Result<Option<DictationIndicatorPayload>, String> {
    with_requests(&app, |requests| requests.current.clone())
}

#[tauri::command]
pub fn dictation_indicator_ready(window: tauri::WebviewWindow) {
    tracing::info!(
        "Dictation indicator webview ready: label={}, url={:?}",
        window.label(),
        window.url()
    );
}

#[tauri::command]
pub async fn hide_dictation_indicator(app: tauri::AppHandle, session_id: u64) -> Result<(), String> {
    tracing::info!("Hiding dictation indicator: session={session_id}");
    if with_requests(&app, |requests| requests.hide(session_id))? {
        update_window(&app).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(session_id: u64, status: &str) -> DictationIndicatorPayload {
        DictationIndicatorPayload {
            session_id,
            status: status.into(),
            output: None,
            message: None,
            replacement_microphone: None,
        }
    }

    /// Tauri runs a sync command on the main thread, inside a webview event handler, where building
    /// the window freezes the app on Windows. Does not compile if one of these stops being async.
    #[test]
    fn the_window_is_never_touched_from_a_webview_event_handler() {
        fn is_async<A, F: std::future::Future>(_: fn(tauri::AppHandle, A) -> F) {}
        is_async(set_dictation_indicator_enabled);
        is_async(show_dictation_indicator);
        is_async(hide_dictation_indicator);
    }

    #[test]
    fn the_last_request_wins_however_late_the_window_is_updated() {
        let mut requests = Requests::default();
        assert_eq!(requests.target(true), Target::Hidden);
        // Both were asked for before the main thread got to the first one.
        requests.show(state(1, "recording"));
        requests.show(state(1, "transcribing"));
        assert_eq!(requests.target(true), Target::Shown(state(1, "transcribing")));
        assert_eq!(requests.target(true), Target::Shown(state(1, "transcribing")));
        requests.show(state(1, "completed"));
        assert!(requests.hide(1));
        assert_eq!(requests.target(true), Target::Hidden);
    }

    #[test]
    fn hiding_a_finished_dictation_leaves_the_next_one_on_screen() {
        let mut requests = Requests::default();
        requests.show(state(1, "completed"));
        requests.show(state(2, "recording"));
        assert!(!requests.hide(1));
        assert_eq!(requests.target(true), Target::Shown(state(2, "recording")));
    }

    #[test]
    fn turning_the_indicator_off_forgets_what_it_showed() {
        let mut requests = Requests::default();
        requests.show(state(1, "recording"));
        assert_eq!(requests.target(false), Target::Closed);
        assert_eq!(requests.target(true), Target::Hidden);
    }
}
