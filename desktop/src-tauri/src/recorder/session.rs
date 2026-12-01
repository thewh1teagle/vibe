//! Session folders: naming, finding the segments of a source, the recovery scan, save and discard.

use super::io::Fs;
use super::manifest::{Manifest, ManifestSource, Role, SessionState, MANIFEST_VERSION, MIXED_FILE};
use super::status::{InterruptedRecording, InterruptedSource};
use super::wav::{self, SampleFormat, HEADER_LEN};
use chrono::{DateTime, FixedOffset};
use std::collections::BTreeMap;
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

/// `mic-0001.wav` → `("mic", 1)`. The index has four digits or more: a session that outlives
/// 9999 segments keeps counting.
fn parse_segment(name: &str) -> Option<(&str, u64)> {
    let (prefix, index) = name.strip_suffix(".wav")?.rsplit_once('-')?;
    let numeric = index.len() >= 4 && index.bytes().all(|b| b.is_ascii_digit());
    (numeric && !prefix.is_empty()).then(|| index.parse().ok().map(|index| (prefix, index)))?
}

/// A source's segment files that exist, in recording order. The folder is the truth: a segment
/// created just before a crash may be missing from the manifest.
pub fn segments_on_disk(fs: &dyn Fs, dir: &Path, source: &ManifestSource) -> Vec<PathBuf> {
    let mut found: Vec<(u64, String)> = fs
        .read_dir(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| !entry.is_dir)
        .filter_map(|entry| {
            let index = parse_segment(&entry.name)
                .filter(|(prefix, _)| *prefix == source.prefix)
                .map(|(_, index)| index)?;
            Some((index, entry.name))
        })
        .collect();
    // By number, not by name: `mic-10000.wav` comes after `mic-9999.wav`.
    found.sort();
    found.into_iter().map(|(_, name)| dir.join(name)).collect()
}

/// How much audio the folder holds, judged by file sizes alone: whole frames for the segments
/// of a known source, bytes past the header for any other WAV file (the mixed file, a segment
/// the manifest does not know). Zero means there is truly nothing to lose; an error means that
/// could not be established, and then nothing may be removed.
pub fn held_audio(fs: &dyn Fs, dir: &Path, manifest: &Manifest) -> io::Result<u64> {
    let mut held = 0u64;
    for entry in fs.read_dir(dir)? {
        if entry.is_dir || !entry.name.ends_with(".wav") {
            continue;
        }
        let data = fs.len(&dir.join(&entry.name))?.saturating_sub(HEADER_LEN);
        let source =
            parse_segment(&entry.name).and_then(|(prefix, _)| manifest.sources.iter().find(|source| source.prefix == prefix));
        held += match source {
            Some(source) => data / source.format().bytes_per_frame(),
            None => data,
        };
    }
    Ok(held)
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

/// The session's manifest; if it is unreadable (a crash tore it, the disk lost it), one put
/// together from the segment files, so that the audio next to it is not hidden by that.
pub fn load(fs: &dyn Fs, dir: &Path) -> io::Result<Manifest> {
    Manifest::load(fs, dir).or_else(|error| rebuild(fs, dir).ok_or(error))
}

/// A manifest from what the folder holds: one source per `mic*-NNNN.wav` / `system*-NNNN.wav`
/// family with audio in it, its format read from a segment's header. `None` when no segment
/// with audio and a readable header is there. Names and start offsets are gone with the
/// manifest; the audio is not.
fn rebuild(fs: &dyn Fs, dir: &Path) -> Option<Manifest> {
    let id = dir.file_name()?.to_str()?.to_string();
    let mut families: BTreeMap<String, Vec<(u64, String)>> = BTreeMap::new();
    for entry in fs.read_dir(dir).ok()? {
        if entry.is_dir {
            continue;
        }
        if let Some((prefix, index)) = parse_segment(&entry.name) {
            families
                .entry(prefix.to_string())
                .or_default()
                .push((index, entry.name.clone()));
        }
    }
    let mut sources = Vec::new();
    for (prefix, mut segments) in families {
        let role = match prefix.trim_end_matches(|c: char| c.is_ascii_digit()) {
            "mic" => Role::Mic,
            "system" => Role::System,
            _ => continue,
        };
        segments.sort();
        let described = segments.iter().find_map(|(_, name)| {
            let path = dir.join(name);
            let info = wav::inspect(fs, &path)
                .ok()
                .filter(|info| info.frames > 0 && info.channels > 0)?;
            let sample_format = match info.block_align / info.channels {
                2 => SampleFormat::I16,
                4 => SampleFormat::F32,
                _ => return None,
            };
            Some((info.sample_rate, info.channels, sample_format))
        });
        let Some((sample_rate, channels, sample_format)) = described else {
            continue;
        };
        sources.push(ManifestSource {
            role,
            prefix,
            device_name: match role {
                Role::Mic => "Microphone".to_string(),
                Role::System => "System audio".to_string(),
            },
            device_id: String::new(),
            sample_rate,
            channels,
            sample_format,
            segments: segments.into_iter().map(|(_, name)| name).collect(),
            gap_fill: true,
            first_sample_at: None,
            first_sample_offset_ms: None,
            frames: None,
            filled_frames: None,
            dropped_frames: None,
            peak: None,
            failed: None,
        });
    }
    if sources.is_empty() {
        return None;
    }
    // The id starts with the local start time.
    let started_at = id
        .get(..15)
        .and_then(|stamp| chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok())
        .and_then(|naive| naive.and_local_timezone(chrono::Local).earliest())
        .map(|at| at.fixed_offset().to_rfc3339())
        .unwrap_or_default();
    Some(Manifest {
        version: MANIFEST_VERSION,
        app_version: String::new(),
        session_id: id,
        started_at,
        name: None,
        state: SessionState::Recording,
        ephemeral: false,
        sources,
        duration_ms: None,
        warning: None,
        sources_kept: false,
    })
}

/// Every session folder with a manifest, read or rebuilt.
pub fn sessions(fs: &dyn Fs, root: &Path) -> Vec<(PathBuf, Manifest)> {
    let mut found: Vec<(PathBuf, Manifest)> = fs
        .read_dir(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry.is_dir && is_valid_id(&entry.name))
        .filter_map(|entry| {
            let dir = root.join(&entry.name);
            let manifest = load(fs, &dir).ok()?;
            // The folder name is the id; a manifest that disagrees is not ours to trust.
            (manifest.session_id == entry.name).then_some((dir, manifest))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// The launch scan. Returns what can be recovered and tidies what cannot matter any more: saved
/// sessions (their project has the audio), dictation captures, and sessions that hold no audio
/// at all, by the size of their files. A folder whose files cannot be sized is left alone.
/// `skip` names the sessions this process is working on; they are neither listed nor touched.
pub fn interrupted(fs: &dyn Fs, root: &Path, skip: &dyn Fn(&str) -> bool) -> Vec<InterruptedRecording> {
    let mut found = Vec::new();
    for (dir, manifest) in sessions(fs, root) {
        // Kept for the user after its project was saved: not offered again, never removed here.
        if skip(&manifest.session_id) || manifest.state == SessionState::Kept {
            continue;
        }
        if manifest.state == SessionState::Saved || manifest.ephemeral {
            fs.remove_dir_all(&dir).ok();
            continue;
        }
        match held_audio(fs, &dir, &manifest) {
            Ok(0) => {
                fs.remove_dir_all(&dir).ok();
                continue;
            }
            Ok(_) => {}
            Err(_) => continue,
        }
        // Never zero for a session that holds audio: zero means "nothing to recover".
        let duration_ms = recorded_duration_ms(fs, &dir, &manifest).max(1);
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
///
/// A session whose delivered file holds less than its captures (`sources_kept`) keeps them:
/// it is marked `kept`, and only the delivered copy, which the project now has, is removed.
pub fn complete(fs: &dyn Fs, dir: &Path) -> io::Result<()> {
    if !fs.exists(dir) {
        return Ok(());
    }
    if let Ok(mut manifest) = Manifest::load(fs, dir) {
        if manifest.sources_kept || manifest.state == SessionState::Kept {
            manifest.state = SessionState::Kept;
            manifest.save(fs, dir)?;
            fs.remove_file(&dir.join(MIXED_FILE)).ok();
            return Ok(());
        }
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

    #[test]
    fn segment_names_carry_a_prefix_and_an_index_of_four_digits_or_more() {
        assert_eq!(parse_segment("mic-0001.wav"), Some(("mic", 1)));
        assert_eq!(parse_segment("system2-9999.wav"), Some(("system2", 9999)));
        assert_eq!(parse_segment("mic-10000.wav"), Some(("mic", 10_000)));
        for other in [
            "mixed.wav",
            "mic-001.wav",
            "mic-00a1.wav",
            "-0001.wav",
            "mic-0001.wav.part",
            "session.json",
        ] {
            assert_eq!(parse_segment(other), None, "{other}");
        }
    }
}
