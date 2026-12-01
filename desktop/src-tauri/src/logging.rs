use chrono::{Local, NaiveDate};
use eyre::{Context, Result};
use std::env;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_store::Store;
use tracing_subscriber::{layer::SubscriberExt, EnvFilter, Layer, Registry};

use crate::config;

/// How many days of logs stay on disk, today included. A bug report about yesterday's crash used
/// to find nothing: every launch deleted all logs but today's (#1774).
pub const LOG_DAYS_KEPT: u32 = 7;

const DATE_FORMAT: &str = "%Y-%m-%d";

fn log_file_name(date: NaiveDate) -> String {
    format!(
        "{}_{}{}",
        config::LOG_FILENAME_PREFIX,
        date.format(DATE_FORMAT),
        config::LOG_FILENAME_SUFFIX
    )
}

/// The day a log file belongs to, from its name; `None` for anything that is not one of ours.
pub fn log_file_date(file_name: &str) -> Option<NaiveDate> {
    let date = file_name
        .strip_prefix(config::LOG_FILENAME_PREFIX)?
        .strip_prefix('_')?
        .strip_suffix(config::LOG_FILENAME_SUFFIX)?;
    NaiveDate::parse_from_str(date, DATE_FORMAT).ok()
}

/// Whether a log from `date` is past keeping on `today`. A date in the future (the clock was set
/// back) is kept: it is the newest there is.
pub fn log_is_expired(date: NaiveDate, today: NaiveDate) -> bool {
    (today - date).num_days() >= i64::from(LOG_DAYS_KEPT)
}

/// Delete the log files in `dir` that are older than the days kept. Never today's, which is the
/// one being written. Returns what was removed.
pub fn remove_expired_logs(dir: &Path, today: NaiveDate) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return removed;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let date = entry.file_name().to_str().and_then(log_file_date);
        let Some(date) = date.filter(|date| log_is_expired(*date, today)) else {
            continue;
        };
        // A folder or a link that happens to carry a log's name is not ours to remove.
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed.push(path),
            Err(error) => eprintln!("failed to remove the old log {} ({date}): {error}", path.display()),
        }
    }
    removed
}

/// Today's log file. The name carries the date, and the writer moves to a new file at midnight,
/// so this is the file being written whenever it is asked.
pub fn get_log_path(app: &AppHandle) -> Result<PathBuf> {
    Ok(app.path().app_config_dir()?.join(log_file_name(Local::now().date_naive())))
}

/// The newest log on disk: today's, or the last day that logged anything. For "show me the logs"
/// right after midnight, when today's file may not exist yet.
pub fn latest_log_path(app: &AppHandle) -> Result<PathBuf> {
    let today = get_log_path(app)?;
    if today.exists() {
        return Ok(today);
    }
    let dir = app.path().app_config_dir()?;
    Ok(newest_log_in(&dir).unwrap_or(today))
}

fn newest_log_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| Some((log_file_date(entry.file_name().to_str()?)?, entry.path())))
        .max_by_key(|(date, _)| *date)
        .map(|(_, path)| path)
}

/// Writes to `log_<today>.txt` and moves on to the next day's file when the date changes. The
/// name used to be fixed at launch, so a copy left running in the tray wrote a week of logs into
/// a file named after its first day, which the next launch then deleted as old.
struct DailyLog {
    dir: PathBuf,
    date: NaiveDate,
    file: File,
}

impl DailyLog {
    fn open(dir: &Path, date: NaiveDate) -> std::io::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(log_file_name(date)))?;
        Ok(Self {
            dir: dir.to_path_buf(),
            date,
            file,
        })
    }

    /// Switch files when `today` is no longer the day being written. A day that cannot be opened
    /// keeps writing to the previous file: losing the name is better than losing the lines.
    fn roll_to(&mut self, today: NaiveDate) {
        if today == self.date {
            return;
        }
        if let Ok(next) = Self::open(&self.dir, today) {
            *self = next;
            // A long-running copy would otherwise only shed old logs at its next launch.
            remove_expired_logs(&self.dir, today);
        }
    }
}

impl Write for DailyLog {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.roll_to(Local::now().date_naive());
        self.file.write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

pub fn setup_logging(app: &AppHandle, _store: Arc<Store<Wry>>) -> Result<()> {
    let sub = Registry::default().with(
        tracing_subscriber::fmt::layer()
            .with_file(true)
            .with_line_number(true)
            .with_ansi(true)
            .with_filter(EnvFilter::from_default_env()),
    );

    // Enable logs by default. TODO: remove?
    let rust_log = env::var("RUST_LOG").unwrap_or_else(|_| config::DEFAULT_LOG_DIRECTIVE.to_owned());

    let dir = app.path().app_config_dir()?;
    let today = Local::now().date_naive();
    let log = DailyLog::open(&dir, today).context(format!("failed to open the log file in {}", dir.display()))?;
    tracing::subscriber::set_global_default(
        sub.with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(Mutex::new(log))
                .with_filter(EnvFilter::new(rust_log.clone())),
        ),
    )?;

    tracing::debug!("LEVEL {}", rust_log);
    tracing::debug!("Setup logging to file at {}", dir.join(log_file_name(today)).display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, DATE_FORMAT).unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vibe-logs-{name}-{}", crate::ffmpeg::random_string(10)));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn a_log_name_carries_its_day() {
        assert_eq!(log_file_name(day("2026-12-01")), "log_2026-12-01.txt");
        assert_eq!(log_file_date("log_2026-12-01.txt"), Some(day("2026-12-01")));
        for other in [
            "log_.txt",
            "log_2026-13-01.txt",
            "log_2026-12-01.txt.bak",
            "app_config.json",
            "catalog_2026-12-01.txt",
            "log_2026-12-01",
        ] {
            assert_eq!(log_file_date(other), None, "{other}");
        }
    }

    #[test]
    fn seven_days_of_logs_are_kept() {
        let today = day("2026-12-10");
        assert!(!log_is_expired(today, today));
        assert!(!log_is_expired(day("2026-12-04"), today), "the seventh day, counting today");
        assert!(log_is_expired(day("2026-12-03"), today));
        assert!(log_is_expired(day("2025-01-01"), today));
        assert!(!log_is_expired(day("2026-12-11"), today), "a clock set back deletes nothing");
    }

    #[test]
    fn the_sweep_removes_only_logs_past_keeping() {
        let dir = scratch("sweep");
        let today = day("2026-12-10");
        let names = [
            "log_2026-12-10.txt",
            "log_2026-12-09.txt",
            "log_2026-12-04.txt",
            "log_2026-12-03.txt",
            "log_2026-11-01.txt",
            "app_config.json",
            "update-memory.json",
        ];
        for name in names {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        // Named like an old log, but a folder: not touched.
        std::fs::create_dir(dir.join("log_2020-01-01.txt")).unwrap();

        let mut removed: Vec<String> = remove_expired_logs(&dir, today)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        removed.sort();

        assert_eq!(removed, ["log_2026-11-01.txt", "log_2026-12-03.txt"]);
        for kept in [
            "log_2026-12-10.txt",
            "log_2026-12-09.txt",
            "log_2026-12-04.txt",
            "app_config.json",
            "update-memory.json",
            "log_2020-01-01.txt",
        ] {
            assert!(dir.join(kept).exists(), "{kept}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_writer_moves_to_a_new_file_when_the_day_changes() {
        let dir = scratch("roll");
        // Old enough that the roll below also sweeps it.
        std::fs::write(dir.join("log_2026-11-20.txt"), b"old").unwrap();
        let mut log = DailyLog::open(&dir, day("2026-12-09")).unwrap();
        log.file.write_all(b"before midnight\n").unwrap();
        log.roll_to(day("2026-12-09"));
        assert_eq!(log.date, day("2026-12-09"));

        log.roll_to(day("2026-12-10"));
        log.file.write_all(b"after midnight\n").unwrap();

        assert_eq!(
            std::fs::read_to_string(dir.join("log_2026-12-09.txt")).unwrap(),
            "before midnight\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("log_2026-12-10.txt")).unwrap(),
            "after midnight\n"
        );
        assert!(!dir.join("log_2026-11-20.txt").exists());
        assert_eq!(newest_log_in(&dir), Some(dir.join("log_2026-12-10.txt")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
