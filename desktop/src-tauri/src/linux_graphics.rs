//! Startup crash on NVIDIA under Wayland (#1529).
//!
//! With NVIDIA's proprietary driver, its EGL library turns on explicit sync for the window's
//! surface, and GTK or WebKitGTK then commits a buffer to that surface without a sync point. The
//! compositor ends the connection: "Error 71 (Protocol error) dispatching to Wayland display",
//! and the window is gone a moment after it opened. Open upstream: https://bugs.webkit.org/280210
//!
//! Turning explicit sync off keeps hardware rendering, which `WEBKIT_DISABLE_DMABUF_RENDERER`
//! would give up. Only NVIDIA's driver reads the variable.

const DISABLE_EXPLICIT_SYNC: &str = "__NV_DISABLE_EXPLICIT_SYNC";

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
    if needs_workaround(nvidia, |name| std::env::var(name).ok()) {
        std::env::set_var(DISABLE_EXPLICIT_SYNC, "1");
    }
}

/// Limited to the desktops the crash is reported on, KDE Plasma and GNOME.
fn needs_workaround(nvidia: bool, env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    let desktop = set("XDG_CURRENT_DESKTOP").unwrap_or_default();
    nvidia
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
        needs_workaround(nvidia, |name| {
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
    fn leaves_a_choice_the_user_made() {
        for name in USER_CHOICES {
            assert!(!applies(true, &[KDE, WAYLAND, (name, "0")]), "{name}");
            assert!(!applies(true, &[KDE, WAYLAND, (name, "1")]), "{name}");
        }
    }
}
