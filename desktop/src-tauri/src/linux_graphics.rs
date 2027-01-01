//! Startup crash on NVIDIA under Wayland (#1529).
//!
//! WebKitGTK before 2.54.2 creates the window's GL context in the middle of a GTK 3 frame.
//! NVIDIA's EGL library then turns on explicit sync for the surface, and GTK commits that frame
//! without a sync point. The compositor ends the connection: "Error 71 (Protocol error)
//! dispatching to Wayland display", and the window is gone a moment after it opened.
//! Fixed in 2.54.2: https://bugs.webkit.org/show_bug.cgi?id=324551
//!
//! Turning explicit sync off keeps hardware rendering, which `WEBKIT_DISABLE_DMABUF_RENDERER`
//! would give up. Some people see flicker with it off, so a fixed WebKitGTK is left alone.
//! Only NVIDIA's EGL library reads the variable.

const DISABLE_EXPLICIT_SYNC: &str = "__NV_DISABLE_EXPLICIT_SYNC";

/// The first WebKitGTK release with the fix.
const FIXED_WEBKIT: [u32; 3] = [2, 54, 2];

/// A value in any of these means the user already chose a workaround, or chose to have none.
const USER_CHOICES: [&str; 3] = [
    DISABLE_EXPLICIT_SYNC,
    "WEBKIT_DISABLE_DMABUF_RENDERER",
    "WEBKIT_DISABLE_COMPOSITING_MODE",
];

/// The driver reads the variable when it is loaded, so this must run before the first window exists.
pub fn avoid_nvidia_wayland_crash() {
    // Made by the proprietary kernel module only; nouveau has no such file.
    let nvidia = std::path::Path::new("/proc/driver/nvidia/version").exists();
    let webkit = tauri::webview_version().unwrap_or_default();
    if needs_workaround(nvidia, &webkit, |name| std::env::var(name).ok()) {
        std::env::set_var(DISABLE_EXPLICIT_SYNC, "1");
    }
}

/// Whether this WebKitGTK version, like "2.52.6", has the bug. One that cannot be read counts as fixed.
fn has_bug(webkit: &str) -> bool {
    let parts: Result<Vec<u32>, _> = webkit.split('.').map(str::parse).collect();
    parts.is_ok_and(|parts| parts.as_slice() < FIXED_WEBKIT.as_slice())
}

/// Limited to the desktops the crash is reported on, KDE Plasma and GNOME.
fn needs_workaround(nvidia: bool, webkit: &str, env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    let desktop = set("XDG_CURRENT_DESKTOP").unwrap_or_default();
    nvidia
        && has_bug(webkit)
        && set("WAYLAND_DISPLAY").is_some()
        // GTK takes the first backend listed, and Wayland when nothing is.
        && set("GDK_BACKEND").is_none_or(|backends| !backends.starts_with("x11"))
        && desktop.split(':').any(|name| name == "KDE" || name == "GNOME")
        && USER_CHOICES.iter().all(|name| env(name).is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applies(nvidia: bool, vars: &[(&str, &str)]) -> bool {
        needs_workaround(nvidia, "2.52.6", |name| {
            vars.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string())
        })
    }

    const KDE: (&str, &str) = ("XDG_CURRENT_DESKTOP", "KDE");
    const WAYLAND: (&str, &str) = ("WAYLAND_DISPLAY", "wayland-0");

    #[test]
    fn applies_to_nvidia_on_the_affected_wayland_desktops_only() {
        assert!(applies(true, &[KDE, WAYLAND]));
        assert!(applies(true, &[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME"), WAYLAND]));
        assert!(applies(true, &[KDE, WAYLAND, ("GDK_BACKEND", "wayland,x11")]));

        assert!(!applies(false, &[KDE, WAYLAND]));
        assert!(!applies(true, &[KDE]));
        assert!(!applies(true, &[KDE, WAYLAND, ("GDK_BACKEND", "x11")]));
        assert!(!applies(true, &[("XDG_CURRENT_DESKTOP", "Hyprland"), WAYLAND]));
        assert!(!applies(true, &[WAYLAND]));
    }

    #[test]
    fn stops_at_the_webkitgtk_release_with_the_fix() {
        for affected in ["2.46.0", "2.52.6", "2.54.0", "2.54.1"] {
            assert!(has_bug(affected), "{affected}");
        }
        for fixed in ["2.54.2", "2.54.10", "2.56.0", "3.0.0", "", "unknown"] {
            assert!(!has_bug(fixed), "{fixed}");
        }
        assert!(!needs_workaround(true, "2.54.2", |name| {
            [KDE, WAYLAND]
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }));
    }

    #[test]
    fn leaves_a_choice_the_user_made() {
        for name in USER_CHOICES {
            assert!(!applies(true, &[KDE, WAYLAND, (name, "0")]), "{name}");
            assert!(!applies(true, &[KDE, WAYLAND, (name, "1")]), "{name}");
        }
    }
}
