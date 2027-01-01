//! Settings without the sidebar, in the place each system keeps it.
//!
//! - macOS: "Settings…" in the application menu, added to the standard menu Tauri builds.
//! - Windows: a small menu in the window's corner, opened by a tap on Alt (`settings-menu.ts` decides
//!   what counts as one). It is a popup rather than a real menu bar: a bar takes its height from the
//!   page, so showing it would push the content down and change the window size that gets saved.
//! - Linux: no menu, only the page's own Ctrl+comma. GTK's bar moves the page too, and its popup
//!   needs a real click behind it on Wayland.

use tauri::{menu::MenuEvent, AppHandle, Emitter};
#[cfg(any(target_os = "macos", windows))]
use tauri::{
    menu::{Menu, MenuItem, MenuItemBuilder},
    Manager, Wry,
};

use crate::error::{CommandResult, LogError};

const OPEN_SETTINGS: &str = "open-settings";

/// Kept so the label can follow the app's language.
#[cfg(any(target_os = "macos", windows))]
struct SettingsItem(MenuItem<Wry>);

/// What a tap on Alt opens.
#[cfg(windows)]
struct AltMenu(Menu<Wry>);

/// Disabled and in English until the frontend, which has the translations, calls
/// `set_settings_menu`. The page sees Cmd/Ctrl+comma first; the menu gets it when the page does not
/// take it, or when no page has the keyboard.
#[cfg(any(target_os = "macos", windows))]
fn settings_item(app: &AppHandle) -> tauri::Result<MenuItem<Wry>> {
    let item = MenuItemBuilder::with_id(OPEN_SETTINGS, "Settings")
        .accelerator("CmdOrCtrl+,")
        .enabled(false)
        .build(app)?;
    app.manage(SettingsItem(item.clone()));
    Ok(item)
}

/// Tauri's default menu, so every standard item and its shortcut stays, with Settings after About.
#[cfg(target_os = "macos")]
pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    if let Some(app_submenu) = menu.items()?.first().and_then(|item| item.as_submenu()) {
        let separator = tauri::menu::PredefinedMenuItem::separator(app)?;
        app_submenu.insert_items(&[&settings_item(app)?, &separator], 2)?;
    }
    Ok(menu)
}

#[cfg(windows)]
pub fn init(app: &AppHandle) -> tauri::Result<()> {
    let menu = Menu::with_items(app, &[&settings_item(app)?])?;
    app.manage(AltMenu(menu));
    Ok(())
}

/// Receives every menu event in the app, the tray's included.
pub fn on_event(app: &AppHandle, event: MenuEvent) {
    if event.id() == OPEN_SETTINGS {
        // The macOS menu is there while the window is hidden or minimized.
        crate::tray::show_main_window(app);
        app.emit_to("main", OPEN_SETTINGS, ())
            .map_err(|error| eyre::eyre!("{error:?}"))
            .log_error();
    }
}

/// Called by the frontend when the settings become reachable or not, and when the language changes.
#[tauri::command]
#[cfg_attr(target_os = "linux", allow(unused_variables))]
pub fn set_settings_menu(app: AppHandle, label: String, enabled: bool) -> CommandResult<()> {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(item) = app.try_state::<SettingsItem>() {
        let label = if cfg!(target_os = "macos") { label + "…" } else { label };
        item.0.set_text(label).map_err(eyre::Report::from)?;
        item.0.set_enabled(enabled).map_err(eyre::Report::from)?;
    }
    Ok(())
}

/// Called by the frontend after a tap on Alt. Async on purpose: a synchronous command runs inside a
/// WebView2 callback, where a menu's own message loop would block the page.
#[tauri::command]
#[cfg_attr(not(windows), allow(unused_variables))]
pub async fn show_alt_menu(window: tauri::WebviewWindow) -> CommandResult<()> {
    #[cfg(windows)]
    window
        .clone()
        .run_on_main_thread(move || {
            popup(&window).map_err(eyre::Report::from).log_error();
        })
        .map_err(eyre::Report::from)?;
    Ok(())
}

/// Blocks until the menu closes: on a choice, Escape, Alt or a click elsewhere.
#[cfg(windows)]
fn popup(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    use windows::Win32::{
        Foundation::HWND,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, SetFocus},
            WindowsAndMessaging::GetForegroundWindow,
        },
    };

    // A system-wide shortcut such as Alt+Space never reaches the page, so there it looks like Alt
    // alone; but then its other key is still down. Mouse buttons count as keys here.
    let key_held = (0x01..=0xFE).any(|key| unsafe { GetAsyncKeyState(key) } < 0);
    let hwnd = HWND(window.hwnd()?.0);
    if key_held || unsafe { GetForegroundWindow() } != hwnd {
        return Ok(());
    }

    // The keyboard belongs to WebView2's process, where the menu cannot read it. With no focused
    // window the keys go to the active one, ours. An error only means nothing had the focus.
    let _ = unsafe { SetFocus(None) };
    let menu = window.state::<AltMenu>();
    let result = window.popup_menu_at(&menu.0, tauri::LogicalPosition::new(0.0, 0.0));
    // wry passes the focus on to the page. In another app by now, Windows does this on return.
    if unsafe { GetForegroundWindow() } == hwnd {
        let _ = unsafe { SetFocus(Some(hwnd)) };
    }
    result
}
