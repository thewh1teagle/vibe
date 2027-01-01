//! Test builds only: keep the app out of the way of whoever is using the computer.
//!
//! The process may never become the active app, and its windows are invisible and let clicks
//! through. WebDriver clicks, typing and screenshots go to the webview itself, so they work the
//! same. `VIBE_E2E_FOREGROUND=1` gives the normal windows back.

use objc2::{msg_send, runtime::AnyObject, sel};
use objc2_app_kit::{NSWindow, NSWindowDidChangeOcclusionStateNotification};
use objc2_foundation::NSNotificationCenter;
use tauri::{plugin::TauriPlugin, ActivationPolicy, App, Runtime, Webview};

fn enabled() -> bool {
    std::env::var_os("VIBE_E2E_FOREGROUND").is_none()
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::new("e2e-background")
        .on_webview_ready(|webview| {
            if enabled() {
                if let Err(error) = conceal(&webview) {
                    tracing::error!("could not move a test window to the background: {error}");
                }
            }
        })
        .build()
}

/// A prohibited app ignores every request to activate, including the one tao makes at launch.
pub fn forbid_activation(app: &mut App) {
    if enabled() {
        app.set_activation_policy(ActivationPolicy::Prohibited);
    }
}

fn conceal<R: Runtime>(webview: &Webview<R>) -> tauri::Result<()> {
    webview.with_webview(|platform| unsafe {
        let window = &*platform.ns_window().cast::<NSWindow>();
        window.setAlphaValue(0.0);
        window.setIgnoresMouseEvents(true);

        // WebKit stops rendering frames and animations in a window nobody can see. This is the
        // private switch its own tests use; a WebKit without it only loses the animations.
        let view = &*platform.inner().cast::<AnyObject>();
        let selector = sel!(_setWindowOcclusionDetectionEnabled:);
        let supported: bool = msg_send![view, respondsToSelector: selector];
        if supported {
            let _: () = msg_send![view, _setWindowOcclusionDetectionEnabled: false];
            // The switch alone changes nothing until WebKit next looks at the window.
            NSNotificationCenter::defaultCenter()
                .postNotificationName_object(NSWindowDidChangeOcclusionStateNotification, Some(window));
        } else {
            tracing::warn!("this WebKit cannot render hidden test windows at full speed");
        }
    })
}
