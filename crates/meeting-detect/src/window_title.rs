use crate::{ProcessInfo, Source};

/// The browser hosting a meeting, and which meeting it is, found by window title.
pub(crate) fn meeting_process(browsers: &[ProcessInfo]) -> Option<(ProcessInfo, Source)> {
    platform::meeting_process(browsers)
}

#[cfg(target_os = "macos")]
pub(crate) use platform::{request_screen_recording, screen_recording_granted};

pub(crate) fn is_meet_title(title: &str) -> bool {
    let title = title.trim();
    title == "Google Meet" || title.starts_with("Meet – ") || title.starts_with("Meet - ")
}

/// What Cal.com's meeting page is titled: `${APP_NAME} Video`, in every language and without the
/// booking's name. The app name is "Cal.com" on the hosted service and "Cal.diy" by default when
/// self-hosted. Its other pages put the name last, as in "Cal Video | Cal.com".
const CAL_VIDEO_TITLES: &[&str] = &["Cal.com Video", "Cal.diy Video"];

/// The whole name Chrome, Brave and Arc put after a page title, in every language they have.
const BROWSER_NAMES: &[&str] = &["Google Chrome", "Chrome", "I-Google Chrome", "Brave", "Arc"];
const FIREFOX_NAMES: &[&str] = &["Mozilla Firefox", "Firefox Developer Edition", "Firefox Nightly"];

/// How the word "page" starts in the languages of this app, for Edge's " and 3 more pages".
const PAGE_WORDS: &[&str] = &[
    "page",
    "Seite",
    "pagin",
    "págin",
    "pàgin",
    "stron",
    "strán",
    "страниц",
    "sid",
    "sayfa",
    "trang",
    "ページ",
    "个页面",
    "個頁面",
    "דפים",
    "पेज",
];
/// The ones that have no number in front of that word: Korean, Polish, and one page in Hebrew and Catalan.
const PAGE_COUNTS: &[&str] = &["외 페이지 ", "i dodatkowe strony: ", "ועמוד אחד נוסף", "i una pàgina més"];

/// The title is two plain words that an article or a search for them can start with too, so what
/// follows has to be what a browser adds, not just anything.
pub(crate) fn is_cal_video_title(title: &str) -> bool {
    // Edge has a zero-width space in its name, Lithuanian puts quotes around both names, and
    // right-to-left languages add direction marks.
    let title = title
        .replace(['\u{200b}', '\u{200e}', '\u{200f}', '„', '“'], "")
        .replace('\u{a0}', " ");
    // Chrome on macOS ends the title with a speaker while any tab plays sound, as a call does.
    let title = title.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '🔊' | '🔇'));
    CAL_VIDEO_TITLES
        .iter()
        .filter_map(|name| title.trim_start().strip_prefix(name))
        .any(is_browser_suffix)
}

/// Whether `suffix` is only what a supported browser appends to the title of a page. macOS browsers
/// append nothing, except Firefox in a private window.
fn is_browser_suffix(suffix: &str) -> bool {
    if matches!(suffix, "" | " — Private Browsing") {
        return true;
    }
    if let Some((rest, channel)) = suffix.rsplit_once("Microsoft Edge") {
        return matches!(channel, "" | " Beta" | " Dev" | " Canary") && is_edge_page(rest);
    }
    let name = suffix.trim_start().trim_start_matches(is_separator);
    if name.len() < suffix.trim_start().len() && BROWSER_NAMES.contains(&name.trim_start()) {
        return true;
    }
    // "Page — Profile — Mozilla Firefox", the profile only when there are several. A private window
    // has words around the name: "Navigation privée de Mozilla Firefox".
    let is_firefox = |part: &str| FIREFOX_NAMES.iter().any(|name| part.contains(name));
    let mut parts = suffix.strip_prefix(" — ").unwrap_or_default().split(" — ");
    let first = parts.next().unwrap_or_default();
    is_firefox(first) || (!first.contains(" - ") && parts.next().is_some_and(is_firefox))
}

/// The language decides which one stands between the page and the browser.
fn is_separator(c: char) -> bool {
    matches!(c, '-' | '‑' | '–' | '—' | ':')
}

/// What Edge has between the page title and its own name: " and 3 more pages - Profile - ", the
/// count only when there are more tabs.
fn is_edge_page(text: &str) -> bool {
    let text = text.trim_end();
    let end = text.trim_end_matches(is_separator);
    if end.len() == text.len() {
        return false;
    }
    let (count, profile) = end.trim_end().split_once(" - ").unwrap_or((end, ""));
    (count.trim().is_empty() || is_page_count(count.trim())) && !profile.contains(" - ")
}

fn is_page_count(text: &str) -> bool {
    let digit = |c: char| c.is_ascii_digit();
    let mut words = text.split(' ');
    PAGE_COUNTS.iter().any(|count| text.starts_with(count))
        // Hebrew joins its "and" to the number.
        || (!text.starts_with(digit)
            && words.any(|word| word.ends_with(digit))
            && words.any(|word| PAGE_WORDS.iter().any(|page| word.starts_with(page))))
}

fn source_for_title(title: &str) -> Option<Source> {
    if is_meet_title(title) {
        Some(Source::Meet)
    } else if is_cal_video_title(title) {
        Some(Source::CalVideo)
    } else {
        None
    }
}

fn matching_browser(browsers: &[ProcessInfo], pid: u32, title: &str) -> Option<(ProcessInfo, Source)> {
    let source = source_for_title(title)?;
    let browser = browsers.iter().find(|browser| browser.pid == Some(pid)).cloned()?;
    Some((browser, source))
}

#[cfg(target_os = "windows")]
mod platform {
    use super::matching_browser;
    use crate::{ProcessInfo, Source};
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};

    struct Search<'a> {
        browsers: &'a [ProcessInfo],
        found: Option<(ProcessInfo, Source)>,
    }

    unsafe extern "system" fn inspect_window(window: HWND, parameter: LPARAM) -> BOOL {
        let search = unsafe { &mut *(parameter.0 as *mut Search<'_>) };
        if !unsafe { IsWindowVisible(window) }.as_bool() {
            return BOOL(1);
        }

        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if !search.browsers.iter().any(|browser| browser.pid == Some(pid)) {
            return BOOL(1);
        }

        let mut buffer = [0_u16; 1024];
        let length = unsafe { GetWindowTextW(window, &mut buffer) };
        if length <= 0 {
            return BOOL(1);
        }

        let title = String::from_utf16_lossy(&buffer[..length as usize]);
        search.found = matching_browser(search.browsers, pid, &title);
        if search.found.is_some() {
            BOOL(0)
        } else {
            BOOL(1)
        }
    }

    pub(super) fn meeting_process(browsers: &[ProcessInfo]) -> Option<(ProcessInfo, Source)> {
        let mut search = Search { browsers, found: None };
        let parameter = LPARAM((&mut search as *mut Search<'_>) as isize);
        // Stopping enumeration after a match reports an error, so the result itself is intentionally
        // ignored. A genuine API failure and an empty search both safely produce `None`.
        let _ = unsafe { EnumWindows(Some(inspect_window), parameter) };
        search.found
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::matching_browser;
    use crate::{ProcessInfo, Source};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window};

    fn environment_is_wayland() -> bool {
        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        if session_type.eq_ignore_ascii_case("wayland") {
            return true;
        }
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
        let x11 = std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
        wayland && !x11
    }

    fn atom(connection: &impl Connection, name: &[u8]) -> Option<Atom> {
        connection.intern_atom(false, name).ok()?.reply().ok().map(|reply| reply.atom)
    }

    fn property(
        connection: &impl Connection,
        window: Window,
        property: Atom,
        property_type: Atom,
    ) -> Option<x11rb::protocol::xproto::GetPropertyReply> {
        connection
            .get_property(false, window, property, property_type, 0, u32::MAX)
            .ok()?
            .reply()
            .ok()
    }

    pub(super) fn first_cardinal(reply: &x11rb::protocol::xproto::GetPropertyReply) -> Option<u32> {
        if reply.format != 32 {
            return None;
        }
        reply.value32()?.next()
    }

    pub(super) fn utf8_title(reply: x11rb::protocol::xproto::GetPropertyReply) -> Option<String> {
        if reply.format != 8 {
            return None;
        }
        String::from_utf8(reply.value).ok()
    }

    fn legacy_title(reply: x11rb::protocol::xproto::GetPropertyReply) -> Option<String> {
        if reply.format != 8 {
            return None;
        }
        Some(reply.value.into_iter().map(char::from).collect())
    }

    pub(super) fn meeting_process(browsers: &[ProcessInfo]) -> Option<(ProcessInfo, Source)> {
        if browsers.is_empty() || environment_is_wayland() {
            return None;
        }

        let (connection, screen_index) = x11rb::connect(None).ok()?;
        let root = connection.setup().roots.get(screen_index)?.root;
        let client_list = atom(&connection, b"_NET_CLIENT_LIST")?;
        let pid_atom = atom(&connection, b"_NET_WM_PID")?;
        let name_atom = atom(&connection, b"_NET_WM_NAME")?;
        let utf8_string = atom(&connection, b"UTF8_STRING")?;
        let windows = property(&connection, root, client_list, AtomEnum::WINDOW.into())?;

        for window in windows.value32()? {
            let pid = property(&connection, window, pid_atom, AtomEnum::CARDINAL.into())
                .as_ref()
                .and_then(first_cardinal);
            let Some(pid) = pid else { continue };
            if !browsers.iter().any(|browser| browser.pid == Some(pid)) {
                continue;
            }

            let title = property(&connection, window, name_atom, utf8_string)
                .and_then(utf8_title)
                .or_else(|| property(&connection, window, AtomEnum::WM_NAME.into(), AtomEnum::ANY.into()).and_then(legacy_title));
            if let Some(found) = title.and_then(|title| matching_browser(browsers, pid, &title)) {
                return Some(found);
            }
        }
        None
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::matching_browser;
    use crate::{ProcessInfo, Source};
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use core_graphics::access::ScreenCaptureAccess;
    use core_graphics::window::{
        copy_window_info, kCGNullWindowID, kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly, kCGWindowName,
        kCGWindowOwnerPID,
    };
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn value(dictionary: &CFDictionary, key: CFStringRef) -> Option<CFType> {
        let raw = *dictionary.find(key.cast::<c_void>())?;
        Some(unsafe { CFType::wrap_under_get_rule(raw.cast()) })
    }

    fn owner_pid(dictionary: &CFDictionary) -> Option<u32> {
        let pid = value(dictionary, unsafe { kCGWindowOwnerPID })?
            .downcast::<CFNumber>()?
            .to_i64()?;
        u32::try_from(pid).ok()
    }

    fn title(dictionary: &CFDictionary) -> Option<String> {
        Some(
            value(dictionary, unsafe { kCGWindowName })?
                .downcast::<CFString>()?
                .to_string(),
        )
    }

    pub(crate) fn screen_recording_granted() -> bool {
        ScreenCaptureAccess.preflight()
    }

    /// Shows the system prompt, and registers the app in System Settings so the user can grant it
    /// later. macOS only ever asks once per app identity; after that this returns the standing answer.
    pub(crate) fn request_screen_recording() -> bool {
        ScreenCaptureAccess.request()
    }

    pub(super) fn meeting_process(browsers: &[ProcessInfo]) -> Option<(ProcessInfo, Source)> {
        if browsers.is_empty() {
            return None;
        }
        // Scanned every second while the microphone is open, so said once per loss.
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !ScreenCaptureAccess.preflight() {
            // Without this permission the window list comes back with no titles at all, which is
            // indistinguishable from "no meeting" — so say it out loud rather than return silence.
            if !WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!("screen recording permission missing; Google Meet and Cal Video cannot be detected");
            }
            return None;
        }
        WARNED.store(false, Ordering::Relaxed);

        let windows = copy_window_info(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        )?;
        for raw in windows.get_all_values() {
            let object = unsafe { CFType::wrap_under_get_rule(raw.cast()) };
            let Some(dictionary) = object.downcast::<CFDictionary>() else {
                continue;
            };
            // The settings say that Vibe reads the titles of browser windows, so no other is looked at.
            let Some(pid) = owner_pid(&dictionary).filter(|pid| browsers.iter().any(|browser| browser.pid == Some(*pid))) else {
                continue;
            };
            let Some(title) = title(&dictionary) else { continue };
            if let Some(found) = matching_browser(browsers, pid, &title) {
                return Some(found);
            }
        }
        None
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod platform {
    use crate::{ProcessInfo, Source};

    pub(super) fn meeting_process(_browsers: &[ProcessInfo]) -> Option<(ProcessInfo, Source)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(pid: Option<u32>, name: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.into(),
            executable: None,
            bundle_id: None,
        }
    }

    #[test]
    fn recognizes_only_meet_window_titles() {
        assert!(is_meet_title("Meet – Daily standup"));
        assert!(is_meet_title("Meet - Daily standup"));
        assert!(is_meet_title("  Google Meet  "));
        assert!(!is_meet_title("Google Meet - Google Chrome"));
        assert!(!is_meet_title("Inbox - Google Chrome"));
    }

    #[test]
    fn recognizes_cal_video_meetings_in_every_supported_browser() {
        for title in [
            // macOS: the page title alone, with Chrome's sound marker during the call.
            "Cal.com Video",
            "  Cal.com Video  ",
            "Cal.com Video 🔊",
            "Cal.com Video 🔇",
            "Cal.com Video — Private Browsing",
            // Windows and Linux.
            "Cal.com Video - Google Chrome",
            "Cal.com Video - Brave",
            "Cal.com Video – Brave",
            "Cal.com Video - Chrome",                                  // Korean
            "Cal.com Video – Google Chrome",                           // Danish, Romanian, Serbian
            "Cal.com Video — Google Chrome",                           // Canadian French
            "Cal.com Video\u{a0}– Google Chrome",                      // Belarusian
            "Cal.com Video– „Google Chrome“",                          // Lithuanian
            "Cal.com Video: Brave",                                    // Catalan
            "Cal.com Video -- Brave",                                  // Hungarian
            "„Cal.com Video“ – „Brave“",                               // Lithuanian
            "Cal.com Video — Navigation privée de Mozilla Firefox",    // French
            "Cal.com Video — Приватный просмотр Mozilla Firefox",      // Russian
            "Cal.com Video — גלישה פרטית של Mozilla Firefox",          // Hebrew
            "Cal.com Video — Mozilla Firefox — tryb prywatny",         // Polish
            "Cal.com Video — Praca — Mozilla Firefox — tryb prywatny", // Polish, with a profile
            "Cal.com Video - Arc",
            "Cal.com Video — Mozilla Firefox",
            "Cal.com Video — Mozilla Firefox Private Browsing",
            "Cal.com Video — Work — Mozilla Firefox",
            "Cal.com Video — Firefox Developer Edition",
            "Cal.com Video - Microsoft\u{200b} Edge",
            "Cal.com Video - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video - [InPrivate] - Microsoft\u{200b} Edge",
            "Cal.com Video and 3 more pages - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video and 1 more page - Microsoft\u{200b} Edge",
            "Cal.com Video und 12 weitere Seiten - Persönlich - Microsoft\u{200b} Edge",
            "Cal.com Video et 2 pages de plus - Profil 1 – Microsoft\u{200b} Edge",
            "Cal.com Video y 3 páginas más - Personal: Microsoft\u{200b} Edge",
            "Cal.com Video 和另外 3 个页面 - 个人 - Microsoft\u{200b} Edge",
            "Cal.com Video および他 3 ページ - 個人 - Microsoft\u{200b} Edge",
            "Cal.com Video ו-3 דפים נוספים - אישי - Microsoft\u{200b} Edge",
            "Cal.com Video и еще 5 страниц - Личный: Microsoft\u{200b} Edge",
            "Cal.com Video 외 페이지 3개 - 개인 - Microsoft\u{200b} Edge",
            "Cal.com Video i dodatkowe strony: 5 - Osobiste — Microsoft\u{200b} Edge",
            // Self-hosted.
            "Cal.diy Video",
            "Cal.diy Video - Google Chrome",
        ] {
            assert!(is_cal_video_title(title), "{title}");
            assert_eq!(source_for_title(title), Some(Source::CalVideo), "{title}");
        }
    }

    #[test]
    fn other_cal_com_pages_and_mentions_of_cal_video_are_not_meetings() {
        for title in [
            // Cal.com itself: the app page, the call's own before and after pages, booking, settings.
            "Cal Video | Cal.com",
            "No meeting found | Cal.com",
            "This meeting has not started yet | Cal.com - Google Chrome",
            "30 Min Meeting | Ada Lovelace | Cal.com",
            "Bookings | Cal.com — Mozilla Firefox",
            "Calendars | Cal.com",
            "Settings | Cal.com - Personal - Microsoft\u{200b} Edge",
            "Cal.com | Open Scheduling Infrastructure",
            // Pages about it, including ones that start with the same words.
            "Cal.com Video - Google Search",
            "Cal.com Video - Google Search - Google Chrome",
            "Cal.com Video - Google Search — Mozilla Firefox",
            "Cal.com Video - Search - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video - YouTube 🔊",
            "Cal.com Video - Brave Search",
            "Cal.com Video — an open source alternative to Zoom",
            "Cal.com Video: how to set it up - Google Chrome",
            "Cal.com Video review - Brave",
            "Cal.com Video 101 - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video in 5 minutes - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video and 5 alternatives - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video landing page 2 - Personal - Microsoft\u{200b} Edge",
            "Cal.com Video review Microsoft\u{200b} Edge",
            "Cal.com Video – Google-Suche – Google Chrome",
            "Cal.com Video: works in Chrome - Google Chrome",
            "Cal.com Video - Chrome Web Store",
            "Cal.com Video: works in Firefox — Mozilla Firefox",
            "Cal.com Video Brave",
            "Cal.com Videos",
            "How to use Cal.com Video - Google Chrome",
            "Inbox (3) - Invitation: Cal.com Video - Gmail",
        ] {
            assert_eq!(source_for_title(title), None, "{title}");
        }
        assert_eq!(source_for_title("Meet – Daily standup"), Some(Source::Meet));
    }

    #[test]
    fn matches_only_a_supplied_browser_pid() {
        let browsers = [browser(Some(42), "chrome"), browser(None, "firefox")];
        assert_eq!(
            matching_browser(&browsers, 42, "Meet – Daily standup"),
            Some((browsers[0].clone(), Source::Meet))
        );
        assert_eq!(
            matching_browser(&browsers, 42, "Cal.com Video - Google Chrome"),
            Some((browsers[0].clone(), Source::CalVideo))
        );
        assert_eq!(matching_browser(&browsers, 7, "Google Meet"), None);
        assert_eq!(matching_browser(&browsers, 42, "Inbox"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_property_parsers_reject_wrong_formats() {
        use x11rb::protocol::xproto::GetPropertyReply;

        let reply = GetPropertyReply {
            format: 8,
            sequence: 0,
            length: 0,
            type_: 0,
            bytes_after: 0,
            value_len: 1,
            value: vec![42],
        };
        assert_eq!(platform::first_cardinal(&reply), None);
        assert_eq!(platform::utf8_title(reply).as_deref(), Some("*"));
    }
}
