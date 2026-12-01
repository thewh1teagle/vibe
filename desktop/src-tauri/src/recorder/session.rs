//! Session folders: naming, finding the segments of a source, the recovery scan, save and discard.

use super::io::Fs;
use super::manifest::{Manifest, ManifestSource, SessionState, MIXED_FILE};
use super::status::{InterruptedRecording, InterruptedSource};
use super::wav::{self, HEADER_LEN};
use chrono::{DateTime, FixedOffset};
use std::io;
use std::path::{Path, PathBuf};

/// `<YYYYMMDD-HHmmss>-<4 chars>`, from the start time. `salt` only has to differ between tries.
pub fn session_id(start: &DateTime<FixedOffset>, salt: u64) -> String {
    const ALPHABET: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    // splitmix64: four well-mixed characters out of whatever the salt is.
    let mut x = salt.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    let suffix: String = (0..4).map(|i| ALPHABET[((x >> (i * 8)) % 36) as usize] as char).collect();
    format!("{}-{suffix}", start.format("%Y%m%d-%H%M%S"))
}

/// Ids come back from the webview; only our own shape may name a folder.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A source's segment files that exist, in order. The folder is the truth: a segment created
/// just before a crash may be missing from the manifest.
pub fn segments_on_disk(fs: &dyn Fs, dir: &Path, source: &ManifestSource) -> Vec<PathBuf> {
    let marker = format!("{}-", source.prefix);
    let mut names: Vec<String> = fs
        .read_dir(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| !entry.is_dir)
        .map(|entry| entry.name)
        .filter(|name| {
            name.strip_prefix(&marker)
                .and_then(|rest| rest.strip_suffix(".wav"))
                .is_some_and(|index| index.len() == 4 && index.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    names.sort();
    names.into_iter().map(|name| dir.join(name)).collect()
}

/// Milliseconds of audio a source holds, judged by file sizes alone (headers may be stale).
fn source_duration_ms(fs: &dyn Fs, dir: &Path, source: &ManifestSource) -> u64 {
    let format = source.format();
    let frames: u64 = segments_on_disk(fs, dir, source)
        .iter()
        .map(|path| fs.len(path).unwrap_or(0).saturating_sub(HEADER_LEN) / format.bytes_per_frame())
        .sum();
    if frames == 0 {
        return 0;
    }
    // Never zero for a source that holds audio: zero means "nothing to recover".
    (source.first_sample_offset_ms.unwrap_or(0) + format.ms_of(frames)).max(1)
}

pub fn recorded_duration_ms(fs: &dyn Fs, dir: &Path, manifest: &Manifest) -> u64 {
    let raw = manifest
        .sources
        .iter()
        .map(|source| source_duration_ms(fs, dir, source))
        .max()
        .unwrap_or(0);
    if raw > 0 {
        return raw;
    }
    wav::inspect(fs, &dir.join(MIXED_FILE))
        .map(|info| info.duration_ms())
        .unwrap_or(0)
}

/// Every session folder with a readable manifest.
pub fn sessions(fs: &dyn Fs, root: &Path) -> Vec<(PathBuf, Manifest)> {
    let mut found: Vec<(PathBuf, Manifest)> = fs
        .read_dir(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.is_dir && is_valid_id(&entry.name))
        .filter_map(|entry| {
            let dir = root.join(&entry.name);
            let manifest = Manifest::load(fs, &dir).ok()?;
            // The folder name is the id; a manifest that disagrees is not ours to trust.
            (manifest.session_id == entry.name).then_some((dir, manifest))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// The launch scan. Returns what can be recovered and tidies what cannot matter any more: saved
/// sessions (their project has the audio), dictation captures, and sessions that hold no audio.
/// `skip` names the sessions this process is working on; they are neither listed nor touched.
pub fn interrupted(fs: &dyn Fs, root: &Path, skip: &dyn Fn(&str) -> bool) -> Vec<InterruptedRecording> {
    let mut found = Vec::new();
    for (dir, manifest) in sessions(fs, root) {
        if skip(&manifest.session_id) {
            continue;
        }
        if manifest.state == SessionState::Saved || manifest.ephemeral {
            fs.remove_dir_all(&dir).ok();
            continue;
        }
        let duration_ms = recorded_duration_ms(fs, &dir, &manifest);
        if duration_ms == 0 {
            fs.remove_dir_all(&dir).ok();
            continue;
        }
        found.push(InterruptedRecording {
            session_id: manifest.session_id,
            started_at: manifest.started_at,
            name: manifest.name,
            duration_ms,
            sources: manifest
                .sources
                .iter()
                .map(|source| InterruptedSource {
                    role: source.role,
                    name: source.device_name.clone(),
                })
                .collect(),
        });
    }
    found
}

/// The project is saved: mark it, then remove the raw captures and the folder. Marking first
/// means a crash half way leaves a folder the next scan removes instead of recovering again.
pub fn complete(fs: &dyn Fs, dir: &Path) -> io::Result<()> {
    if !fs.exists(dir) {
        return Ok(());
    }
    if let Ok(mut manifest) = Manifest::load(fs, dir) {
        manifest.state = SessionState::Saved;
        manifest.save(fs, dir)?;
    }
    fs.remove_dir_all(dir)
}

pub fn discard(fs: &dyn Fs, dir: &Path) -> io::Result<()> {
    if !fs.exists(dir) {
        return Ok(());
    }
    fs.remove_dir_all(dir)
}

/// Remove finished dictation captures other than `keep`.
pub fn remove_ephemeral(fs: &dyn Fs, root: &Path, keep: &dyn Fn(&str) -> bool) {
    for (dir, manifest) in sessions(fs, root) {
        if manifest.ephemeral && !keep(&manifest.session_id) {
            fs.remove_dir_all(&dir).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_dated_and_safe() {
        let start = DateTime::parse_from_rfc3339("2026-12-01T14:32:05+02:00").unwrap();
        let id = session_id(&start, 1);
        assert!(id.starts_with("20261201-143205-"), "{id}");
        assert_eq!(id.len(), "20261201-143205-".len() + 4);
        assert!(is_valid_id(&id));
        assert_ne!(id, session_id(&start, 2));
        for bad in ["", "..", "a/b", "a\\b", "20261201-143205-ab12/../x", "a b"] {
            assert!(!is_valid_id(bad), "{bad:?}");
        }
    }
}
