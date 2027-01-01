//! The window's menu bar on Windows and Linux: Vibe > Settings.
//!
//! macOS already gives every app a menu bar of its own, so nothing is built there. The bar belongs to
//! the main window only; an app-wide menu would also land on the small indicator and prompt windows.

use tauri::{
    menu::{Menu, MenuBuilder, MenuEvent, MenuItem, MenuItemBuilder, SubmenuBuilder},
    AppHandle, Emitter, Manager,
};

use crate::error::{CommandResult, LogError};

const OPEN_SETTINGS: &str = "open-settings";

/// Kept so the label can follow the app's language.
struct SettingsItem(MenuItem<tauri::Wry>);

/// Built together with the window rather than added later: the saved window size is restored right
/// after the window exists, and a bar that came afterwards would cut into it on every launch.
///
/// The item starts disabled and in English, the backend has no translations; the frontend labels
/// and enables it once a page that can show the settings is up.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn build(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let settings = MenuItemBuilder::with_id(OPEN_SETTINGS, "Settings")
        .enabled(false)
        .build(app)?;
    let vibe = SubmenuBuilder::new(app, "Vibe").item(&settings).build()?;
    app.manage(SettingsItem(settings));
    MenuBuilder::new(app).item(&vibe).build()
}

/// Receives every menu event in the app, the tray's included.
pub fn on_event(app: &AppHandle, event: MenuEvent) {
    if event.id() == OPEN_SETTINGS {
        app.emit_to("main", OPEN_SETTINGS, ())
            .map_err(|error| eyre::eyre!("{error:?}"))
            .log_error();
    }
}

/// Called by the frontend when the settings become reachable or not, and when the language changes.
#[tauri::command]
pub fn set_settings_menu(app: AppHandle, label: String, enabled: bool) -> CommandResult<()> {
    // Absent on macOS, where there is no such item.
    if let Some(item) = app.try_state::<SettingsItem>() {
        item.0.set_text(label).map_err(eyre::Report::from)?;
        item.0.set_enabled(enabled).map_err(eyre::Report::from)?;
    }
    Ok(())
}
