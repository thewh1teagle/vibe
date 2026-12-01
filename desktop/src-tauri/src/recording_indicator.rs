//! The floating "recording" indicator: a small always-on-top window that never takes focus.
//!
//! Shown when a recording starts while the main window is hidden or not focused, unless the
//! `recording_indicator_enabled` setting is off. Hidden when the capture stops, or for the rest
//! of the current recording when the user closes it. Rust owns the window; the webview only
//! renders it (`?window=recording-indicator`) from `recording_state()` and the `record_*` events.

use crate::config::STORE_FILENAME;
use std::sync::atomic::{AtomicBool, Ordering};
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
/// Wide enough for the dot, both source meters, the timer, Stop and the close button.
const WIDTH: f64 = 420.0;
const HEIGHT: f64 = 56.0;
const MARGIN: f64 = 20.0;
#[cfg(target_os = "macos")]
const TOP_MARGIN: f64 = 48.0;
#[cfg(not(target_os = "macos"))]
const TOP_MARGIN: f64 = MARGIN;

/// Whether the indicator should be on screen. Show and hide only set this and queue [`apply`]
/// on the main thread, so the window ends up as the last request wanted it whatever order the
/// requests were made in, including a hide that arrives before the first show created the window.
static WANTED: AtomicBool = AtomicBool::new(false);

/// The left edge that puts the window `MARGIN` from the right edge of a monitor, and never left
/// of the monitor's own left edge (a display narrower than the window). Physical pixels.
fn right_aligned_x(monitor_x: f64, monitor_width: f64, scale: f64) -> i32 {
    (monitor_x + monitor_width - (WIDTH + MARGIN) * scale).max(monitor_x).round() as i32
}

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
        let x = right_aligned_x(position.x as f64, size.width as f64, scale);
        let y = position.y as f64 + TOP_MARGIN * scale;
        window
            .set_position(PhysicalPosition::new(x, y.round() as i32))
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

/// Runs on the main thread: make the window match [`WANTED`] as it is now.
fn apply(app: &tauri::AppHandle) {
    if WANTED.load(Ordering::SeqCst) {
        if let Err(error) = show(app) {
            tracing::error!("could not show the recording indicator: {error}");
        }
    } else if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
        if let Err(error) = window.hide() {
            tracing::error!("could not hide the recording indicator: {error}");
        }
    }
}

fn request(app: &tauri::AppHandle, visible: bool) {
    WANTED.store(visible, Ordering::SeqCst);
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || apply(&handle)) {
        tracing::error!("could not update the recording indicator: {error}");
    }
}

/// A recording (not a dictation) is being captured.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The user closed the indicator for this recording.
static DISMISSED: AtomicBool = AtomicBool::new(false);
/// The main window is being watched for focus changes.
static WATCHING: AtomicBool = AtomicBool::new(false);

/// The rule, in one place: on screen while a recording runs and its own controls in the main
/// window are out of sight, unless the user closed it or turned it off.
fn should_show(active: bool, dismissed: bool, enabled: bool, main_in_front: bool) -> bool {
    active && !dismissed && enabled && !main_in_front
}

/// Re-decides whether the indicator is on screen. `focused` is the main window's focus when the
/// caller knows it better than the window does (inside its own focus event).
fn refresh(app: &tauri::AppHandle, focused: Option<bool>) {
    let active = ACTIVE.load(Ordering::SeqCst);
    let main_in_front = match focused {
        Some(false) => false,
        _ => main_window_is_in_front(app),
    };
    let visible = should_show(
        active,
        DISMISSED.load(Ordering::SeqCst),
        active && is_enabled(app),
        main_in_front,
    );
    if visible != WANTED.load(Ordering::SeqCst) {
        tracing::debug!(visible, "recording indicator");
        request(app, visible);
    }
}

/// The indicator follows the main window: a recording started from the Record tab gets it the
/// moment the user switches to another app, and loses it when they come back.
fn watch_main_window(app: &tauri::AppHandle) {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(main) = app.get_webview_window("main") else {
        WATCHING.store(false, Ordering::SeqCst);
        return;
    };
    let handle = app.clone();
    main.on_window_event(move |event| {
        if !ACTIVE.load(Ordering::SeqCst) {
            return;
        }
        match event {
            tauri::WindowEvent::Focused(focused) => refresh(&handle, Some(*focused)),
            tauri::WindowEvent::Resized(_) | tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
                refresh(&handle, None)
            }
            _ => {}
        }
    });
}

/// Called by the recorder when a recording (not a dictation) has started.
pub fn recording_started(app: &tauri::AppHandle) {
    DISMISSED.store(false, Ordering::SeqCst);
    ACTIVE.store(true, Ordering::SeqCst);
    watch_main_window(app);
    refresh(app, None);
}

/// Called by the recorder when the capture has stopped.
pub fn recording_finished(app: &tauri::AppHandle) {
    ACTIVE.store(false, Ordering::SeqCst);
    request(app, false);
}

/// The close button: gone for the rest of this recording, back for the next one.
#[tauri::command]
pub fn hide_recording_indicator(app: tauri::AppHandle) {
    DISMISSED.store(true, Ordering::SeqCst);
    request(&app, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indicator_follows_the_main_window_while_a_recording_runs() {
        // Recording, main window in front: the app's own controls are visible.
        assert!(!should_show(true, false, true, true));
        // The user switched to another app, or hid the window.
        assert!(should_show(true, false, true, false));
        // Closed with its X, turned off in Settings, or nothing being recorded.
        assert!(!should_show(true, true, true, false));
        assert!(!should_show(true, false, false, false));
        assert!(!should_show(false, false, true, false));
    }

    #[test]
    fn the_window_stays_on_the_monitor_under_the_pointer() {
        // A 1440 px wide display at 2x, to the right of another one.
        let x = right_aligned_x(2880.0, 2880.0, 2.0);
        assert_eq!(x, 2880 + 2880 - 880);
        assert!(f64::from(x) + WIDTH * 2.0 <= 2880.0 + 2880.0 - MARGIN * 2.0);
        // Narrower than the window: flush with the left edge, never left of it.
        assert_eq!(right_aligned_x(0.0, 400.0, 1.0), 0);
        assert_eq!(right_aligned_x(-1280.0, 400.0, 1.0), -1280);
    }
}
