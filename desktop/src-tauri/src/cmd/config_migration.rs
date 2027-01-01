//! One-time move of `app_config.json` out of the data folder, for Linux (#1809).
//!
//! Releases up to 3.4.0 opened the settings store by its bare filename, which the store plugin
//! resolves against the app *data* folder, while saving, watching and "show the settings file" all
//! used the app *config* folder. Those are one folder on macOS and Windows and two on Linux
//! (`~/.local/share/<id>` and `~/.config/<id>`), so a Linux user can have two files that disagree.
//! Everything uses the config folder now; this brings over what only the data folder has.

use super::config_file::{parse_config, sibling, write_file_atomically};
use crate::config::STORE_FILENAME;
use eyre::{Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::time::SystemTime;

/// Left in the data folder once the move is done. Without it, an older release run later would
/// write the data folder's file again and the next launch would take that for the newer settings.
const DONE_SUFFIX: &str = ".moved";
/// Where the config folder's own file goes when the data folder's newer one takes its place.
const REPLACED_SUFFIX: &str = ".replaced";

fn read_if_present(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

/// Called at launch, before the store reads the config file. Of two files that disagree the newer
/// one wins. Neither is lost: the data folder's file is left where it is, and a config file that
/// gives way is kept beside the new one. On any error nothing is marked done, so the next launch
/// tries again.
pub fn move_config_from_data_dir(config_dir: &Path, data_dir: &Path) -> Result<()> {
    if config_dir == data_dir {
        return Ok(());
    }
    let old_path = data_dir.join(STORE_FILENAME);
    let done = sibling(&old_path, DONE_SUFFIX);
    if done.exists() {
        return Ok(());
    }
    let path = config_dir.join(STORE_FILENAME);
    let old = read_if_present(&old_path).context(format!("read {}", old_path.display()))?;
    if let Some(old) = old.filter(|old| parse_config(old).is_some()) {
        let current = read_if_present(&path).context(format!("read {}", path.display()))?;
        let keep_current = match current.as_deref().and_then(parse_config) {
            None => false,
            Some(current) => Some(current) == parse_config(&old) || modified(&old_path) <= modified(&path),
        };
        if !keep_current {
            if let Some(current) = current {
                write_file_atomically(&sibling(&path, REPLACED_SUFFIX), &current).context("keep the replaced config")?;
            }
            write_file_atomically(&path, &old).context(format!("write {}", path.display()))?;
        }
    }
    fs::write(&done, b"").context(format!("write {}", done.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    const OLDER: &[u8] = br#"{"general.theme":"light"}"#;
    const NEWER: &[u8] = br#"{"general.theme":"dark"}"#;

    /// A config folder and a data folder, as on Linux.
    struct Folders {
        root: PathBuf,
        config: PathBuf,
        data: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("vibe-config-move-{}", crate::ffmpeg::random_string(10)));
            let (config, data) = (root.join("config"), root.join("data"));
            fs::create_dir_all(&config).unwrap();
            fs::create_dir_all(&data).unwrap();
            Self { root, config, data }
        }

        fn run(&self) {
            move_config_from_data_dir(&self.config, &self.data).unwrap();
        }

        fn config_file(&self) -> Option<Vec<u8>> {
            fs::read(self.config.join(STORE_FILENAME)).ok()
        }

        fn replaced(&self) -> Option<Vec<u8>> {
            fs::read(sibling(&self.config.join(STORE_FILENAME), REPLACED_SUFFIX)).ok()
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// Write a settings file last saved `age` seconds ago.
    fn put(dir: &Path, contents: &[u8], age: u64) {
        let path = dir.join(STORE_FILENAME);
        fs::write(&path, contents).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    }

    #[test]
    fn settings_only_in_the_data_folder_come_over() {
        let folders = Folders::new();
        put(&folders.data, OLDER, 60);
        folders.run();
        assert_eq!(folders.config_file().unwrap(), OLDER);
        assert_eq!(
            fs::read(folders.data.join(STORE_FILENAME)).unwrap(),
            OLDER,
            "the old file is left alone"
        );
    }

    #[test]
    fn a_newer_config_file_is_kept() {
        let folders = Folders::new();
        put(&folders.data, OLDER, 60);
        put(&folders.config, NEWER, 5);
        folders.run();
        assert_eq!(folders.config_file().unwrap(), NEWER);
        assert_eq!(fs::read(folders.data.join(STORE_FILENAME)).unwrap(), OLDER);
    }

    #[test]
    fn a_newer_data_file_wins_and_the_config_file_is_kept_aside() {
        let folders = Folders::new();
        put(&folders.config, OLDER, 60);
        put(&folders.data, NEWER, 5);
        folders.run();
        assert_eq!(folders.config_file().unwrap(), NEWER);
        assert_eq!(folders.replaced().unwrap(), OLDER);
    }

    #[test]
    fn a_damaged_file_never_wins() {
        let folders = Folders::new();
        put(&folders.config, OLDER, 60);
        put(&folders.data, b"{\"general.th", 5);
        folders.run();
        assert_eq!(folders.config_file().unwrap(), OLDER);

        let folders = Folders::new();
        put(&folders.data, OLDER, 60);
        put(&folders.config, b"", 5);
        folders.run();
        assert_eq!(folders.config_file().unwrap(), OLDER);
    }

    #[test]
    fn the_same_settings_in_both_change_nothing() {
        let folders = Folders::new();
        put(&folders.config, br#"{"a":1,"b":2}"#, 60);
        put(&folders.data, br#"{ "b": 2, "a": 1 }"#, 5);
        folders.run();
        assert_eq!(folders.config_file().unwrap(), br#"{"a":1,"b":2}"#);
        assert_eq!(folders.replaced(), None);
    }

    #[test]
    fn it_happens_once() {
        // A fresh install has nothing to move, and is done all the same.
        for existing in [None, Some(OLDER)] {
            let folders = Folders::new();
            if let Some(existing) = existing {
                put(&folders.data, existing, 60);
            }
            folders.run();
            put(&folders.config, NEWER, 30);
            // An older release ran and saved its own view of the settings.
            put(&folders.data, OLDER, 5);
            folders.run();
            assert_eq!(folders.config_file().unwrap(), NEWER);
        }
    }

    #[test]
    fn one_shared_folder_is_left_alone() {
        let folders = Folders::new();
        put(&folders.config, OLDER, 60);
        move_config_from_data_dir(&folders.config, &folders.config).unwrap();
        assert_eq!(fs::read_dir(&folders.config).unwrap().count(), 1);
    }

    /// The workaround from #1809: the data folder's file is a link to the config folder's.
    #[cfg(unix)]
    #[test]
    fn a_link_between_the_two_keeps_the_settings() {
        let folders = Folders::new();
        put(&folders.config, NEWER, 5);
        std::os::unix::fs::symlink(folders.config.join(STORE_FILENAME), folders.data.join(STORE_FILENAME)).unwrap();
        folders.run();
        assert_eq!(folders.config_file().unwrap(), NEWER);
        assert_eq!(folders.replaced(), None);
    }
}
