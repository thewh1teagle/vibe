use super::*;

/// Writes files for the tests, field by field as the format has them.
#[derive(Default)]
pub(crate) struct Writer(pub Vec<u8>);

impl Writer {
    pub(crate) fn u32(&mut self, value: usize) {
        self.0.extend((value as u32).to_le_bytes());
    }

    pub(crate) fn string(&mut self, text: &str) {
        self.0.extend((text.len() as u16).to_le_bytes());
        self.0.extend(text.as_bytes());
    }

    fn align(&mut self) {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
    }

    fn head(&mut self, name: &str, kind: u8, dims: &[usize]) {
        self.string(name);
        self.0.extend([kind, dims.len() as u8]);
        dims.iter().for_each(|&dim| self.u32(dim));
    }

    pub(crate) fn floats(&mut self, name: &str, dims: &[usize], values: &[f32]) {
        self.head(name, 0, dims);
        self.align();
        values.iter().for_each(|value| self.0.extend(value.to_le_bytes()));
    }

    /// `codes` already padded; `scales` as raw bytes.
    #[allow(clippy::too_many_arguments)]
    fn integers(&mut self, name: &str, dims: &[usize], bits: u8, group: usize, half: bool, codes: &[i8], scales: &[u8]) {
        self.head(name, 1, dims);
        self.0.push(bits);
        self.u32(group);
        self.0.push(half as u8);
        self.align();
        if bits == 4 {
            let nibble = |code: i8| (code + 8) as u8;
            self.0.extend(
                codes
                    .chunks(2)
                    .map(|pair| nibble(pair[0]) | pair.get(1).map_or(0, |&high| nibble(high) << 4)),
            );
        } else {
            self.0.extend(codes.iter().map(|&code| code as u8));
        }
        self.align();
        self.0.extend(scales);
    }
}

fn file(tensors: usize, write: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut writer = Writer(b"TZF3".to_vec());
    writer.u32(1);
    writer.string("vocab");
    writer.0.extend(3i32.to_le_bytes());
    writer.u32(1);
    writer.string("lang.0");
    writer.string("en");
    writer.u32(tensors);
    write(&mut writer);
    writer.u32(2);
    writer.string("<blk>");
    writer.string("▁hi");
    writer.0
}

fn read(bytes: &[u8]) -> Result<Tzf> {
    Tzf::read(bytes, false)
}

const HALVES: [u16; 4] = [0x3c00, 0x2e66, 0x0001, 0x8400];

fn halves(count: usize) -> Vec<u8> {
    (0..count).flat_map(|index| HALVES[index % 4].to_le_bytes()).collect()
}

fn codes(count: usize) -> Vec<i8> {
    (0..count).map(|index| (index * 7 % 16) as i8 - 8).collect()
}

#[test]
fn halves_convert_exactly() {
    for (half, value) in [
        (0x3c00, 1.0),
        (0xc000, -2.0),
        (0x7bff, 65504.0),
        (0x0001, 5.960_464_5e-8),
        (0x0400, 6.103_515_6e-5),
        (0x0000, 0.0),
    ] {
        assert_eq!(half_to_f32(half), value, "{half:#06x}");
    }
}

#[test]
fn int4_matrices_become_q4_0_without_loss() {
    let codes = codes(2 * 128);
    let bytes = file(1, |w| w.integers("m", &[2, 128], 4, 64, true, &codes, &halves(4)));
    let tensor = read(&bytes).unwrap().tensors.remove("m").unwrap();
    assert!(matches!(&tensor.data, Data::Q4(blocks) if blocks.len() == 8));
    let expected = codes
        .iter()
        .enumerate()
        .map(|(index, &code)| code as f32 * half_to_f32(HALVES[index / 64]));
    assert!(tensor.clone().into_f32().into_iter().eq(expected.clone()));

    // And GGML reads the same numbers out of the blocks.
    let Data::Q4(blocks) = &tensor.data else { unreachable!() };
    let mut values = vec![0.0f32; codes.len()];
    unsafe {
        let to_float = (*crate::sys::ggml_get_type_traits(crate::sys::ggml_type_GGML_TYPE_Q4_0))
            .to_float
            .unwrap();
        to_float(blocks.as_ptr().cast(), values.as_mut_ptr(), values.len() as i64);
    }
    assert!(values.into_iter().eq(expected));
}

#[test]
fn padded_rows_and_kernels_become_floats_without_the_padding() {
    let codes = codes(2 * 64);
    let bytes = file(2, |w| {
        w.integers("narrow", &[2, 48], 4, 64, true, &codes, &halves(2));
        w.integers("kernel", &[2, 1, 32], 4, 64, true, &codes, &halves(2));
    });
    let model = read(&bytes).unwrap();
    for (name, width) in [("narrow", 48), ("kernel", 32)] {
        let Data::F32(values) = &model.tensors[name].data else {
            panic!("{name}")
        };
        assert_eq!(values.len(), 2 * width);
        for (index, &value) in values.iter().enumerate() {
            let (row, column) = (index / width, index % width);
            assert_eq!(
                value,
                codes[row * 64 + column] as f32 * half_to_f32(HALVES[row]),
                "{name} {index}"
            );
        }
    }
}

#[test]
fn int8_rows_keep_their_codes_and_scales() {
    let codes = [1i8, -2, 127, -128, 0, 5];
    let scales = [0.5f32, 0.1].iter().flat_map(|scale| scale.to_le_bytes()).collect::<Vec<_>>();
    let bytes = file(1, |w| w.integers("m", &[2, 3], 8, 3, false, &codes, &scales));
    let tensor = read(&bytes).unwrap().tensors.remove("m").unwrap();
    assert!(matches!(&tensor.data, Data::I8 { codes: kept, .. } if kept == &codes));
    assert_eq!(tensor.into_f32(), [0.5, -1.0, 63.5, -128.0 * 0.1, 0.0, 0.5]);
}

#[test]
fn reads_settings_texts_and_pieces_gzipped_or_not() {
    let bytes = file(1, |w| w.floats("scalar", &[], &[2.5]));
    let directory = std::env::temp_dir();
    let path = directory.join(format!("vibe-tzf-{}.tzf.gz", std::process::id()));
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut encoder, &bytes).unwrap();
    let mut zipped = encoder.finish().unwrap();
    std::fs::write(&path, &zipped).unwrap();
    let model = Tzf::open(&path, false).unwrap();
    assert!(is_tzf(&path));
    assert_eq!(model.settings["vocab"], 3);
    assert_eq!(model.texts["lang.0"], "en");
    assert_eq!(model.pieces, ["<blk>", "▁hi"]);
    assert_eq!(model.tensors["scalar"].clone().into_f32(), [2.5]);
    let header = Tzf::open(&path, true).unwrap();
    assert!(header.tensors.is_empty() && header.texts["lang.0"] == "en");

    // A damaged checksum is an error, not a model.
    let end = zipped.len() - 6;
    zipped[end] ^= 1;
    std::fs::write(&path, &zipped).unwrap();
    assert!(Tzf::open(&path, false).is_err());
    std::fs::remove_file(&path).unwrap();
}

fn sample() -> Vec<u8> {
    file(3, |w| {
        w.floats("f", &[2, 2], &[1.0, 2.0, 3.0, 4.0]);
        w.integers("q", &[1, 64], 4, 64, true, &codes(64), &halves(1));
        w.integers("b", &[1, 4], 8, 4, false, &[1, 2, 3, 4], &1.0f32.to_le_bytes());
    })
}

#[test]
fn every_truncation_is_an_error() {
    let bytes = sample();
    read(&bytes).unwrap();
    for length in 0..bytes.len() {
        assert!(read(&bytes[..length]).is_err(), "{length}");
    }
    assert!(read(&[bytes.as_slice(), &[0]].concat()).is_err());
}

#[test]
fn damaged_bytes_never_panic() {
    let bytes = sample();
    for index in 0..bytes.len() {
        for value in [0, 1, 0x7f, 0x80, 0xff] {
            let mut damaged = bytes.clone();
            damaged[index] = value;
            let _ = read(&damaged).map(|model| model.tensors.into_values().map(Tensor::into_f32).count());
        }
    }
}

#[test]
fn rejects_sizes_the_file_cannot_hold() {
    let huge = |write: fn(&mut Writer)| read(&file(1, write));
    assert!(huge(|w| w.floats("f", &[u32::MAX as usize, u32::MAX as usize, u32::MAX as usize], &[])).is_err());
    assert!(huge(|w| w.floats("f", &[1 << 26], &[])).is_err());
    assert!(huge(|w| w.floats("f", &[0], &[])).is_err());
    assert!(huge(|w| w.integers("q", &[1, 1], 4, u32::MAX as usize, true, &[], &[])).is_err());
    assert!(huge(|w| w.integers("q", &[1, 1], 4, 0, true, &[], &[])).is_err());
    assert!(huge(|w| w.integers("q", &[1, 1], 3, 1, true, &[], &[])).is_err());
    assert!(huge(|w| w.floats("f", &[1], &[f32::NAN])).is_err());
    assert!(huge(|w| w.integers("q", &[1, 32], 4, 32, true, &[0; 32], &0x7c00u16.to_le_bytes())).is_err());
}
