//! WAV headers: writing them, reading them back, and repairing one from the file's length.
//!
//! Segments are plain 44-byte-header PCM files (16-bit integer or 32-bit float). The header is
//! rewritten every couple of seconds while recording; after a crash it may lag the data, and
//! [`repair`] sets it from the file size.

use super::io::Fs;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

pub const HEADER_LEN: u64 = 44;
const TAG_PCM: u16 = 1;
const TAG_FLOAT: u16 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SampleFormat {
    I16,
    F32,
}

/// What a source records in. Fixed for the whole session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: SampleFormat,
}

impl WavFormat {
    pub fn bytes_per_sample(&self) -> u64 {
        match self.sample_format {
            SampleFormat::I16 => 2,
            SampleFormat::F32 => 4,
        }
    }

    pub fn bytes_per_frame(&self) -> u64 {
        self.bytes_per_sample() * u64::from(self.channels.max(1))
    }

    pub fn frames_in(&self, ns: u64) -> u64 {
        (u128::from(ns) * u128::from(self.sample_rate) / 1_000_000_000) as u64
    }

    pub fn ns_of(&self, frames: u64) -> u64 {
        (u128::from(frames) * 1_000_000_000 / u128::from(self.sample_rate.max(1))) as u64
    }

    pub fn ms_of(&self, frames: u64) -> u64 {
        self.ns_of(frames) / 1_000_000
    }
}

pub fn header(format: &WavFormat, data_len: u32) -> [u8; HEADER_LEN as usize] {
    let block_align = format.bytes_per_frame() as u16;
    let tag = match format.sample_format {
        SampleFormat::I16 => TAG_PCM,
        SampleFormat::F32 => TAG_FLOAT,
    };
    let mut out = [0u8; HEADER_LEN as usize];
    out[0..4].copy_from_slice(b"RIFF");
    out[4..8].copy_from_slice(&(36 + data_len).to_le_bytes());
    out[8..12].copy_from_slice(b"WAVE");
    out[12..16].copy_from_slice(b"fmt ");
    out[16..20].copy_from_slice(&16u32.to_le_bytes());
    out[20..22].copy_from_slice(&tag.to_le_bytes());
    out[22..24].copy_from_slice(&format.channels.to_le_bytes());
    out[24..28].copy_from_slice(&format.sample_rate.to_le_bytes());
    out[28..32].copy_from_slice(&(format.sample_rate * u32::from(block_align)).to_le_bytes());
    out[32..34].copy_from_slice(&block_align.to_le_bytes());
    out[34..36].copy_from_slice(&((format.bytes_per_sample() * 8) as u16).to_le_bytes());
    out[36..40].copy_from_slice(b"data");
    out[40..44].copy_from_slice(&data_len.to_le_bytes());
    out
}

/// A WAV file as found on disk (ours or ffmpeg's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub block_align: u16,
    pub data_offset: u64,
    /// Whole frames really present: the declared length, capped by the file's size.
    pub frames: u64,
}

impl WavInfo {
    pub fn duration_ms(&self) -> u64 {
        if self.sample_rate == 0 {
            return 0;
        }
        (u128::from(self.frames) * 1000 / u128::from(self.sample_rate)) as u64
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Walk the RIFF chunks in `head` (the start of a file `file_len` bytes long).
pub fn parse(head: &[u8], file_len: u64) -> Option<WavInfo> {
    if head.get(0..4)? != b"RIFF" || head.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut at = 12usize;
    let mut format: Option<(u32, u16, u16)> = None;
    loop {
        let id = head.get(at..at + 4)?;
        let size = u32_at(head, at + 4)?;
        let body = at + 8;
        if id == b"fmt " {
            format = Some((u32_at(head, body + 4)?, u16_at(head, body + 2)?, u16_at(head, body + 12)?));
        } else if id == b"data" {
            let (sample_rate, channels, block_align) = format?;
            if block_align == 0 || sample_rate == 0 {
                return None;
            }
            let data_offset = body as u64;
            let present = file_len.saturating_sub(data_offset);
            // A writer that never finalised leaves 0 or 0xFFFFFFFF here; the file size decides.
            let declared = u64::from(size);
            let bytes = if size == 0 || size == u32::MAX {
                present
            } else {
                declared.min(present)
            };
            return Some(WavInfo {
                sample_rate,
                channels,
                block_align,
                data_offset,
                frames: bytes / u64::from(block_align),
            });
        }
        at = body.checked_add(size as usize)?.checked_add(size as usize & 1)?;
    }
}

pub fn inspect(fs: &dyn Fs, path: &Path) -> io::Result<WavInfo> {
    let len = fs.len(path)?;
    let head = fs.read_at(path, 0, 64 * 1024)?;
    parse(&head, len).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a readable WAV file"))
}

/// Make a segment's header say what the file holds. `format` comes from the manifest, so even a
/// file whose header never reached the disk becomes valid. Returns the frames it holds.
pub fn repair(fs: &dyn Fs, path: &Path, format: &WavFormat) -> io::Result<u64> {
    let len = fs.len(path)?;
    let frame = format.bytes_per_frame();
    // Never more than a u32 can say; segments roll long before that.
    let max_data = u64::from(u32::MAX - 36) / frame * frame;
    let data_len = (len.saturating_sub(HEADER_LEN) / frame * frame).min(max_data);
    let wanted = header(format, data_len as u32);
    let current = fs.read_at(path, 0, HEADER_LEN as usize)?;
    if current != wanted {
        let mut file = fs.open_existing(path)?;
        file.write_at(0, &wanted)?;
        file.sync_data()?;
    }
    Ok(data_len / frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO_F32: WavFormat = WavFormat {
        sample_rate: 48_000,
        channels: 2,
        sample_format: SampleFormat::F32,
    };

    #[test]
    fn a_header_round_trips() {
        let head = header(&STEREO_F32, 8 * 100);
        let info = parse(&head, 44 + 800).unwrap();
        assert_eq!((info.sample_rate, info.channels, info.block_align), (48_000, 2, 8));
        assert_eq!((info.data_offset, info.frames), (44, 100));
    }

    #[test]
    fn the_file_size_wins_over_a_stale_or_missing_length() {
        // Declared more than is there (crash before the data reached the disk).
        assert_eq!(parse(&header(&STEREO_F32, 8000), 44 + 800).unwrap().frames, 100);
        // Never patched.
        assert_eq!(parse(&header(&STEREO_F32, 0), 44 + 804).unwrap().frames, 100);
        assert_eq!(parse(&header(&STEREO_F32, u32::MAX - 36), 44 + 800).unwrap().frames, 100);
    }

    #[test]
    fn chunks_before_the_data_are_skipped() {
        // ffmpeg writes a LIST chunk between `fmt ` and `data`.
        let mono = WavFormat {
            sample_rate: 16_000,
            channels: 1,
            sample_format: SampleFormat::I16,
        };
        let plain = header(&mono, 320);
        let mut bytes = plain[..36].to_vec();
        bytes.extend_from_slice(b"LIST");
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(b"INFOx\0"); // odd size, padded
        bytes.extend_from_slice(&plain[36..]);
        let info = parse(&bytes, bytes.len() as u64 + 320).unwrap();
        assert_eq!((info.data_offset, info.frames, info.duration_ms()), (58, 160, 10));
    }

    #[test]
    fn garbage_is_not_a_wav() {
        assert!(parse(b"", 0).is_none());
        assert!(parse(b"RIFFxxxxWAVE", 12).is_none());
        assert!(parse(&[0u8; 64], 64).is_none());
    }
}
