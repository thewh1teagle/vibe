//! What the updater reports, and the rules for reporting each thing once.
//!
//! The numbers these answer: how many copies learn about a version, how many get it downloaded,
//! how many are asked, how many click, and how many come back up on it. Versions and channel
//! names only; an error is the updater's own message.

use serde_json::json;
use tauri::AppHandle;

use super::memory::Memory;
use super::relaunch::Marker;
use crate::analytics::{events, track_event_handle_with_props};

/// A failed check is reported at most this often: a laptop that is offline all week would
/// otherwise report one every four hours.
const CHECK_FAILURE_EVERY_SECS: u64 = 24 * 60 * 60;

/// Where an update is offered. The dot is there from the moment a version is found; the banner
/// comes after it has waited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    Dot,
    Banner,
}

impl Prompt {
    fn name(self) -> &'static str {
        match self {
            Prompt::Dot => "dot",
            Prompt::Banner => "banner",
        }
    }
}

/// Where in the app the user asked for the install, as the webview names it. Anything it does
/// not name, or a name not on this list, is `unknown`.
pub fn install_source(source: Option<&str>) -> &'static str {
    const KNOWN: [&str; 5] = ["dot", "banner", "settings", "notice", "menu"];
    source
        .and_then(|source| KNOWN.iter().find(|known| **known == source))
        .copied()
        .unwrap_or("unknown")
}

/// What this launch says about the last update, from what the previous run left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// Running a different version than last time. `via` is `marker` when this is the restart
    /// of an install the app did itself, `version_change` when the version changed some other
    /// way: installed by hand, by a package manager, or by an updater from before the marker.
    Applied {
        from: String,
        to: String,
        via: &'static str,
    },
    /// The app restarted to finish an install and is still on the old version.
    Failed {
        expected: String,
    },
    Nothing,
}

pub fn launch_outcome(marker: Option<&Marker>, last_run_version: Option<&str>, current: &str) -> LaunchOutcome {
    match marker {
        Some(marker) if marker.to == current => LaunchOutcome::Applied {
            from: marker.from.clone(),
            to: current.to_string(),
            via: "marker",
        },
        Some(marker) => LaunchOutcome::Failed {
            expected: marker.to.clone(),
        },
        None => match last_run_version {
            Some(last) if last != current => LaunchOutcome::Applied {
                from: last.to_string(),
                to: current.to_string(),
                via: "version_change",
            },
            // The same version, or a first run that has nothing to compare with.
            _ => LaunchOutcome::Nothing,
        },
    }
}

/// Whether to report this failed check, and remember that it was.
pub fn check_failure_due(memory: &mut Memory, now: u64) -> bool {
    let due = memory
        .check_failed_reported_at
        .is_none_or(|at| now.saturating_sub(at) >= CHECK_FAILURE_EVERY_SECS || now < at);
    if due {
        memory.check_failed_reported_at = Some(now);
    }
    due
}

/// Whether this prompt for the version being offered is new, and remember that it was shown.
/// `note_seen` forgets the list when another version comes along.
pub fn prompt_is_new(memory: &mut Memory, prompt: Prompt) -> bool {
    let name = prompt.name().to_string();
    if memory.prompts_shown.contains(&name) {
        return false;
    }
    memory.prompts_shown.push(name);
    true
}

fn days_waiting(memory: &Memory, now: u64) -> u64 {
    memory
        .first_seen_at
        .map(|first| now.saturating_sub(first) / (24 * 60 * 60))
        .unwrap_or(0)
}

pub fn found(app: &AppHandle, from: &str, to: &str, channel: &str) {
    track_event_handle_with_props(
        app,
        events::UPDATE_FOUND,
        Some(json!({ "from": from, "to": to, "channel": channel })),
    );
}

pub fn check_failed(app: &AppHandle, error: &str) {
    track_event_handle_with_props(app, events::UPDATE_CHECK_FAILED, Some(json!({ "error_message": error })));
}

pub fn downloaded(app: &AppHandle, to: &str, automatic: bool, seconds: u64) {
    track_event_handle_with_props(
        app,
        events::UPDATE_DOWNLOADED,
        Some(json!({ "to": to, "automatic": automatic, "seconds": seconds })),
    );
}

pub fn download_failed(app: &AppHandle, to: &str, automatic: bool, error: &str) {
    track_event_handle_with_props(
        app,
        events::UPDATE_DOWNLOAD_FAILED,
        Some(json!({ "to": to, "automatic": automatic, "error_message": error })),
    );
}

pub fn prompt_shown(app: &AppHandle, memory: &Memory, to: &str, prompt: Prompt, now: u64) {
    track_event_handle_with_props(
        app,
        events::UPDATE_PROMPT_SHOWN,
        Some(json!({ "kind": prompt.name(), "to": to, "days_waiting": days_waiting(memory, now) })),
    );
}

pub fn snoozed(app: &AppHandle, memory: &Memory, to: &str, now: u64) {
    track_event_handle_with_props(
        app,
        events::UPDATE_SNOOZED,
        Some(json!({ "to": to, "days_waiting": days_waiting(memory, now) })),
    );
}

pub fn install_clicked(app: &AppHandle, to: &str, staged: bool, source: &str) {
    track_event_handle_with_props(
        app,
        events::UPDATE_INSTALL_CLICKED,
        Some(json!({ "to": to, "staged": staged, "source": source })),
    );
}

pub fn applied(app: &AppHandle, from: &str, to: &str, via: &str) {
    track_event_handle_with_props(
        app,
        events::UPDATE_APPLIED,
        Some(json!({ "from": from, "to": to, "via": via })),
    );
}

pub fn failed(app: &AppHandle, stage: &str, to: &str, error: &str) {
    track_event_handle_with_props(
        app,
        events::UPDATE_FAILED,
        Some(json!({ "stage": stage, "to": to, "error_message": error })),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(from: &str, to: &str) -> Marker {
        Marker {
            from: from.into(),
            to: to.into(),
            written_at: 1_000,
        }
    }

    #[test]
    fn the_restart_of_an_install_is_an_applied_update() {
        assert_eq!(
            launch_outcome(Some(&marker("3.3.8", "3.4.0")), Some("3.3.8"), "3.4.0"),
            LaunchOutcome::Applied {
                from: "3.3.8".into(),
                to: "3.4.0".into(),
                via: "marker"
            }
        );
    }

    #[test]
    fn a_restart_that_is_still_on_the_old_version_failed() {
        assert_eq!(
            launch_outcome(Some(&marker("3.3.8", "3.4.0")), Some("3.3.8"), "3.3.8"),
            LaunchOutcome::Failed {
                expected: "3.4.0".into()
            }
        );
    }

    #[test]
    fn an_upgrade_done_outside_the_app_counts_too() {
        assert_eq!(
            launch_outcome(None, Some("3.3.8"), "3.4.0"),
            LaunchOutcome::Applied {
                from: "3.3.8".into(),
                to: "3.4.0".into(),
                via: "version_change"
            }
        );
    }

    #[test]
    fn an_ordinary_launch_and_a_first_run_report_nothing() {
        assert_eq!(launch_outcome(None, Some("3.4.0"), "3.4.0"), LaunchOutcome::Nothing);
        assert_eq!(launch_outcome(None, None, "3.4.0"), LaunchOutcome::Nothing);
    }

    #[test]
    fn a_failed_check_is_reported_once_a_day() {
        let mut memory = Memory::default();
        let day = 24 * 60 * 60;
        assert!(check_failure_due(&mut memory, 1_000));
        assert!(!check_failure_due(&mut memory, 1_000 + 4 * 60 * 60));
        assert!(!check_failure_due(&mut memory, 1_000 + day - 1));
        assert!(check_failure_due(&mut memory, 1_000 + day));
        assert!(!check_failure_due(&mut memory, 1_000 + day + 60));
        // A clock set back does not silence it forever.
        assert!(check_failure_due(&mut memory, 10));
    }

    #[test]
    fn each_prompt_is_reported_once_per_version() {
        let mut memory = Memory::default();
        memory.note_seen("3.4.0", 100);
        assert!(prompt_is_new(&mut memory, Prompt::Dot));
        assert!(!prompt_is_new(&mut memory, Prompt::Dot));
        assert!(prompt_is_new(&mut memory, Prompt::Banner));
        assert!(!prompt_is_new(&mut memory, Prompt::Banner));
        // The next version is offered afresh.
        memory.note_seen("3.4.1", 200);
        assert!(prompt_is_new(&mut memory, Prompt::Dot));
    }

    #[test]
    fn waiting_is_counted_in_whole_days() {
        let mut memory = Memory::default();
        assert_eq!(days_waiting(&memory, 500), 0);
        memory.note_seen("3.4.0", 1_000);
        let day = 24 * 60 * 60;
        assert_eq!(days_waiting(&memory, 1_000 + day - 1), 0);
        assert_eq!(days_waiting(&memory, 1_000 + 3 * day + 5), 3);
        assert_eq!(days_waiting(&memory, 10), 0, "a clock set back");
    }

    #[test]
    fn the_install_source_is_one_of_a_few_names() {
        assert_eq!(install_source(Some("banner")), "banner");
        assert_eq!(install_source(Some("dot")), "dot");
        assert_eq!(install_source(Some("settings")), "settings");
        assert_eq!(install_source(Some("C:\\Users\\someone")), "unknown");
        assert_eq!(install_source(None), "unknown");
    }
}
