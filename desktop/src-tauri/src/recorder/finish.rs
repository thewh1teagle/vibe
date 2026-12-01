//! From finalised (or crashed) captures to the one file handed to the app.
//!
//! Repair headers if needed, render every source into `mixed.wav.part`, verify it, rename it,
//! mark the manifest `mixed`. Nothing here deletes a capture: if the mix fails, the best single
//! source is delivered instead and every raw file stays in the folder. The same goes for a
//! capture that cannot be read in full (a header that could not be repaired on a full disk, a
//! segment the files or the manifest say should hold more): what is readable is delivered, the
//! session is marked `sources_kept`, and saving the project then leaves the captures alone.

use super::io::Fs;
use super::live::role_label;
use super::manifest::{Manifest, ManifestSource, SessionState, MIXED_FILE, MIXED_PART_FILE};
use super::session::{self, segments_on_disk};
use super::status::{silence_warning, FinishPayload, FinishedSource, Stage, SILENCE_PEAK_THRESHOLD};
use super::wav::{self, SampleFormat, WavFormat, HEADER_LEN};
use std::path::{Path, PathBuf};

/// One source for the mix: its segments in order, and how long after the session start its
/// first sample was captured.
#[derive(Debug, Clone, PartialEq)]
pub struct MixInput {
    pub segments: Vec<PathBuf>,
    pub delay_ms: u64,
}

/// Renders sources into one 16 kHz mono 16-bit WAV. ffmpeg in the app; a fake in tests.
pub trait Mixer: Send + Sync {
    fn render(&self, inputs: &[MixInput], out: &Path) -> Result<(), String>;
}

#[derive(Debug, PartialEq)]
pub enum FinishError {
    /// No source holds any audio, by the size of the files on disk. The folder has nothing
    /// worth keeping. Never returned because something could not be read or repaired.
    NoAudio,
    /// The captures are intact in the folder but no deliverable file could be produced.
    Failed(String),
}

struct Surveyed {
    input: MixInput,
    duration_ms: u64,
    format: WavFormat,
}

/// Bring one source's files and manifest entry up to date. `repair` rewrites headers from the
/// file sizes, which is what a session that was never finalised needs.
///
/// Returns what can be mixed, and whether that is less than the source holds: fewer frames than
/// the file sizes say (a header that could not be repaired or read) or than the writers counted
/// at Stop (a segment that is not where it should be).
fn survey(fs: &dyn Fs, dir: &Path, source: &mut ManifestSource, repair: bool) -> (Option<Surveyed>, bool) {
    let format = source.format();
    let claimed = source.frames.unwrap_or(0);
    let mut frames = 0u64;
    let mut present = 0u64;
    let mut unsized_file = false;
    let mut segments = Vec::new();
    for path in segments_on_disk(fs, dir, source) {
        match fs.len(&path) {
            Ok(len) => present += len.saturating_sub(HEADER_LEN) / format.bytes_per_frame(),
            Err(_) => unsized_file = true,
        }
        let repaired = if repair { wav::repair(fs, &path, &format).ok() } else { None };
        // Without a repair (not wanted, or the disk refused the write): what the header as it
        // stands makes readable. Reading changes nothing on disk.
        let held = repaired.or_else(|| wav::inspect(fs, &path).ok().map(|info| info.frames));
        match held {
            Some(count) if count > 0 => {
                frames += count;
                segments.push(path);
            }
            _ => {}
        }
    }
    let short = unsized_file || frames < present.max(claimed);
    source.segments = segments
        .iter()
        .filter_map(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .collect();
    source.frames = Some(frames);
    if source.peak.is_none() {
        source.peak = Some(scan_peak(fs, &segments, &format));
    }
    let surveyed = (frames > 0).then(|| Surveyed {
        input: MixInput {
            segments,
            delay_ms: source.first_sample_offset_ms.unwrap_or(0),
        },
        duration_ms: source.first_sample_offset_ms.unwrap_or(0) + format.ms_of(frames),
        format,
    });
    (surveyed, short)
}

/// Peak of a source read back from its files, for a session whose process died with the meter.
fn scan_peak(fs: &dyn Fs, segments: &[PathBuf], format: &WavFormat) -> f32 {
    const BLOCK: usize = 1 << 20;
    let mut peak = 0.0f32;
    for path in segments {
        let Ok(info) = wav::inspect(fs, path) else { continue };
        let end = info.data_offset + info.frames * u64::from(info.block_align);
        let mut at = info.data_offset;
        while at < end {
            let want = ((end - at) as usize).min(BLOCK);
            let Ok(bytes) = fs.read_at(path, at, want) else { break };
            if bytes.is_empty() {
                break;
            }
            at += bytes.len() as u64;
            let block_peak = match format.sample_format {
                SampleFormat::I16 => bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| (f32::from(i16::from_le_bytes(*b)) / 32768.0).abs())
                    .fold(0.0, f32::max),
                SampleFormat::F32 => bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b).abs())
                    .filter(|value| value.is_finite())
                    .fold(0.0, f32::max),
            };
            peak = peak.max(block_peak);
        }
    }
    peak.min(1.0)
}

/// The rendered file must hold audio and be as long as the longest source, give or take.
fn verify(fs: &dyn Fs, out: &Path, expected_ms: u64) -> Result<u64, String> {
    let info = wav::inspect(fs, out).map_err(|error| format!("the mixed file is unreadable: {error}"))?;
    let duration_ms = info.duration_ms();
    if info.frames == 0 {
        return Err("the mixed file is empty".to_string());
    }
    // ffmpeg's own rounding is a few milliseconds; half a percent covers resampling of hours.
    let tolerance = (expected_ms / 200).max(300);
    if duration_ms + tolerance < expected_ms || duration_ms > expected_ms + tolerance {
        return Err(format!(
            "the mixed file is {duration_ms} ms long but the capture is {expected_ms} ms"
        ));
    }
    Ok(duration_ms)
}

fn render_verified(fs: &dyn Fs, mixer: &dyn Mixer, inputs: &[MixInput], part: &Path, expected_ms: u64) -> Result<u64, String> {
    fs.remove_file(part).ok();
    let result = mixer.render(inputs, part).and_then(|()| verify(fs, part, expected_ms));
    if result.is_err() {
        fs.remove_file(part).ok();
    }
    result
}

/// Last resort without a working ffmpeg: the source's own samples, segments joined, untouched.
fn join_raw(fs: &dyn Fs, source: &Surveyed, part: &Path) -> Result<u64, String> {
    const BLOCK: usize = 1 << 20;
    let limit = u64::from(u32::MAX - 36);
    let mut pieces = Vec::new();
    let mut total = 0u64;
    for path in &source.input.segments {
        let info = wav::inspect(fs, path).map_err(|error| error.to_string())?;
        let bytes = info.frames * u64::from(info.block_align);
        if total + bytes > limit {
            break;
        }
        total += bytes;
        pieces.push((path, info.data_offset, bytes));
    }
    if total == 0 {
        return Err("nothing to copy".to_string());
    }
    let copy = || -> std::io::Result<()> {
        let mut out = fs.create(part)?;
        out.append(&wav::header(&source.format, total as u32))?;
        for (path, offset, bytes) in &pieces {
            let mut done = 0u64;
            while done < *bytes {
                let block = fs.read_at(path, offset + done, ((bytes - done) as usize).min(BLOCK))?;
                if block.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "segment is shorter than its header says",
                    ));
                }
                out.append(&block)?;
                done += block.len() as u64;
            }
        }
        out.sync_data()
    };
    match copy() {
        Ok(()) => Ok(source.format.ms_of(total / source.format.bytes_per_frame())),
        Err(error) => {
            fs.remove_file(part).ok();
            Err(error.to_string())
        }
    }
}

/// What a full disk cost: audio that was delivered while nothing could be written.
fn dropped_warning(manifest: &Manifest) -> Option<String> {
    let lost: Vec<String> = manifest
        .sources
        .iter()
        .filter_map(|source| {
            let ms = source.format().ms_of(source.dropped_frames?);
            (ms > 0).then(|| {
                format!(
                    "{:.1} s of {} audio",
                    ms as f64 / 1000.0,
                    role_label(source.role).to_lowercase()
                )
            })
        })
        .collect();
    (!lost.is_empty()).then(|| {
        format!(
            "{} could not be saved while writing to the disk failed (it was full); silence stands in for it",
            lost.join(" and ")
        )
    })
}

fn join_warnings(parts: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn payload(dir: &Path, manifest: &Manifest, duration_ms: u64, recovered: bool) -> FinishPayload {
    FinishPayload {
        path: dir.join(MIXED_FILE).to_string_lossy().into_owned(),
        name: manifest.media_name(),
        warning: manifest.warning.clone(),
        session_id: manifest.session_id.clone(),
        started_at: manifest.started_at.clone(),
        duration_ms,
        recovered,
        sources_kept: manifest.sources_kept,
        sources: manifest
            .sources
            .iter()
            .map(|source| {
                let peak = source.peak.unwrap_or(0.0);
                FinishedSource {
                    role: source.role,
                    name: source.device_name.clone(),
                    duration_ms: source.format().ms_of(source.frames.unwrap_or(0)),
                    peak,
                    had_signal: peak >= SILENCE_PEAK_THRESHOLD,
                }
            })
            .collect(),
    }
}

/// Produce `mixed.wav` for the session in `dir` and return what `record_finish` should say.
/// `recovered` is true when this runs for a session an earlier process left behind.
pub fn finish_session(
    fs: &dyn Fs,
    mixer: &dyn Mixer,
    dir: &Path,
    recovered: bool,
    progress: &dyn Fn(Stage),
) -> Result<FinishPayload, FinishError> {
    let mut manifest = session::load(fs, dir).map_err(|error| {
        FinishError::Failed(format!(
            "The recording's description is unreadable ({error}). Whatever was captured is kept in {}",
            dir.display()
        ))
    })?;
    let mixed = dir.join(MIXED_FILE);
    let part = dir.join(MIXED_PART_FILE);

    // Finished before, never saved (the app closed between `record_finish` and the project
    // save): the file is already there.
    if manifest.state == SessionState::Mixed {
        if let Ok(info) = wav::inspect(fs, &mixed) {
            if info.frames > 0 {
                return Ok(payload(dir, &manifest, info.duration_ms(), recovered));
            }
        }
    }

    progress(Stage::Finalizing);
    let repair = recovered || manifest.state == SessionState::Recording;
    if manifest.state == SessionState::Recording {
        // The meter died with the process; read the peaks back from the files.
        for source in &mut manifest.sources {
            source.peak = None;
        }
    }
    let mut surveyed = Vec::new();
    // Sources of which less can be mixed than they hold.
    let mut short = Vec::new();
    for source in &mut manifest.sources {
        let (found, is_short) = survey(fs, dir, source, repair);
        surveyed.extend(found);
        if is_short {
            short.push(role_label(source.role).to_lowercase());
        }
    }
    // The file starts with the first captured sample, not with the time the streams took to open.
    let earliest_ms = surveyed.iter().map(|source| source.input.delay_ms).min().unwrap_or(0);
    for source in &mut surveyed {
        source.input.delay_ms -= earliest_ms;
        source.duration_ms -= earliest_ms;
    }
    manifest.state = SessionState::Stopped;
    // Best effort: with a full disk the captures are still intact and can be mixed.
    manifest.save(fs, dir).ok();
    if surveyed.is_empty() {
        // Empty only if the files say so. "Could not read" or "could not repair" is not empty.
        return Err(match session::held_audio(fs, dir, &manifest) {
            Ok(0) => FinishError::NoAudio,
            Ok(_) => FinishError::Failed(format!(
                "The recording holds audio that could not be read. The captured audio is kept in {}",
                dir.display()
            )),
            Err(error) => FinishError::Failed(format!(
                "The recording could not be read ({error}). Whatever was captured is kept in {}",
                dir.display()
            )),
        });
    }

    let inputs: Vec<MixInput> = surveyed.iter().map(|source| source.input.clone()).collect();
    let expected_ms = surveyed.iter().map(|source| source.duration_ms).max().unwrap_or(0);
    progress(if inputs.len() > 1 { Stage::Mixing } else { Stage::Normalizing });

    let mut mix_warning = None;
    // The delivered file holds less than the captures: they must outlive the project's save.
    let mut sources_kept = !short.is_empty();
    let duration_ms = match render_verified(fs, mixer, &inputs, &part, expected_ms) {
        Ok(duration_ms) => duration_ms,
        Err(mix_error) => {
            // Longest first; compare durations, not sample counts (rates and channels differ).
            let best = surveyed
                .iter()
                .max_by_key(|source| source.duration_ms)
                .ok_or(FinishError::NoAudio)?;
            let alone = [best.input.clone()];
            let fallback = if inputs.len() > 1 {
                progress(Stage::Normalizing);
                render_verified(fs, mixer, &alone, &part, best.duration_ms)
            } else {
                Err(mix_error.clone())
            };
            let duration_ms = match fallback {
                Ok(duration_ms) => duration_ms,
                Err(_) => join_raw(fs, best, &part).map_err(|copy_error| {
                    FinishError::Failed(format!(
                        "The recording could not be processed ({mix_error}; {copy_error}). The captured audio is kept in {}",
                        dir.display()
                    ))
                })?,
            };
            // One source of several, or a raw copy cut at the 4 GiB a WAV file can hold.
            sources_kept |= inputs.len() > 1 || duration_ms + (best.duration_ms / 200).max(300) < best.duration_ms;
            mix_warning = Some(if inputs.len() > 1 {
                format!(
                    "Audio merge failed, so only one source is in this file; every captured source is kept in {}: {mix_error}",
                    dir.display()
                )
            } else {
                format!("Audio conversion failed; the unprocessed capture is used: {mix_error}")
            });
            duration_ms
        }
    };

    fs.rename(&part, &mixed)
        .map_err(|error| FinishError::Failed(format!("could not finish the mixed file: {error}")))?;

    let session_peak = manifest.sources.iter().filter_map(|source| source.peak).fold(0.0, f32::max);
    let names: Vec<String> = manifest.sources.iter().map(|source| source.device_name.clone()).collect();
    let short_warning = (!short.is_empty()).then(|| {
        format!(
            "Part of the {} capture could not be read, so this file may be shorter than the recording; every captured source is kept in {}",
            short.join(" and "),
            dir.display()
        )
    });
    let kept_warning = (sources_kept && short.is_empty() && inputs.len() == 1).then(|| {
        format!(
            "This file does not hold the whole recording; the captured audio is kept in {}",
            dir.display()
        )
    });
    manifest.warning = join_warnings([
        silence_warning(session_peak, &names),
        mix_warning,
        short_warning,
        kept_warning,
        dropped_warning(&manifest),
    ]);
    manifest.sources_kept = sources_kept;
    manifest.state = SessionState::Mixed;
    manifest.save(fs, dir).ok();
    Ok(payload(dir, &manifest, duration_ms, recovered))
}
