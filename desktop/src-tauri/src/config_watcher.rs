//! Watches `app_config.json` so edits made outside the app (by a person or an agent) take effect
//! immediately instead of on next launch. `tauri-plugin-store` never re-reads the file on its own.

use crate::cmd::config::config_store;
use crate::config::STORE_FILENAME;
use eyre::{eyre, Result};
use notify::event::{AccessKind, AccessMode, EventKind};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Map, Value};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

/// Event emitted after the store was refreshed from an external edit. The plugin's own
/// `store://change` events are not emitted by `reload*()`, so the frontend needs this one.
pub const CONFIG_CHANGED_EVENT: &str = "config-changed";

/// Editors and agents write in bursts (truncate + write, or write + rename); coalesce them.
const DEBOUNCE: Duration = Duration::from_millis(200);

/// Holds the watcher alive in Tauri state; dropping it stops the watch.
pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
}

/// Whether a change of the file is an edit from outside that the store must take over.
///
/// Not when the file holds exactly what the app last wrote: then nobody else touched it, and if
/// the store differs it is because a setting changed after that save and is waiting for the
/// next one. Reloading then would revert it (and the autosave would persist the revert).
/// Otherwise — an external edit, or a write by something that does not go through our save —
/// only when the file really says something else than the store.
fn should_reload(file_is_own_last_write: bool, on_disk: &Map<String, Value>, in_memory: &Map<String, Value>) -> bool {
    !file_is_own_last_write && on_disk != in_memory
}

/// Reload the store from disk and tell the webviews, but only for a genuinely external edit
/// (see [`should_reload`]).
fn reload_if_externally_changed(app: &AppHandle, path: &Path) -> Result<()> {
    let contents = std::fs::read(path)?;
    let own = crate::cmd::config_file::is_own_last_write(&contents);
    let on_disk: Map<String, Value> = serde_json::from_slice(&contents)?;

    let store = config_store(app).map_err(|e| eyre!("{:?}", e))?;
    let in_memory: Map<String, Value> = store.entries().into_iter().collect();
    if !should_reload(own, &on_disk, &in_memory) {
        return Ok(());
    }

    // `reload()` merges disk into the cache, which would keep keys the external editor deleted.
    // The store is created without defaults, so ignoring defaults simply mirrors the file.
    store.reload_ignore_defaults().map_err(|e| eyre!("{:?}", e))?;
    tracing::info!("reloaded {} after an external edit", STORE_FILENAME);

    app.emit(CONFIG_CHANGED_EVENT, Value::Object(on_disk))?;
    Ok(())
}

/// Reload the store from disk unconditionally (used right after the app writes the file itself).
pub fn sync_store_from_disk(app: &AppHandle) -> Result<()> {
    let store = config_store(app).map_err(|e| eyre!("{:?}", e))?;
    store.reload_ignore_defaults().map_err(|e| eyre!("{:?}", e))?;
    Ok(())
}

/// Start watching the config file. The returned watcher must be kept alive.
pub fn start(app: &AppHandle) -> Result<ConfigWatcher> {
    let config_dir = app.path().app_config_dir()?;
    let config_path = config_dir.join(STORE_FILENAME);

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher = notify::recommended_watcher(move |res| {
        // The receiver is dropped only on shutdown; a send failure then is not worth logging.
        let _ = tx.send(res);
    })?;

    // Watch the directory, not the file: an atomic save replaces the file by rename, and a watch
    // registered on the old inode would stop firing after the first such save.
    watcher.watch(&config_dir, RecursiveMode::NonRecursive)?;

    let app = app.clone();
    let watched_path = config_path.clone();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut touched = event_touches_config(&first);
            // Drain the rest of the burst before acting on it.
            while let Ok(next) = rx.recv_timeout(DEBOUNCE) {
                touched |= event_touches_config(&next);
            }
            if !touched || !watched_path.exists() {
                continue;
            }
            if let Err(error) = reload_if_externally_changed(&app, &watched_path) {
                // A partially written file is normal mid-burst; the next event settles it.
                tracing::warn!("could not apply external config change: {:?}", error);
            }
        }
        tracing::debug!("config watcher stopped");
    });

    tracing::debug!("watching {} for external edits", config_path.display());
    Ok(ConfigWatcher { _watcher: watcher })
}

/// Match on the file name rather than the full path: platform backends can report the watched
/// directory through a resolved/aliased prefix, and the app config dir holds other files too.
///
/// Opening and reading the file are events on Linux, and no edit: answering them by reading the
/// file again would keep the watcher busy forever.
fn event_touches_config(event: &notify::Result<Event>) -> bool {
    match event {
        Ok(event) => {
            let only_read = matches!(event.kind, EventKind::Access(kind) if kind != AccessKind::Close(AccessMode::Write));
            !only_read
                && event
                    .paths
                    .iter()
                    .any(|path| path.file_name().is_some_and(|name| name == STORE_FILENAME))
        }
        Err(error) => {
            tracing::warn!("config watcher error: {:?}", error);
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(json: &str) -> Map<String, Value> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn reading_the_file_is_not_an_edit() {
        let touches = |kind: EventKind, name: &str| event_touches_config(&Ok(Event::new(kind).add_path(name.into())));
        assert!(!touches(EventKind::Access(AccessKind::Open(AccessMode::Any)), STORE_FILENAME));
        assert!(!touches(
            EventKind::Access(AccessKind::Close(AccessMode::Read)),
            STORE_FILENAME
        ));
        assert!(touches(
            EventKind::Access(AccessKind::Close(AccessMode::Write)),
            STORE_FILENAME
        ));
        assert!(touches(EventKind::Any, STORE_FILENAME));
        assert!(!touches(EventKind::Any, "log.txt"));
    }

    #[test]
    fn only_an_edit_from_outside_reloads_the_store() {
        let saved = settings(r#"{"theme":"dark","language":"en"}"#);
        // The watcher wakes after the app's own save, and nothing changed since.
        assert!(!should_reload(true, &saved, &saved));
        // A second setting was changed right after that save: in memory, not yet on disk. The
        // file is still the app's own write, so the newer value must not be reverted.
        let changed_since = settings(r#"{"theme":"dark","language":"fr"}"#);
        assert!(!should_reload(true, &saved, &changed_since));
        // Somebody edited the file.
        let edited = settings(r#"{"theme":"light","language":"en"}"#);
        assert!(should_reload(false, &edited, &saved));
        // A key removed outside counts as well.
        assert!(should_reload(false, &settings(r#"{"theme":"dark"}"#), &saved));
        // Rewritten outside with the same values (other formatting, other key order): nothing to do.
        assert!(!should_reload(false, &saved, &saved));
    }
}
