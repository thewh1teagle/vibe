//! TinyASR's transducer head: a stateless decoder with an optional LSTM added
//! through a gate, a joiner whose vocabulary depends on the language, and an
//! optional head that predicts how many frames each token lasts (TDT).
//!
//! Rewritten for this crate after TinyASR, https://github.com/dkaraush/tinyasr
//! (Apache-2.0, see `LICENSE-TINYASR`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rayon::prelude::*;

use crate::tzf::{Data, Tensor};

/// Above this many products a matrix is worth spreading over threads.
const PARALLEL_PRODUCTS: usize = 1 << 22;
/// Tokens whose share of the LSTM's gates is remembered (2 MB at the published size).
const REMEMBERED_TOKENS: usize = 256;

/// `[rows][cols]`, kept as the file has it: INT8 rows are multiplied in f32, so
/// nothing is rounded and a large vocabulary stays small in memory.
pub(crate) struct Matrix {
    pub rows: usize,
    pub cols: usize,
    data: Data,
}

impl Matrix {
    /// The caller has checked that `tensor` is a matrix.
    pub(crate) fn new(tensor: Tensor) -> Self {
        let (rows, cols) = (tensor.dims[0], tensor.dims[1]);
        let data = match tensor.data {
            Data::Q4(_) => Data::F32(tensor.into_f32()),
            data => data,
        };
        Self { rows, cols, data }
    }

    /// Trades memory for speed in the matrices the search multiplies most: converting INT8
    /// on every product costs several times the product itself.
    pub(crate) fn expanded(mut self) -> Self {
        if let Data::I8 { codes, scales } = &self.data {
            let rows = codes.chunks_exact(self.cols).zip(scales);
            self.data = Data::F32(
                rows.flat_map(|(row, scale)| row.iter().map(move |&code| code as f32 * scale))
                    .collect(),
            );
        }
        self
    }

    fn dot(&self, row: usize, input: &[f32]) -> f32 {
        let range = row * self.cols..(row + 1) * self.cols;
        match &self.data {
            Data::I8 { codes, scales } => dot(&codes[range], input, |code| code as f32) * scales[row],
            Data::F32(values) => dot(&values[range], input, |value| value),
            Data::Q4(_) => unreachable!("expanded by `new`"),
        }
    }

    fn row(&self, row: usize, into: &mut [f32]) {
        let range = row * self.cols..(row + 1) * self.cols;
        match &self.data {
            Data::I8 { codes, scales } => {
                for (value, &code) in into.iter_mut().zip(&codes[range]) {
                    *value = code as f32 * scales[row];
                }
            }
            Data::F32(values) => into.copy_from_slice(&values[range]),
            Data::Q4(_) => unreachable!("expanded by `new`"),
        }
    }
}

#[inline(always)]
fn dot<T: Copy>(row: &[T], input: &[f32], value: impl Fn(T) -> f32) -> f32 {
    const LANES: usize = 32;
    let (row_chunks, row_tail) = row.as_chunks::<LANES>();
    let (input_chunks, input_tail) = input.as_chunks::<LANES>();
    let mut sums = [0.0f32; LANES];
    for (x, y) in row_chunks.iter().zip(input_chunks) {
        for lane in 0..LANES {
            sums[lane] += value(x[lane]) * y[lane];
        }
    }
    sums.iter().sum::<f32>() + row_tail.iter().zip(input_tail).map(|(&x, y)| value(x) * y).sum::<f32>()
}

pub(crate) struct Linear {
    pub weight: Matrix,
    /// Empty when the layer has none.
    pub bias: Vec<f32>,
}

impl Linear {
    fn apply(&self, input: &[f32]) -> Vec<f32> {
        self.select(input, None)
    }

    /// The outputs listed in `rows`, or all of them.
    fn select(&self, input: &[f32], rows: Option<&[u32]>) -> Vec<f32> {
        let count = rows.map_or(self.weight.rows, <[u32]>::len);
        let output = |index: usize| {
            let row = rows.map_or(index, |rows| rows[index] as usize);
            self.weight.dot(row, input) + self.bias.get(row).copied().unwrap_or(0.0)
        };
        if count * self.weight.cols >= PARALLEL_PRODUCTS {
            (0..count).into_par_iter().with_min_len(256).map(output).collect()
        } else {
            (0..count).map(output).collect()
        }
    }
}

pub(crate) struct Lstm {
    /// `[4 * hidden][dim]`, its bias the sum of both of PyTorch's.
    pub input: Linear,
    pub recurrent: Linear,
    pub projection: Linear,
    pub gate: f32,
    /// `input` applied to the embeddings of recent tokens: half of a step depends on the token
    /// alone, and a beam asks for the same few over and over.
    pub inputs: Mutex<HashMap<u32, Arc<[f32]>>>,
}

/// A branch over the first convolution's outputs of the last few steps, added through a gate.
pub(crate) struct SecondConv {
    pub kernel: usize,
    /// Depthwise, `[dim][kernel]`.
    pub weight: Vec<f32>,
    pub bias: Vec<f32>,
    /// Values, then as many gates.
    pub input: Linear,
    pub output: Linear,
    pub gate: f32,
}

pub(crate) struct Language {
    pub code: String,
    /// Added to the encoder's front end.
    pub encoder: Vec<f32>,
    /// Added to the decoder's output; empty in models without one.
    pub decoder: Vec<f32>,
    /// The pieces this language may write, blank first.
    pub pieces: Vec<u32>,
}

pub(crate) struct Hybrid {
    pub embedding: Matrix,
    /// Grouped convolution `[dim][CONV_GROUP][kernel]` over the last tokens; `kernel` is
    /// `context` unless a second convolution follows.
    pub conv: Vec<f32>,
    pub context: usize,
    pub second_conv: Option<SecondConv>,
    pub lstm: Option<Lstm>,
    pub encoder_proj: Linear,
    pub decoder_proj: Linear,
    pub output: Linear,
    /// Scores of lasting 0, 1, .. frames.
    pub duration: Option<Linear>,
    pub languages: Vec<Language>,
}

pub(crate) const CONV_GROUP: usize = 4;
pub(crate) const BLANK: u32 = 0;

/// Everything the next prediction depends on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct State {
    /// Last tokens, oldest first; `None` before the start embeds to zeros.
    context: Vec<Option<u32>>,
    hidden: Vec<f32>,
    cell: Vec<f32>,
    /// The decoder's side of the joiner.
    projected: Vec<f32>,
}

impl Hybrid {
    pub(crate) fn start(&self, language: &Language) -> State {
        let hidden = self.lstm.as_ref().map_or(0, |lstm| lstm.recurrent.weight.cols);
        let mut state = State {
            context: vec![None; self.context],
            hidden: vec![0.0; hidden],
            cell: vec![0.0; hidden],
            projected: Vec::new(),
        };
        self.advance(&mut state, BLANK, language);
        state
    }

    pub(crate) fn advance(&self, state: &mut State, token: u32, language: &Language) {
        state.context.rotate_left(1);
        if let Some(last) = state.context.last_mut() {
            *last = Some(token);
        }
        let mut output = self.convolve(&state.context);
        if let Some(lstm) = &self.lstm {
            lstm.step(&lstm.input_of(token, &self.embedding), state);
            for (value, added) in output.iter_mut().zip(lstm.projection.apply(&state.hidden)) {
                *value += lstm.gate * added;
            }
        }
        for (value, added) in output.iter_mut().zip(&language.decoder) {
            *value += added;
        }
        state.projected = self.decoder_proj.apply(&output);
    }

    fn convolve(&self, context: &[Option<u32>]) -> Vec<f32> {
        let dim = self.embedding.cols;
        let mut embedded = vec![0.0f32; self.context * dim];
        for (row, token) in embedded.chunks_exact_mut(dim).zip(context) {
            if let Some(token) = token {
                self.embedding.row(*token as usize, row);
            }
        }
        let Some(second) = &self.second_conv else {
            return self.first_conv(&embedded);
        };
        let kernel = self.context + 1 - second.kernel;
        let steps = embedded
            .windows(kernel * dim)
            .step_by(dim)
            .map(|window| self.first_conv(window));
        let mut steps = steps.collect::<Vec<_>>();
        let mixed = second.weight.chunks_exact(second.kernel).zip(&second.bias).enumerate();
        let mixed = mixed
            .map(|(channel, (taps, bias))| bias + taps.iter().zip(&steps).map(|(tap, step)| tap * step[channel]).sum::<f32>());
        let mut values = second.input.apply(&mixed.collect::<Vec<_>>());
        let gates = values.split_off(dim / 2);
        for (value, gate) in values.iter_mut().zip(gates) {
            *value *= gate * sigmoid(gate);
        }
        let mut output = steps.pop().unwrap_or_default();
        for (value, added) in output.iter_mut().zip(second.output.apply(&values)) {
            *value += second.gate * added;
        }
        output
    }

    /// `embedded` is as many rows as the kernel is long.
    fn first_conv(&self, embedded: &[f32]) -> Vec<f32> {
        let dim = self.embedding.cols;
        let kernel_size = embedded.len() / dim;
        self.conv
            .chunks_exact(CONV_GROUP * kernel_size)
            .enumerate()
            .map(|(output, kernel)| {
                let first = output / CONV_GROUP * CONV_GROUP;
                let mut sum = 0.0f32;
                for (input, taps) in kernel.chunks_exact(kernel_size).enumerate() {
                    for (time, tap) in taps.iter().enumerate() {
                        sum += tap * embedded[time * dim + first + input];
                    }
                }
                sum.max(0.0)
            })
            .collect()
    }

    /// Every encoder frame on the joiner's side, `[frames][hidden]`.
    pub(crate) fn project_encoder(&self, encoder: &[f32]) -> Vec<Vec<f32>> {
        encoder
            .par_chunks_exact(self.encoder_proj.weight.cols)
            .map(|frame| self.encoder_proj.apply(frame))
            .collect()
    }

    /// Scores of `language.pieces`, and of the durations (empty without them).
    pub(crate) fn join(&self, encoder: &[f32], state: &State, language: &Language) -> (Vec<f32>, Vec<f32>) {
        let hidden = encoder
            .iter()
            .zip(&state.projected)
            .map(|(e, d)| (e + d).tanh())
            .collect::<Vec<_>>();
        let pieces = self.output.select(&hidden, Some(&language.pieces));
        let durations = self.duration.as_ref().map(|duration| duration.apply(&hidden));
        (pieces, durations.unwrap_or_default())
    }
}

fn sigmoid(value: f32) -> f32 {
    1.0 / (1.0 + (-value).exp())
}

impl Lstm {
    fn input_of(&self, token: u32, embedding: &Matrix) -> Arc<[f32]> {
        let inputs = || self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = inputs().get(&token) {
            return known.clone();
        }
        let mut embedded = vec![0.0; embedding.cols];
        embedding.row(token as usize, &mut embedded);
        let input: Arc<[f32]> = self.input.apply(&embedded).into();
        let mut inputs = inputs();
        if inputs.len() >= REMEMBERED_TOKENS {
            inputs.clear();
        }
        inputs.insert(token, input.clone());
        input
    }

    /// One step of `torch.nn.LSTM`, whose gates are ordered input, forget, cell, output.
    fn step(&self, input: &[f32], state: &mut State) {
        let size = state.hidden.len();
        let mut gates = self.recurrent.apply(&state.hidden);
        for (gate, input) in gates.iter_mut().zip(input) {
            *gate += input;
        }
        for index in 0..size {
            let [input, forget, cell, output] = [0, 1, 2, 3].map(|gate| gates[gate * size + index]);
            state.cell[index] = sigmoid(forget) * state.cell[index] + sigmoid(input) * cell.tanh();
            state.hidden[index] = sigmoid(output) * state.cell[index].tanh();
        }
    }
}
