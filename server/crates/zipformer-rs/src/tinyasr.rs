//! Maps a TinyASR file onto this engine: the encoder's tensors under the names
//! [`crate::encoder`] looks up, its settings as the GGUF metadata the rest of the
//! crate reads, and the transducer head as a [`Hybrid`].
//!
//! Every shape is checked here against the settings, because GGML aborts the
//! process on a graph whose shapes disagree.

use std::collections::BTreeSet;
use std::ffi::CString;
use std::path::Path;

use crate::beam::{decode, BEAM};
use crate::encoder::{KIND, ZAPFORMER};
use crate::fbank::{NUM_BINS, SAMPLE_RATE};
use crate::hybrid::{Hybrid, Language, Linear, Lstm, Matrix, SecondConv, CONV_GROUP};
use crate::load::{Metadata, Weights};
use crate::tzf::{bad, Data, Tensor, Tzf};
use crate::{zapformer, Error, Result, Token};

const FRAME_SECONDS: f32 = 0.04;
/// Silence the models want around speech: without it before the first word or
/// after the last one they tend to drop it.
pub(crate) const LEAD_FRAMES: usize = 8;
pub(crate) const TAIL_FRAMES: usize = 20;
/// How late these models write a word after its sound (0.32 s, which TinyASR measured on FLEURS).
pub(crate) const LAG_FRAMES: usize = 8;
/// Any size, in a shape to check.
const ANY: usize = 0;
/// `<blk>`, `<sos/eos>`, `<unk>`.
const UNKNOWN: usize = 2;
const SENTENCE: usize = 1;
/// Marks the end of an utterance in the vocabulary; it is not text.
const END_OF_TURN: u32 = 12;

pub(crate) struct Head {
    hybrid: Hybrid,
}

impl Head {
    /// The language to recognize in: one of the model's codes, or a plain
    /// language it has variants of. `auto` only when there is nothing to choose.
    pub(crate) fn language(&self, wanted: &str) -> Result<&Language> {
        let languages = &self.hybrid.languages;
        let plain = |code: &str| code.replace('_', "-").to_ascii_lowercase();
        let primary = |code: &str| plain(code).split('-').next().unwrap_or_default().to_owned();
        if let ([only], "auto") = (languages.as_slice(), wanted) {
            return Ok(only);
        }
        let exact = languages.iter().find(|language| plain(&language.code) == plain(wanted));
        let wanted_primary = primary(wanted);
        exact
            .or_else(|| languages.iter().find(|language| primary(&language.code) == wanted_primary))
            .ok_or_else(|| Error::UnsupportedLanguage(wanted.to_owned()))
    }

    /// Tokens of one chunk; `encoder` is `[frames][dim]`.
    pub(crate) fn decode(&self, language: &Language, encoder: &[f32]) -> Vec<Token> {
        let mut tokens = decode(&self.hybrid, language, encoder, BEAM);
        tokens.retain(|token| token.id != END_OF_TURN);
        tokens
    }
}

struct Source(Tzf);

impl Source {
    /// The encoder is a Zipformer2 unless the file names another.
    fn is_zapformer(&self) -> Result<bool> {
        let name = self.0.texts.get("arch").map(String::as_str);
        match (name, self.0.settings.get("arch")) {
            (None, None | Some(0)) => Ok(false),
            (Some(ZAPFORMER), _) | (None, Some(1)) => Ok(true),
            (name, _) => Err(Error::UnsupportedArchitecture(
                name.unwrap_or("unknown TinyASR encoder").to_owned(),
            )),
        }
    }

    /// Zapformer files leave out the sizes their tensors show.
    fn add_sizes(&mut self) {
        let size = |name: &str, axis: usize| self.0.tensors.get(name).and_then(|tensor| tensor.dims.get(axis)).copied();
        let sizes = [
            ("vocab", Some(self.0.pieces.len())),
            ("decoder_dim", size("decoder.embedding.weight", 1)),
            ("joiner_dim", size("joiner.decoder_proj.weight", 0)),
        ];
        for (key, size) in sizes {
            if let Some(size) = size.and_then(|size| i32::try_from(size).ok()) {
                self.0.settings.entry(key.to_owned()).or_insert(size);
            }
        }
    }

    fn setting(&self, key: &str, range: std::ops::RangeInclusive<usize>) -> Result<usize> {
        let value = self.0.settings.get(key).and_then(|&value| usize::try_from(value).ok());
        value
            .filter(|value| range.contains(value))
            .ok_or_else(|| bad(format!("setting {key} is missing or out of range")))
    }

    fn take(&mut self, name: &str, shape: &[usize]) -> Result<Tensor> {
        let tensor = self
            .0
            .tensors
            .remove(name)
            .ok_or_else(|| Error::MissingTensor(name.to_owned()))?;
        let fits =
            tensor.dims.len() == shape.len() && tensor.dims.iter().zip(shape).all(|(dim, want)| *want == ANY || dim == want);
        if fits {
            Ok(tensor)
        } else {
            Err(bad(format!("tensor {name} has shape {:?}, expected {shape:?}", tensor.dims)))
        }
    }

    fn vector(&mut self, name: &str, length: usize) -> Result<Vec<f32>> {
        Ok(self.take(name, &[length])?.into_f32())
    }

    fn has(&self, name: &str) -> bool {
        self.0.tensors.contains_key(name)
    }

    fn linear(&mut self, name: &str, rows: usize, cols: usize) -> Result<Linear> {
        let weight = Matrix::new(self.take(&format!("{name}.weight"), &[rows, cols])?);
        let bias = self.vector(&format!("{name}.bias"), weight.rows)?;
        Ok(Linear { weight, bias })
    }
}

/// The encoder's tensors on their way into [`Weights`].
struct Encoder<'a> {
    source: &'a mut Source,
    tensors: Vec<(String, Tensor)>,
}

impl Encoder<'_> {
    fn copy(&mut self, from: &str, to: &str, shape: &[usize]) -> Result<Vec<usize>> {
        let tensor = self.source.take(from, shape)?;
        let dims = tensor.dims.clone();
        self.tensors.push((to.to_owned(), tensor));
        Ok(dims)
    }

    /// A weight `[rows, cols, kernel..]` with its bias; returns the rows.
    fn layer(&mut self, from: &str, to: &str, shape: &[usize]) -> Result<usize> {
        let rows = self.copy(&format!("{from}.weight"), &format!("{to}.weight"), shape)?[0];
        self.copy(&format!("{from}.bias"), &format!("{to}.bias"), &[rows])?;
        Ok(rows)
    }

    fn norm(&mut self, from: &str, to: &str, dim: usize) -> Result<()> {
        self.copy(&format!("{from}.bias"), &format!("{to}.bias"), &[dim])?;
        self.copy(&format!("{from}.log_scale"), &format!("{to}.log_scale"), &[])?;
        Ok(())
    }

    /// The front end's shape is fixed by the recipe: 80 bins end up as 19
    /// frequencies of 128 channels.
    fn front_end(&mut self, dim: usize, zapformer: bool) -> Result<()> {
        const CHANNELS: usize = 128;
        let (from, to) = ("encoder_embed", "embed");
        let (names, [first, second]) = if zapformer {
            (["conv.0", "conv.3", "conv.5"], [16, 64])
        } else {
            (["conv.0", "conv.4", "conv.7"], [8, 32])
        };
        let convolutions = [("conv.0", first, 1), ("conv.4", second, first), ("conv.7", CHANNELS, second)];
        for (name, (to_name, outputs, inputs)) in names.into_iter().zip(convolutions) {
            self.layer(
                &format!("{from}.{name}"),
                &format!("{to}.{to_name}"),
                &[outputs, inputs, 3, 3],
            )?;
        }
        let (from_next, to_next) = (format!("{from}.convnext"), format!("{to}.convnext"));
        let mut next =
            |name: &str, shape: &[usize]| self.layer(&format!("{from_next}.{name}"), &format!("{to_next}.{name}"), shape);
        next("depthwise_conv", &[CHANNELS, 1, 7, 7])?;
        let hidden = next("pointwise_conv1", &[ANY, CHANNELS, 1, 1])?;
        next("pointwise_conv2", &[CHANNELS, hidden, 1, 1])?;
        self.layer(&format!("{from}.out"), &format!("{to}.out"), &[dim, 19 * CHANNELS])?;
        if zapformer {
            return Ok(());
        }
        self.norm(&format!("{from}.out_norm"), &format!("{to}.out_norm"), dim)
    }

    /// A Zapformer stack, which reads and writes groups of `downsample` frames of `width`.
    fn zapformer_stack(&mut self, from: &str, to: &str, stack: &StackShape, width: usize) -> Result<()> {
        let &StackShape { dim, heads, kernel, .. } = stack;
        let group = width * stack.downsample;
        let proj = self.source.take(&format!("{from}.proj.weight"), &[dim, group])?.into_f32();
        // The way back multiplies by the same matrix from the other side.
        let back = (0..group)
            .flat_map(|column| proj[column..].iter().step_by(group).copied())
            .collect();
        self.matrix(format!("{to}.proj.weight"), [dim, group], proj);
        self.matrix(format!("{to}.proj_back.weight"), [group, dim], back);
        self.copy(&format!("{from}.input_scale"), &format!("{to}.input_scale"), &[1])?;
        let scales = "residual_scales";
        self.copy(&format!("{from}.{scales}"), &format!("{to}.{scales}"), &[stack.layers + 1])?;

        let (scores, value) = (heads * (2 * stack.query_dim + stack.pos_head_dim), heads * stack.value_dim);
        for layer in 0..stack.layers {
            let (from, to) = (format!("{from}.layers.{layer}"), format!("{to}.{layer}"));
            let (f, t) = (format!("{from}.self_attn"), format!("{to}.self_attn"));
            self.layer(&format!("{f}.qkp_in_proj"), &format!("{t}_weights.in_proj"), &[scores, dim])?;
            let positions = self.source.take(
                &format!("{f}.rel_pos.weight"),
                &[heads, stack.pos_head_dim, zapformer::POS_DIM],
            )?;
            self.matrix(
                format!("{t}_weights.linear_pos.weight"),
                [heads * stack.pos_head_dim, zapformer::POS_DIM],
                positions.into_f32(),
            );
            self.layer(&format!("{f}.vg_in_proj"), &format!("{t}.in_proj"), &[3 * value, dim])?;
            self.layer(&format!("{f}.out_proj"), &format!("{t}.out_proj"), &[dim, value])?;

            let mut same = vec![
                ("self_attn.weighted_mean.weights", vec![value]),
                ("self_attn.in_norm.scale", vec![1]),
                ("self_attn.in_norm.eps", vec![1]),
                ("norm.scale", vec![1]),
                ("norm.offset", vec![1]),
                ("norm.ballast_rms", vec![1]),
                ("norm.ballast_frames", vec![1]),
            ];
            let mut feed_forwards = vec!["feed_forward1"];
            if kernel > 0 {
                feed_forwards.push("feed_forward2");
                same.push(("conv_module.depthwise_conv.weight", vec![dim, 1, kernel]));
                same.push(("conv_module.weighted_mean.weights", vec![dim]));
                let (f, t) = (format!("{from}.conv_module"), format!("{to}.conv_module"));
                self.layer(&format!("{f}.in_proj"), &format!("{t}.in_proj"), &[2 * dim, dim])?;
                self.layer(&format!("{f}.out_proj"), &format!("{t}.out_proj"), &[dim, dim])?;
            }
            for (name, shape) in same {
                self.copy(&format!("{from}.{name}"), &format!("{to}.{name}"), &shape)?;
            }
            for name in feed_forwards {
                let (f, t) = (format!("{from}.{name}"), format!("{to}.{name}"));
                let inner = self.layer(&format!("{f}.in_proj"), &format!("{t}.in_proj"), &[ANY, dim])?;
                self.layer(&format!("{f}.out_proj"), &format!("{t}.out_proj"), &[dim, inner])?;
            }
        }
        Ok(())
    }

    fn matrix(&mut self, name: String, dims: [usize; 2], values: Vec<f32>) {
        let (dims, data) = (dims.to_vec(), Data::F32(values));
        self.tensors.push((name, Tensor { dims, data }));
    }

    fn encoder_layer(&mut self, from: &str, to: &str, stack: &StackShape, pos_dim: usize) -> Result<()> {
        let &StackShape { dim, heads, kernel, .. } = stack;
        let pair = |part: &str| (format!("{from}.{part}"), format!("{to}.{part}"));

        let (f, t) = pair("self_attn_weights");
        let scores = heads * (2 * stack.query_dim + stack.pos_head_dim);
        self.layer(&format!("{f}.in_proj"), &format!("{t}.in_proj"), &[scores, dim])?;
        let positions = [heads * stack.pos_head_dim, pos_dim];
        self.copy(
            &format!("{f}.linear_pos.weight"),
            &format!("{t}.linear_pos.weight"),
            &positions,
        )?;

        // (module, width of in_proj, width of what out_proj reads)
        let (value, hidden) = (heads * stack.value_dim, 3 * dim / 4);
        for (part, inner, mixed) in [
            ("self_attn1", value, value),
            ("self_attn2", value, value),
            ("nonlin_attention", 3 * hidden, hidden),
            ("conv_module1", 2 * dim, dim),
            ("conv_module2", 2 * dim, dim),
            ("feed_forward1", ANY, ANY),
            ("feed_forward2", ANY, ANY),
            ("feed_forward3", ANY, ANY),
        ] {
            let (f, t) = pair(part);
            let inner = self.layer(&format!("{f}.in_proj"), &format!("{t}.in_proj"), &[inner, dim])?;
            let mixed = if mixed == ANY { inner } else { mixed };
            self.layer(&format!("{f}.out_proj"), &format!("{t}.out_proj"), &[dim, mixed])?;
        }
        for part in ["conv_module1", "conv_module2"] {
            let (f, t) = pair(&format!("{part}.depthwise_conv"));
            self.layer(
                &format!("{f}.causal_conv"),
                &format!("{t}.causal_conv"),
                &[dim, 1, kernel / 2 + 1],
            )?;
            self.layer(
                &format!("{f}.chunkwise_conv"),
                &format!("{t}.chunkwise_conv"),
                &[dim, 1, kernel],
            )?;
            self.copy(
                &format!("{f}.chunkwise_conv_scale"),
                &format!("{t}.chunkwise_conv_scale"),
                &[2, dim, kernel],
            )?;
        }
        let (f, t) = pair("norm");
        self.norm(&f, &t, dim)?;
        for part in ["bypass.bypass_scale", "bypass_mid.bypass_scale"] {
            let (f, t) = pair(part);
            self.copy(&f, &t, &[dim])?;
        }
        Ok(())
    }
}

struct StackShape {
    layers: usize,
    dim: usize,
    downsample: usize,
    heads: usize,
    query_dim: usize,
    value_dim: usize,
    pos_head_dim: usize,
    kernel: usize,
}

fn read_stacks(source: &Source) -> Result<Vec<StackShape>> {
    let zapformer = source.is_zapformer()?;
    (0..source.setting("n_stacks", 1..=16)?)
        .map(|stack| {
            let get = |key: &str, most: usize| source.setting(&format!("{key}.{stack}"), 1..=most);
            Ok(StackShape {
                layers: get("num_encoder_layers", 64)?,
                dim: get("encoder_dim", 4096)?,
                downsample: get("downsampling_factor", 64)?,
                heads: get("num_heads", 64)?,
                query_dim: get("query_head_dim", 1024)?,
                value_dim: get("value_head_dim", 1024)?,
                pos_head_dim: get("pos_head_dim", 1024)?,
                // An even kernel has no middle; Zapformer's only look back, and some stacks have none.
                kernel: if zapformer {
                    source.setting(&format!("cnn_module_kernel.{stack}"), 0..=255)?
                } else {
                    get("cnn_module_kernel", 255).and_then(|kernel| {
                        (kernel % 2 == 1)
                            .then_some(kernel)
                            .ok_or_else(|| bad("an even convolution kernel"))
                    })?
                },
            })
        })
        .collect()
}

fn language_codes(source: &Source) -> Result<Vec<String>> {
    (0..source.setting("n_langs", 1..=256)?)
        .map(|index| {
            let code = source.0.texts.get(&format!("lang.{index}")).filter(|code| !code.is_empty());
            code.cloned().ok_or_else(|| bad(format!("language {index} has no code")))
        })
        .collect()
}

fn describe(source: &Source, stacks: &[StackShape]) -> Result<Metadata> {
    let metadata = Metadata::new()?;
    let zapformer = source.is_zapformer()?;
    // Unknown while only the header of a Zapformer file is read, see `Source::add_sizes`.
    let size = |key: &str, range| match source.setting(key, range) {
        Err(_) if zapformer && !source.0.settings.contains_key(key) => Ok(0),
        size => size,
    };
    let primary = |code: &String| code.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
    let mut languages = language_codes(source)?.iter().map(primary).collect::<Vec<_>>();
    languages.dedup();
    metadata.texts(c"general.languages", &languages)?;
    metadata.text(c"stt.variant", "tinyasr")?;
    metadata.text(c"stt.zipformer.head_kind", "transducer")?;

    let list = |key, value: fn(&StackShape) -> usize| {
        metadata.numbers(key, &stacks.iter().map(|stack| value(stack) as i32).collect::<Vec<_>>());
    };
    metadata.number(c"stt.zipformer.encoder.n_stacks", stacks.len());
    list(c"stt.zipformer.encoder.n_layers", |stack| stack.layers);
    list(c"stt.zipformer.encoder.dim", |stack| stack.dim);
    list(c"stt.zipformer.encoder.downsampling_factor", |stack| stack.downsample);
    list(c"stt.zipformer.encoder.n_heads", |stack| stack.heads);
    list(c"stt.zipformer.encoder.cnn_module_kernel", |stack| stack.kernel);
    list(c"stt.zipformer.encoder.query_head_dim", |stack| stack.query_dim);
    list(c"stt.zipformer.encoder.value_head_dim", |stack| stack.value_dim);
    list(c"stt.zipformer.encoder.pos_head_dim", |stack| stack.pos_head_dim);
    metadata.number(c"stt.zipformer.encoder.pos_dim", position_dim(source)?);
    if zapformer {
        metadata.text(&CString::new(KIND).expect("no NUL"), ZAPFORMER)?;
    }
    metadata.number(c"stt.zipformer.encoder.output_dim", output_dim(source, stacks)?);
    metadata.number(c"stt.zipformer.encoder.output_downsampling_factor", output_group(source)?);
    // The silence after the speech is part of the audio, see `TAIL_FRAMES`.
    metadata.number(c"stt.zipformer.encoder.tail_pad_frames", 0);
    metadata.number(c"stt.zipformer.decoder.vocab", size("vocab", 3..=1 << 17)?);
    metadata.number(c"stt.zipformer.decoder.dim", size("decoder_dim", CONV_GROUP..=4096)?);
    metadata.number(c"stt.zipformer.decoder.context_size", source.setting("context", 1..=16)?);
    metadata.number(c"stt.zipformer.joiner.dim", size("joiner_dim", 1..=4096)?);
    metadata.number(c"stt.zipformer.search.max_symbols_per_frame", 1);
    metadata.float(c"stt.zipformer.search.frame_seconds", FRAME_SECONDS);
    metadata.text(c"stt.frontend.type", "kaldi_fbank")?;
    metadata.number(c"stt.frontend.num_mels", NUM_BINS);
    metadata.number(c"stt.frontend.sample_rate", SAMPLE_RATE);
    metadata.float(c"stt.frontend.pad_value", 1e-10f32.ln());
    metadata.text(c"tokenizer.ggml.model", "bpe")?;
    metadata.number(c"tokenizer.ggml.blank_token_id", 0);
    metadata.number(c"tokenizer.ggml.unknown_token_id", UNKNOWN);
    metadata.number(c"tokenizer.ggml.bos_token_id", SENTENCE);
    metadata.number(c"tokenizer.ggml.eos_token_id", SENTENCE);
    metadata.texts(c"tokenizer.ggml.tokens", &source.0.pieces)?;
    Ok(metadata)
}

fn position_dim(source: &Source) -> Result<usize> {
    if source.is_zapformer()? {
        Ok(zapformer::POS_DIM)
    } else {
        source.setting("pos_dim", 2..=1024)
    }
}

/// How many frames of the front end one frame of the output stands for.
fn output_group(source: &Source) -> Result<usize> {
    const GROUP: usize = 2;
    const KEY: &str = "output_downsampling_factor";
    if !source.0.settings.contains_key(KEY) {
        return Ok(GROUP);
    }
    // Anything else would change the length of a frame.
    source.setting(KEY, GROUP..=GROUP)
}

fn output_dim(source: &Source, stacks: &[StackShape]) -> Result<usize> {
    if source.is_zapformer()? {
        Ok(stacks[0].dim * output_group(source)?)
    } else {
        Ok(stacks.iter().map(|stack| stack.dim).max().unwrap_or(0))
    }
}

/// The description alone, without reading the weights.
pub(crate) fn open_metadata(path: &Path) -> Result<Weights> {
    let source = Source(Tzf::open(path, true)?);
    Weights::from_memory(describe(&source, &read_stacks(&source)?)?, Vec::new())
}

pub(crate) fn open(path: &Path) -> Result<(Weights, Head)> {
    build(Tzf::open(path, false)?)
}

fn build(file: Tzf) -> Result<(Weights, Head)> {
    let mut source = Source(file);
    let stacks = read_stacks(&source)?;
    let zapformer = source.is_zapformer()?;
    let (pos_dim, output_dim) = (position_dim(&source)?, output_dim(&source, &stacks)?);
    if zapformer {
        source.add_sizes();
        let coarsest = stacks.iter().map(|stack| stack.downsample).max().unwrap_or(1);
        let mut groups = stacks.iter().map(|stack| stack.downsample).chain([output_group(&source)?]);
        if groups.any(|group| coarsest % group != 0) {
            return Err(bad("the stacks do not group frames evenly"));
        }
    }
    if source.0.pieces.len() != source.setting("vocab", 3..=1 << 17)? {
        return Err(bad("the vocabulary has another size than the settings say"));
    }
    let metadata = describe(&source, &stacks)?;
    let mut encoder = Encoder {
        source: &mut source,
        tensors: Vec::new(),
    };
    encoder.front_end(stacks[0].dim, zapformer)?;
    for (index, stack) in stacks.iter().enumerate() {
        let base = format!("encoder.encoders.{index}");
        if zapformer {
            encoder.zapformer_stack(&base, &format!("enc.{index}"), stack, stacks[0].dim)?;
            continue;
        }
        let inner = if stack.downsample == 1 { "" } else { ".encoder" };
        for layer in 0..stack.layers {
            encoder.encoder_layer(
                &format!("{base}{inner}.layers.{layer}"),
                &format!("enc.{index}.{layer}"),
                stack,
                pos_dim,
            )?;
        }
        if stack.downsample > 1 {
            encoder.copy(
                &format!("{base}.downsample.bias"),
                &format!("enc.{index}.downsample.bias"),
                &[stack.downsample],
            )?;
            let combiner = "out_combiner.bypass_scale";
            encoder.copy(
                &format!("{base}.{combiner}"),
                &format!("enc.{index}.{combiner}"),
                &[stack.dim],
            )?;
        }
    }
    if zapformer {
        encoder.copy("encoder.out_norm.scale", "enc.out_norm.scale", &[1])?;
        encoder.copy("encoder.out_norm.eps", "enc.out_norm.eps", &[1])?;
    } else {
        encoder.copy("encoder.downsample_output.bias", "enc.downsample_output.bias", &[2])?;
    }
    let weights = Weights::from_memory(metadata, encoder.tensors)?;
    let head = Head {
        hybrid: read_hybrid(&mut source, stacks[0].dim, output_dim)?,
    };
    Ok((weights, head))
}

fn read_hybrid(source: &mut Source, front_dim: usize, encoder_dim: usize) -> Result<Hybrid> {
    let vocab = source.0.pieces.len();
    let dim = source.setting("decoder_dim", CONV_GROUP..=4096)?;
    let hidden = source.setting("joiner_dim", 1..=4096)?;
    let context = source.setting("context", 1..=16)?;
    if !dim.is_multiple_of(CONV_GROUP) {
        return Err(bad("the decoder does not split into groups"));
    }
    let second_kernel = match source.0.settings.get("dec_conv2_k") {
        None | Some(0 | 1) => 1,
        Some(_) => source.setting("dec_conv2_k", 2..=context)?,
    };
    let unbiased = |weight| Linear {
        weight: Matrix::new(weight),
        bias: Vec::new(),
    };
    let second_conv = if second_kernel > 1 {
        Some(SecondConv {
            kernel: second_kernel,
            weight: source.take("decoder.conv2_dw.weight", &[dim, 1, second_kernel])?.into_f32(),
            bias: source.vector("decoder.conv2_dw.bias", dim)?,
            input: source.linear("decoder.conv2_in", dim, dim)?,
            output: unbiased(source.take("decoder.conv2_out.weight", &[dim, dim / 2])?),
            gate: source.take("decoder.conv2_gate.g", &[1])?.into_f32()[0],
        })
    } else {
        None
    };
    let lstm = if source.has("decoder.lstm.weight_ih_l0") {
        let recurrent = Matrix::new(source.take("decoder.lstm.weight_hh_l0", &[ANY, ANY])?);
        let size = recurrent.cols;
        if recurrent.rows != 4 * size {
            return Err(bad("the LSTM is not square"));
        }
        let mut bias = source.vector("decoder.lstm.bias_ih_l0", 4 * size)?;
        for (value, added) in bias.iter_mut().zip(source.vector("decoder.lstm.bias_hh_l0", 4 * size)?) {
            *value += added;
        }
        Some(Lstm {
            input: Linear {
                weight: Matrix::new(source.take("decoder.lstm.weight_ih_l0", &[4 * size, dim])?),
                bias,
            },
            recurrent: Linear {
                weight: recurrent.expanded(),
                bias: Vec::new(),
            },
            projection: unbiased(source.take("decoder.lstm_proj.weight", &[dim, size])?),
            gate: source.take("decoder.lstm_gate_m.g", &[])?.into_f32()[0],
            inputs: Default::default(),
        })
    } else {
        None
    };
    let duration = if source.has("joiner.duration_linear.weight") {
        let duration = source.linear("joiner.duration_linear", ANY, hidden)?;
        if duration.weight.rows < 2 {
            return Err(bad("tokens have no durations to choose from"));
        }
        Some(duration)
    } else {
        None
    };
    let mut output = source.linear("joiner.output_linear", vocab, hidden)?;
    output.weight = output.weight.expanded();
    Ok(Hybrid {
        embedding: Matrix::new(source.take("decoder.embedding.weight", &[vocab, dim])?),
        conv: source
            .take("decoder.conv.weight", &[dim, CONV_GROUP, context + 1 - second_kernel])?
            .into_f32(),
        context,
        second_conv,
        lstm,
        encoder_proj: source.linear("joiner.encoder_proj", hidden, encoder_dim)?,
        decoder_proj: source.linear("joiner.decoder_proj", hidden, dim)?,
        output,
        duration,
        languages: read_languages(source, front_dim, dim)?,
    })
}

/// The vocabulary is a shared block, then one block per language, the first of
/// them open to all unless the file says otherwise. Letters a language claims
/// for itself (`own`) keep the others off the shared pieces that have them.
fn read_languages(source: &mut Source, front_dim: usize, decoder_dim: usize) -> Result<Vec<Language>> {
    let codes = language_codes(source)?;
    let shared = source.setting("shared", 0..=1 << 16)?;
    let block = source.setting("lang_size", 0..=1 << 16)?;
    let vocab = source.0.pieces.len();
    if shared + block == 0 || shared + codes.len() * block > vocab {
        return Err(bad("the languages do not fit the vocabulary"));
    }
    let first_is_common = source.0.settings.get("first_block_all").is_none_or(|&value| value != 0);
    let own = |index: usize| {
        let letters = source.0.texts.get(&format!("lang.{index}.own"));
        letters
            .map(|letters| letters.chars().collect::<BTreeSet<_>>())
            .unwrap_or_default()
    };
    let owned = (0..codes.len()).map(own).collect::<Vec<_>>();
    let pieces = (0..codes.len())
        .map(|index| {
            let foreign = owned
                .iter()
                .flatten()
                .filter(|letter| !owned[index].contains(letter))
                .collect::<BTreeSet<_>>();
            let common = if first_is_common || index == 0 {
                shared + block
            } else {
                shared
            };
            let mine = if index == 0 {
                0..0
            } else {
                shared + index * block..shared + (index + 1) * block
            };
            (0..common)
                .chain(mine)
                .filter(|&id| !source.0.pieces[id].chars().any(|letter| foreign.contains(&letter)))
                .map(|id| id as u32)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    if pieces.iter().any(|pieces| pieces.first() != Some(&0)) {
        return Err(bad("a language cannot be silent"));
    }

    let mut rows = |name: &str, width: usize| -> Result<Vec<Vec<f32>>> {
        let table = source.take(name, &[ANY, width])?.into_f32();
        if table.len() < codes.len() * width {
            return Err(bad(format!("{name} misses a language")));
        }
        Ok(table.chunks_exact(width).take(codes.len()).map(<[f32]>::to_vec).collect())
    };
    let encoder = rows("lang_embed.weight", front_dim)?;
    let decoder = match rows("lang_dec.weight", decoder_dim) {
        Err(Error::MissingTensor(_)) => vec![Vec::new(); codes.len()],
        other => other?,
    };
    let parts = codes.into_iter().zip(encoder).zip(decoder).zip(pieces);
    Ok(parts
        .map(|(((code, encoder), decoder), pieces)| Language {
            code,
            encoder,
            decoder,
            pieces,
        })
        .collect())
}

#[cfg(test)]
#[path = "tinyasr_tests.rs"]
mod tests;
