//! TinyASR's model container (`.tzf`, or gzipped `.tzf.gz`), read front to back.
//!
//! Weights are turned into the layout the engine computes on as they stream by,
//! so loading needs the finished model plus one raw tensor, never the whole file.
//! The files are downloads: every length is checked against a cap before it is
//! used, and buffers grow only with bytes that really arrived.
//!
//! Layout, little-endian, strings being `u16` length + UTF-8:
//! magic, `u32` n settings (string, `i32`), `u32` n texts (string, string),
//! `u32` n tensors, `u32` n vocabulary pieces. A tensor is a name, a kind byte,
//! a rank byte, `u32` dimensions, then either aligned `f32`s or: bits, `u32`
//! group, scale kind, aligned codes, aligned scales. Integer rows are padded to
//! a whole number of groups, each group having one scale.

use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::{Error, Result};

/// The largest published model unpacks to 50 MB.
const MAX_UNPACKED: u64 = 512 << 20;
const MAX_SETTINGS: usize = 4096;
const MAX_TENSORS: usize = 16_384;
const MAX_PIECES: usize = 1 << 17;
const MAX_RANK: usize = 4;
/// What a length from the file may reserve before its bytes have arrived.
const MAX_RESERVE: usize = 4 << 20;
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// GGML's `block_q4_0`: 32 weights, `(code - 8) * scale`, code `i` in the low
/// nibble of byte `i` and code `i + 16` in the high one.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Q4Block {
    scale: u16,
    codes: [u8; 16],
}

pub(crate) const Q4_BLOCK: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Data {
    F32(Vec<f32>),
    /// Whole rows of blocks; bit-exact, see [`q4_blocks`].
    Q4(Vec<Q4Block>),
    /// One scale per row.
    I8 {
        codes: Vec<i8>,
        scales: Vec<f32>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tensor {
    /// Outermost dimension first; empty for a scalar.
    pub dims: Vec<usize>,
    pub data: Data,
}

impl Tensor {
    pub(crate) fn into_f32(self) -> Vec<f32> {
        match self.data {
            Data::F32(values) => values,
            Data::Q4(blocks) => blocks.iter().flat_map(Q4Block::values).collect(),
            Data::I8 { codes, scales } => {
                let width = codes.len() / scales.len().max(1);
                codes
                    .chunks_exact(width.max(1))
                    .zip(&scales)
                    .flat_map(|(row, scale)| row.iter().map(move |&code| code as f32 * scale))
                    .collect()
            }
        }
    }
}

impl Q4Block {
    fn values(&self) -> [f32; Q4_BLOCK] {
        let scale = half_to_f32(self.scale);
        std::array::from_fn(|index| {
            let byte = self.codes[index % 16];
            let code = if index < 16 { byte & 15 } else { byte >> 4 };
            (code as i32 - 8) as f32 * scale
        })
    }
}

#[derive(Debug, Default)]
pub(crate) struct Tzf {
    pub settings: BTreeMap<String, i32>,
    pub texts: BTreeMap<String, String>,
    pub tensors: BTreeMap<String, Tensor>,
    pub pieces: Vec<String>,
}

pub(crate) fn bad(message: impl Into<String>) -> Error {
    Error::Load(format!("TinyASR model: {}", message.into()))
}

/// Whether the file starts like a `.tzf` or like a gzip stream.
pub(crate) fn is_tzf(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    std::fs::File::open(path).is_ok_and(|mut file| file.read_exact(&mut magic).is_ok())
        && (magic.starts_with(b"TZF") || magic.starts_with(&GZIP_MAGIC))
}

impl Tzf {
    pub(crate) fn open(path: &Path, header_only: bool) -> Result<Self> {
        let open = || std::fs::File::open(path).map_err(|error| bad(error.to_string()));
        let mut magic = [0u8; 2];
        open()?.read_exact(&mut magic).map_err(|_| bad("the file is empty"))?;
        let file = BufReader::with_capacity(256 << 10, open()?);
        if magic == GZIP_MAGIC {
            Self::read(
                BufReader::with_capacity(256 << 10, flate2::bufread::GzDecoder::new(file)),
                header_only,
            )
        } else {
            Self::read(file, header_only)
        }
    }

    pub(crate) fn read(source: impl Read, header_only: bool) -> Result<Self> {
        let mut reader = Reader { source, position: 0 };
        // Later numbers only mark settings an older library would have ignored.
        match &reader.array::<4>()? {
            b"TZF3" | b"TZF4" | b"TZF5" | b"TZF6" | b"TZF7" => {}
            other => return Err(bad(format!("unsupported format {:?}", String::from_utf8_lossy(other)))),
        }
        let mut model = Self::default();
        for _ in 0..reader.count(MAX_SETTINGS, "settings")? {
            let key = reader.string()?;
            let value = i32::from_le_bytes(reader.array()?);
            model.settings.insert(key, value);
        }
        for _ in 0..reader.count(MAX_SETTINGS, "texts")? {
            let key = reader.string()?;
            let value = reader.string()?;
            model.texts.insert(key, value);
        }
        if header_only {
            return Ok(model);
        }
        let mut raw = Vec::new();
        for _ in 0..reader.count(MAX_TENSORS, "tensors")? {
            let name = reader.string()?;
            let tensor = reader.tensor(&name, &mut raw)?;
            if model.tensors.insert(name.clone(), tensor).is_some() {
                return Err(bad(format!("tensor {name} appears twice")));
            }
        }
        let pieces = reader.count(MAX_PIECES, "pieces")?;
        model.pieces = (0..pieces).map(|_| reader.string()).collect::<Result<_>>()?;
        // Reaching the end is also what makes gzip check its checksum.
        match reader.source.read(&mut [0u8; 1]) {
            Ok(0) => Ok(model),
            Ok(_) => Err(bad("data after the end")),
            Err(error) => Err(bad(error.to_string())),
        }
    }
}

struct Reader<R> {
    source: R,
    position: u64,
}

impl<R: Read> Reader<R> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut bytes = [0u8; N];
        self.source.read_exact(&mut bytes).map_err(|error| bad(error.to_string()))?;
        self.position += N as u64;
        if self.position > MAX_UNPACKED {
            return Err(bad("too large"));
        }
        Ok(bytes)
    }

    fn u32(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.array()?) as usize)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn count(&mut self, limit: usize, what: &str) -> Result<usize> {
        let count = self.u32()?;
        if count > limit {
            return Err(bad(format!("{count} {what}")));
        }
        Ok(count)
    }

    /// Replaces `into` with the next `length` bytes.
    fn bytes(&mut self, length: usize, into: &mut Vec<u8>) -> Result<()> {
        let end = self.position.checked_add(length as u64).filter(|&end| end <= MAX_UNPACKED);
        let end = end.ok_or_else(|| bad("a length exceeds the size limit"))?;
        into.clear();
        into.reserve(length.min(MAX_RESERVE));
        let read = (&mut self.source).take(length as u64).read_to_end(into);
        if read.map_err(|error| bad(error.to_string()))? != length {
            return Err(bad("truncated"));
        }
        self.position = end;
        Ok(())
    }

    fn string(&mut self) -> Result<String> {
        let length = u16::from_le_bytes(self.array()?) as usize;
        let mut bytes = Vec::new();
        self.bytes(length, &mut bytes)?;
        // GGML takes names and pieces as C strings.
        if bytes.contains(&0) {
            return Err(bad("a string contains NUL"));
        }
        String::from_utf8(bytes).map_err(|_| bad("a string is not UTF-8"))
    }

    fn align(&mut self) -> Result<()> {
        while !self.position.is_multiple_of(4) {
            self.byte()?;
        }
        Ok(())
    }

    fn tensor(&mut self, name: &str, raw: &mut Vec<u8>) -> Result<Tensor> {
        let kind = self.byte()?;
        let rank = self.byte()? as usize;
        if rank > MAX_RANK {
            return Err(bad(format!("tensor {name} has {rank} dimensions")));
        }
        let dims = (0..rank).map(|_| self.u32()).collect::<Result<Vec<_>>>()?;
        let count = dims.iter().try_fold(1usize, |product, &dim| product.checked_mul(dim));
        let count = count.filter(|&count| count > 0 && count as u64 <= MAX_UNPACKED);
        let count = count.ok_or_else(|| bad(format!("tensor {name} has shape {dims:?}")))?;
        let data = match kind {
            0 => {
                self.align()?;
                self.bytes(count * 4, raw)?;
                Data::F32(floats(raw))
            }
            1 if rank > 0 => self.integers(name, &dims, count / dims[0], raw)?,
            _ => return Err(bad(format!("tensor {name} has kind {kind}"))),
        };
        if let Data::F32(values) | Data::I8 { scales: values, .. } = &data {
            if values.iter().any(|value| !value.is_finite()) {
                return Err(bad(format!("tensor {name} is not finite")));
            }
        }
        Ok(Tensor { dims, data })
    }

    fn integers(&mut self, name: &str, dims: &[usize], width: usize, raw: &mut Vec<u8>) -> Result<Data> {
        let (bits, group, half) = (self.byte()?, self.u32()?, self.byte()? == 1);
        let corrupt = || bad(format!("tensor {name} has an invalid layout"));
        if group == 0 || !matches!(bits, 4 | 8) {
            return Err(corrupt());
        }
        let rows = dims[0];
        let padded = width.div_ceil(group).checked_mul(group).ok_or_else(corrupt)?;
        let codes = rows.checked_mul(padded).ok_or_else(corrupt)?;
        self.align()?;
        self.bytes(if bits == 4 { codes.div_ceil(2) } else { codes }, raw)?;
        self.align()?;
        let mut scales = Vec::new();
        self.bytes(
            (codes / group).checked_mul(if half { 2 } else { 4 }).ok_or_else(corrupt)?,
            &mut scales,
        )?;
        if half && scales.as_chunks::<2>().0.iter().any(|s| s[1] & 0x7c == 0x7c) {
            return Err(bad(format!("tensor {name} is not finite")));
        }

        // Only matrices are multiplied quantized; kernels stay f32, as GGML wants them.
        let matrix = dims.len() == 2;
        if matrix && bits == 4 && half && width == padded && group.is_multiple_of(Q4_BLOCK) {
            return Ok(Data::Q4(q4_blocks(raw, &scales, group)));
        }
        let scales = if half {
            scales
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&s| half_to_f32(u16::from_le_bytes(s)))
                .collect()
        } else {
            floats(&scales)
        };
        if matrix && bits == 8 && width == group {
            let codes = raw.iter().map(|&code| code as i8).collect();
            return Ok(Data::I8 { codes, scales });
        }
        let code = |index: usize| match bits {
            4 => ((raw[index / 2] >> (4 * (index % 2))) & 15) as i32 - 8,
            _ => raw[index] as i8 as i32,
        };
        let value = |row: usize, column: usize| {
            let index = row * padded + column;
            code(index) as f32 * scales[index / group]
        };
        let values = (0..rows).flat_map(|row| (0..width).map(move |column| (row, column)));
        Ok(Data::F32(values.map(|(row, column)| value(row, column)).collect()))
    }
}

/// TinyASR's INT4 as GGML's Q4_0, without loss: both store `code + 8` in a
/// nibble and a half-precision scale. TinyASR packs neighbours into a byte and
/// shares a scale over `group` weights, so the nibbles are reordered within each
/// 32 and the scale bits repeated for every block of the group.
fn q4_blocks(codes: &[u8], scales: &[u8], group: usize) -> Vec<Q4Block> {
    let per_group = group / Q4_BLOCK;
    let (packed, _) = codes.as_chunks::<16>();
    packed
        .iter()
        .enumerate()
        .map(|(index, packed)| {
            let at = index / per_group * 2;
            let mut codes = [0u8; 16];
            for pair in 0..8 {
                let (low, high) = (packed[pair], packed[pair + 8]);
                codes[2 * pair] = (low & 0x0f) | (high << 4);
                codes[2 * pair + 1] = (low >> 4) | (high & 0xf0);
            }
            Q4Block {
                scale: u16::from_le_bytes([scales[at], scales[at + 1]]),
                codes,
            }
        })
        .collect()
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&bytes| f32::from_le_bytes(bytes))
        .collect()
}

fn half_to_f32(half: u16) -> f32 {
    let sign = if half & 0x8000 == 0 { 1.0 } else { -1.0 };
    let (exponent, mantissa) = ((half >> 10 & 31) as i32, (half & 1023) as f32);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1024.0 + mantissa) * 2f32.powi(exponent - 25),
    }
}

#[cfg(test)]
#[path = "tzf_tests.rs"]
pub(crate) mod tests;
