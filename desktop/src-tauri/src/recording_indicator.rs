//! The floating "recording" indicator: a small always-on-top window that never takes focus.
//!
//! Shown when a recording starts while the main window is hidden or not focused, unless the
//! `recording_indicator_enabled` setting is off. Hidden when the capture stops, or for the rest
//! of the current recording when the user closes it. Rust owns the window; the webview only
//! renders it (`?window=recording-indicator`) from `recording_state()` and the `record_*` events.

use crate::config::STORE_FILENAME;
use tauri::{LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_store::StoreExt;

#[cfg(target_os = "macos")]
use tauri_nspanel::{CollectionBehavior, ManagerExt, PanelLevel, StyleMask, WebviewWindowExt};

#[cfg(target_os = "macos")]
tauri_nspanel::tauri_panel! {
    panel!(RecordingIndicatorPanel {
        config: {
            // WebKit needs a key-capable host to route clicks to the Stop and close buttons. The
            // NonactivatingPanel style still prevents this from activating Vibe.
            can_become_key_window: true,
            can_become_main_window: false,
            is_floating_panel: true,
            becomes_key_only_if_needed: true,
            hides_on_deactivate: false
        }
    })
}

pub const WINDOW_LABEL: &str = "recording-indicator";
const ENABLED_KEY: &str = "recording_indicator_enabled";
const WIDTH: f64 = 264.0;
const HEIGHT: f64 = 56.0;
const MARGIN: f64 = 20.0;
#[cfg(target_os = "macos")]
const TOP_MARGIN: f64 = 48.0;
#[cfg(not(target_os = "macos"))]
const TOP_MARGIN: f64 = MARGIN;

fn is_enabled(app: &tauri::AppHandle) -> bool {
    app.store(STORE_FILENAME)
        .ok()
        .and_then(|store| store.get(ENABLED_KEY))
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

/// Whether the user can see the app's own recording controls right now.
fn main_window_is_in_front(app: &tauri::AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|main| {
        main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(false) && main.is_focused().unwrap_or(false)
    })
}

fn create_window(app: &tauri::AppHandle) -> Result<WebviewWindow, String> {
    let window = WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        WebviewUrl::App("index.html?window=recording-indicator".into()),
    )
    .inner_size(WIDTH, HEIGHT)
    .decorations(false)
    .resizable(false)
    .always_on_top(true)
    .visible_on_all_workspaces(true)
    .focused(false)
    .focusable(false)
    // The indicator does not activate Vibe. On macOS, WebKit otherwise discards the first
    // click made while another app is active.
    .accept_first_mouse(true)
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
    {
        let panel = window
            .to_panel::<RecordingIndicatorPanel>()
            .map_err(|error| error.to_string())?;
        panel.set_level(PanelLevel::Floating.value());
        panel
            .set_style_mask(StyleMask::empty().nonactivating_panel().into())
            .map_err(|error| format!("{error:?}"))?;
        panel.set_collection_behavior(CollectionBehavior::new().can_join_all_spaces().full_screen_auxiliary().into());
        panel.set_hides_on_deactivate(false);
        panel.set_works_when_modal(true);
        panel.set_transparent(true);
    }

    Ok(window)
}

/// Top right of the screen the pointer is on.
fn position_window(app: &tauri::AppHandle, window: &WebviewWindow) -> Result<(), String> {
    let cursor = window.cursor_position().map_err(|error| error.to_string())?;
    let monitor = window
        .monitor_from_point(cursor.x, cursor.y)
        .map_err(|error| error.to_string())?
        .or_else(|| window.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let position = monitor.position();
        let size = monitor.size();
        let x = position.x as f64 + size.width as f64 - (WIDTH + MARGIN) * scale;
        let y = position.y as f64 + TOP_MARGIN * scale;
        window
            .set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32))
            .map_err(|error| error.to_string())?;
    } else if let Some(main) = app.get_webview_window("main") {
        let position = main.outer_position().map_err(|error| error.to_string())?;
        window
            .set_position(PhysicalPosition::new(position.x + MARGIN as i32, position.y + MARGIN as i32))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn show_window_without_focus(app: &tauri::AppHandle, _window: &WebviewWindow) -> Result<(), String> {
    let panel = app
        .get_webview_panel(WINDOW_LABEL)
        .map_err(|_| "recording indicator panel is not initialized".to_string())?;
    panel.order_front_regardless();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn show_window_without_focus(_app: &tauri::AppHandle, window: &WebviewWindow) -> Result<(), String> {
    window.show().map_err(|error| error.to_string())
}

/// Runs on the main thread: AppKit panels may only be made and ordered there.
fn show(app: &tauri::AppHandle) -> Result<(), String> {
    let window = match app.get_webview_window(WINDOW_LABEL) {
        Some(window) => window,
        None => create_window(app)?,
    };
    position_window(app, &window)?;
    show_window_without_focus(app, &window)
}

fn hide(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        if let Err(error) = window.hide() {
            tracing::error!("could not hide the recording indicator: {error}");
        }
    }
}

/// Called by the recorder when a recording (not a dictation) has started.
pub fn recording_started(app: &tauri::AppHandle) {
    if !is_enabled(app) || main_window_is_in_front(app) {
        return;
    }
    tracing::debug!("showing the recording indicator");
    let handle = app.clone();
    let dispatched = app.run_on_main_thread(move || {
        if let Err(error) = show(&handle) {
            tracing::error!("could not show the recording indicator: {error}");
        }
    });
    if let Err(error) = dispatched {
        tracing::error!("could not show the recording indicator: {error}");
    }
}

/// Called by the recorder when the capture has stopped.
pub fn recording_finished(app: &tauri::AppHandle) {
    hide(app);
}

/// The close button: gone for the rest of this recording, back for the next one.
#[tauri::command]
pub fn hide_recording_indicator(app: tauri::AppHandle) {
    hide(&app);
}
