//! Writing `app_config.json` so that a crash can never leave half of it.
//!
//! `tauri-plugin-store` saves with a plain `fs::write`, which truncates the file first. On its
//! autosave that happened a few hundred milliseconds after every changed setting, and a crash, a
//! power cut or a full disk in that window left an empty or cut-off file: the next launch came up
//! with every setting reset. So the plugin's autosave is switched off (see [`open_store`]) and the
//! saving is done here: a temp file in the same folder, fsync, rename over the real one.

use crate::config::STORE_FILENAME;
use crate::error::CommandResult;
use eyre::{eyre, Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Listener, Manager, Wry};
use tauri_plugin_store::{Store, StoreExt};

/// A copy of the last config file that parsed, taken at launch. What a launch falls back to when
/// the file itself is damaged.
const BACKUP_SUFFIX: &str = ".bak";
/// Where a damaged file is put, so nothing is thrown away.
const CORRUPT_SUFFIX: &str = ".corrupt";

/// How long after the last change the file is written: a slider being dragged costs one save.
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(300);

/// One save at a time, so an older snapshot can never land on top of a newer one.
static SAVE_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The bytes of the app's own last write of the config file. The watcher compares the file with
/// them: a file that still holds exactly this was not edited from outside, whatever the store
/// holds by now (a setting changed since the save is in memory and not yet on disk).
static LAST_OWN_WRITE: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// Write the config file and remember what was written. Call with `SAVE_LOCK` held.
fn write_config_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_file_atomically(path, contents)?;
    *LAST_OWN_WRITE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(contents.to_vec());
    Ok(())
}

/// Whether `on_disk` is what the app itself last wrote. Waits for a save in progress, so the
/// answer is never about a file that is just being replaced.
pub fn is_own_last_write(on_disk: &[u8]) -> bool {
    let _saving = SAVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let last = LAST_OWN_WRITE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    last.as_deref() == Some(on_disk)
}

pub(super) fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// Replace `path` with `contents` so that a reader, or a crash at any instant, finds either the
/// old file or the new one, whole. The temp file sits in the same folder, so the rename never
/// crosses a filesystem; it is fsynced first, otherwise the rename can land before the data.
pub(crate) fn write_file_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = sibling(path, &format!(".{}.{unique}.tmp", std::process::id()));
    let written = (|| {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return written;
    }
    // Make the rename itself durable. Not possible on Windows, where a folder cannot be opened
    // like this; the file's own flush is what counts there.
    #[cfg(unix)]
    if let Some(dir) = path.parent().and_then(|dir| fs::File::open(dir).ok()) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// The settings in `bytes`, or `None` when they are not the one JSON object the store can load.
pub(super) fn parse_config(bytes: &[u8]) -> Option<serde_json::Map<String, serde_json::Value>> {
    serde_json::from_slice(bytes).ok()
}

fn is_json_object(bytes: &[u8]) -> bool {
    parse_config(bytes).is_some()
}

/// Called at launch, before the store reads the file. A file that parses is copied to the backup;
/// one that does not (cut off by a crash in a build that still saved in place, or by the store's
/// own save at exit) is put aside and replaced by the backup, so the settings come back as they
/// were at the previous launch instead of all resetting.
pub fn recover_config_file(config_dir: &Path) {
    let path = config_dir.join(STORE_FILENAME);
    let backup = sibling(&path, BACKUP_SUFFIX);
    let Ok(bytes) = fs::read(&path) else {
        // No file: a first launch, or settings the user removed on purpose.
        return;
    };
    if is_json_object(&bytes) {
        if let Err(error) = write_file_atomically(&backup, &bytes) {
            eprintln!("could not back up {}: {error}", path.display());
        }
        return;
    }
    // Logging is not up yet: it needs the store this function runs before.
    eprintln!(
        "{} is damaged ({} bytes); restoring the last good copy",
        path.display(),
        bytes.len()
    );
    let _ = fs::rename(&path, sibling(&path, CORRUPT_SUFFIX));
    match fs::read(&backup) {
        Ok(good) if is_json_object(&good) => {
            if let Err(error) = write_file_atomically(&path, &good) {
                eprintln!("could not restore {}: {error}", path.display());
            }
        }
        _ => eprintln!("no usable backup of {}; starting from defaults", path.display()),
    }
}

/// The one absolute path of `app_config.json`. The store must always be opened by it, never by the
/// bare filename: the plugin resolves that against the data folder, which on Linux is not the
/// config folder (#1809).
pub fn config_path(app: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().app_config_dir()?.join(STORE_FILENAME))
}

/// The settings store, opened with the plugin's autosave off. Call it before anything else opens
/// the store: whoever opens it first decides how it saves, and later [`config_store`] calls (and
/// the webview's `load`) get this same instance, whatever options they pass.
pub fn open_store(app: &AppHandle) -> Result<Arc<Store<Wry>>> {
    app.store_builder(config_path(app)?)
        .disable_auto_save()
        .build()
        .map_err(|error| eyre!("{error:?}"))
}

/// The settings store, for reading or changing a setting.
pub fn config_store(app: &AppHandle) -> tauri_plugin_store::Result<Arc<Store<Wry>>> {
    app.store(config_path(app)?)
}

/// What the file holds for these settings: one JSON object, keys sorted so that two saves of the
/// same settings are the same bytes.
fn serialize_entries(entries: Vec<(String, serde_json::Value)>) -> Result<Vec<u8>> {
    let sorted: std::collections::BTreeMap<String, serde_json::Value> = entries.into_iter().collect();
    Ok(serde_json::to_vec_pretty(&sorted)?)
}

/// Write the store's current values to `app_config.json`, atomically. The replacement for
/// `store.save()` everywhere in the app.
pub fn save_store(app: &AppHandle) -> Result<()> {
    let store = config_store(app).map_err(|error| eyre!("{error:?}"))?;
    let path = config_path(app)?;
    let _saving = SAVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Read under the lock: the save that runs last writes the newest values.
    let bytes = serialize_entries(store.entries())?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).context("create app config directory")?;
    }
    write_config_file(&path, &bytes).context(format!("save {}", path.display()))
}

/// Save a little after every change to the store, from whichever side made it (the webview's
/// `store.set`, or Rust). This is the autosave the plugin no longer does.
pub fn start_autosave(app: &AppHandle) {
    let generation = Arc::new(AtomicU64::new(0));
    let handle = app.clone();
    app.listen_any("store://change", move |event| {
        // Other stores are none of this file's business.
        let ours = serde_json::from_str::<serde_json::Value>(event.payload())
            .ok()
            .and_then(|payload| {
                payload
                    .get("path")?
                    .as_str()
                    .map(|path| Path::new(path).ends_with(STORE_FILENAME))
            })
            .unwrap_or(false);
        if !ours {
            return;
        }
        let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = generation.clone();
        let handle = handle.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(AUTOSAVE_DEBOUNCE).await;
            // A newer change restarted the wait; its own task does the save.
            if generation.load(Ordering::SeqCst) != mine {
                return;
            }
            if let Err(error) = save_store(&handle) {
                tracing::error!("could not save the settings: {error:#}");
            }
        });
    });
}

/// Save the settings file now, atomically.
///
/// Without `contents` it writes what the store holds: what the webview calls where it used to
/// call `store.save()`. With `contents` it replaces the whole file with that JSON and reloads the
/// store from it (the same as `write_config_atomically`).
#[tauri::command]
pub fn save_app_config(app_handle: AppHandle, contents: Option<String>) -> CommandResult<()> {
    match contents {
        Some(contents) => write_config_atomically(app_handle, contents),
        None => Ok(save_store(&app_handle)?),
    }
}

/// Write the whole config file in a way that never leaves a truncated file behind, then make the
/// store hold what the file now says.
#[tauri::command]
pub fn write_config_atomically(app_handle: AppHandle, contents: String) -> CommandResult<()> {
    // Reject anything the store could not load: it reads the file as one JSON object.
    if !is_json_object(contents.as_bytes()) {
        return Err(eyre!("config contents are not a JSON object").into());
    }

    let path = config_path(&app_handle)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).context("create app config directory")?;
    }
    {
        let _saving = SAVE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        write_config_file(&path, contents.as_bytes()).context("write the config file")?;
    }
    tracing::debug!("wrote config atomically to {}", path.display());

    // Keep the plugin's in-memory cache in sync with what we just put on disk, so a later
    // save cannot resurrect stale values on top of this write.
    crate::config_watcher::sync_store_from_disk(&app_handle)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vibe-config-{name}-{}", crate::ffmpeg::random_string(10)));
        fs::create_dir(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_atomic_write_replaces_the_file_and_leaves_no_temp_file() {
        let dir = scratch("write");
        let path = dir.join(STORE_FILENAME);
        write_file_atomically(&path, b"{\"a\":1}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"a\":1}");
        write_file_atomically(&path, b"{\"a\":2}").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"{\"a\":2}");
        assert_eq!(names(&dir), [STORE_FILENAME]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_write_that_fails_leaves_the_old_file_untouched() {
        let dir = scratch("fail");
        let path = dir.join(STORE_FILENAME);
        write_file_atomically(&path, b"{\"keep\":true}").unwrap();
        // The target is a folder: the rename cannot happen.
        let blocked = dir.join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("inside"), b"x").unwrap();
        assert!(write_file_atomically(&blocked, b"{}").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{\"keep\":true}");
        assert_eq!(names(&dir), [STORE_FILENAME, "blocked"], "the temp file is cleaned up");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_good_config_is_backed_up_at_launch() {
        let dir = scratch("backup");
        let path = dir.join(STORE_FILENAME);
        fs::write(&path, b"{\"theme\":\"dark\"}").unwrap();
        recover_config_file(&dir);
        assert_eq!(fs::read(&path).unwrap(), b"{\"theme\":\"dark\"}");
        assert_eq!(fs::read(sibling(&path, BACKUP_SUFFIX)).unwrap(), b"{\"theme\":\"dark\"}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_truncated_config_is_restored_from_the_backup() {
        for damaged in [&b""[..], b"{\"theme\":\"da", b"[1,2]", b"\0\0\0\0"] {
            let dir = scratch("restore");
            let path = dir.join(STORE_FILENAME);
            fs::write(sibling(&path, BACKUP_SUFFIX), b"{\"theme\":\"dark\"}").unwrap();
            fs::write(&path, damaged).unwrap();

            recover_config_file(&dir);

            assert_eq!(fs::read(&path).unwrap(), b"{\"theme\":\"dark\"}", "{damaged:?}");
            assert_eq!(
                fs::read(sibling(&path, CORRUPT_SUFFIX)).unwrap(),
                damaged,
                "kept, not deleted"
            );
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_damaged_config_without_a_backup_is_put_aside() {
        let dir = scratch("no-backup");
        let path = dir.join(STORE_FILENAME);
        fs::write(&path, b"{\"theme\":").unwrap();
        recover_config_file(&dir);
        assert!(
            !path.exists(),
            "the store starts from defaults instead of failing on the file"
        );
        assert!(sibling(&path, CORRUPT_SUFFIX).exists());

        // And a missing file is left missing, whatever the backup holds.
        fs::write(sibling(&path, BACKUP_SUFFIX), b"{\"theme\":\"dark\"}").unwrap();
        recover_config_file(&dir);
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_are_written_as_one_sorted_object() {
        let entries = vec![
            ("b".to_string(), serde_json::json!(2)),
            ("a".to_string(), serde_json::json!({"x": true})),
        ];
        let bytes = serialize_entries(entries.clone()).unwrap();
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(text.find("\"a\"").unwrap() < text.find("\"b\"").unwrap());
        assert!(is_json_object(&bytes));
        let reversed: Vec<_> = entries.into_iter().rev().collect();
        assert_eq!(serialize_entries(reversed).unwrap(), bytes);
        assert_eq!(serialize_entries(Vec::new()).unwrap(), b"{}");
    }
}
