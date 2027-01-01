//! "Settings…" in the macOS application menu, added to the standard menu Tauri builds.

use tauri::{
    menu::{Menu, MenuEvent, MenuItem, MenuItemBuilder, PredefinedMenuItem},
    AppHandle, Emitter, Manager, Wry,
};

use crate::error::{CommandResult, LogError};

const OPEN_SETTINGS: &str = "open-settings";

/// Kept so the label can follow the app's language.
struct SettingsItem(MenuItem<Wry>);

/// Tauri's default menu, so every standard item and its shortcut stays, with Settings after About.
///
/// The item is disabled and in English until the frontend, which has the translations, calls
/// `set_settings_menu`. The page sees Cmd+comma first; the menu gets what the page does not take.
pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(app_submenu) = menu.items()?.first().and_then(|item| item.as_submenu()) {
        let settings = MenuItemBuilder::with_id(OPEN_SETTINGS, "Settings…")
            .accelerator("Cmd+,")
            .enabled(false)
            .build(app)?;
        app_submenu.insert_items(&[&settings, &PredefinedMenuItem::separator(app)?], 2)?;
        app.manage(SettingsItem(settings));
    }
    Ok(menu)
}

/// Receives every menu event in the app, the tray's included.
pub fn on_event(app: &AppHandle, event: MenuEvent) {
    if event.id() == OPEN_SETTINGS {
        // The menu is there while the window is hidden or minimized.
        crate::tray::show_main_window(app);
        app.emit_to("main", OPEN_SETTINGS, ())
            .map_err(|error| eyre::eyre!("{error:?}"))
            .log_error();
    }
}

/// Called by the frontend when the settings become reachable or not, and when the language changes.
#[tauri::command]
pub fn set_settings_menu(app: AppHandle, label: String, enabled: bool) -> CommandResult<()> {
    if let Some(item) = app.try_state::<SettingsItem>() {
        item.0.set_text(format!("{label}…")).map_err(eyre::Report::from)?;
        item.0.set_enabled(enabled).map_err(eyre::Report::from)?;
    }
    Ok(())
}
