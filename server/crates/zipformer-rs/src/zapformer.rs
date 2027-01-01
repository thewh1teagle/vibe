//! Zapformer, the encoder of most TinyASR models: every stack works on groups of
//! frames and adds its result to the full-rate sequence; its layers average over
//! the past besides attending and convolving.
//!
//! Rewritten for this crate after TinyASR, https://github.com/dkaraush/tinyasr
//! (Apache-2.0, see `LICENSE-TINYASR`). Full context only, like [`crate::encoder`].

use std::collections::HashMap;

use crate::encoder::Stack;
use crate::layer::{attend, attention_weights, LayerShape};
use crate::ops::{channels, conv_1d_depthwise, pad_frames, Builder, Tensor};
use crate::{sys, Error, Result};

const FREQUENCIES: usize = 64;
/// Width of the relative position encoding: a cosine and a sine per frequency.
pub(crate) const POS_DIM: usize = 2 * FREQUENCIES;
/// What the convolution module multiplies its input by, and a layer its change.
const CONV_GAIN: f32 = 3.0;
const LAYER_GAIN: f32 = 0.25;
const LIMIT: f32 = 5.0;

/// What a stack's layers share, all of it given by the number of frames.
#[derive(Clone, Copy)]
struct Clock {
    /// `[POS_DIM, 2 * frames - 1]`
    positions: Tensor,
    /// `[frames]`: 1, 2, 3, ..
    counts: Tensor,
    /// `[frames]`: 1, 1/2, 1/3, ..
    shares: Tensor,
}

impl Clock {
    unsafe fn new(b: &mut Builder, frames: i64) -> Self {
        let counts = (1..=frames).map(|count| count as f32).collect::<Vec<_>>();
        let shares = counts.iter().map(|count| 1.0 / count).collect();
        Self {
            positions: b.input(&[POS_DIM as i64, 2 * frames - 1], positional_encoding(frames as usize)),
            counts: b.input(&[frames], counts),
            shares: b.input(&[frames], shares),
        }
    }
}

/// `x` is `[dim, time]` behind the front end. Returns what every stack left of
/// the sequence, and the encoder's output.
pub(crate) unsafe fn encode(b: &mut Builder, x: Tensor, stacks: &[Stack], group: i64) -> Result<(Vec<Tensor>, Tensor)> {
    let ctx = b.ctx;
    let (width, time) = ((*x).ne[0], (*x).ne[1]);
    let coarsest = stacks.iter().map(|stack| stack.downsample).max().unwrap_or(1);
    let mut x = pad_frames(ctx, x, coarsest);
    let padded = (*x).ne[1];

    let mut clocks: HashMap<i64, Clock> = HashMap::new();
    let mut outputs = Vec::with_capacity(stacks.len());
    for (index, stack) in stacks.iter().enumerate() {
        let name = format!("enc.{index}");
        let frames = padded / stack.downsample;
        let clock = *clocks.entry(frames).or_insert_with(|| Clock::new(b, frames));

        let grouped = sys::ggml_reshape_2d(ctx, x, width * stack.downsample, frames);
        let projected = sys::ggml_mul_mat(ctx, b.weight(&format!("{name}.proj.weight"))?, grouped);
        let shares = b.host(&format!("{name}.residual_scales"))?;
        let mut sum = sys::ggml_scale(ctx, projected, shares[0]);
        let mut y = sys::ggml_scale(ctx, projected, b.scalar(&format!("{name}.input_scale"))?);
        for (layer_index, share) in shares[1..].iter().enumerate() {
            y = layer(b, &format!("{name}.{layer_index}"), y, clock, &stack.shape)?;
            sum = sys::ggml_add(ctx, sum, sys::ggml_scale(ctx, y, *share));
        }
        let change = sys::ggml_mul_mat(ctx, b.weight(&format!("{name}.proj_back.weight"))?, sum);
        x = sys::ggml_add(ctx, x, sys::ggml_reshape_2d(ctx, change, width, padded));
        outputs.push(x);
    }
    if outputs.is_empty() {
        return Err(Error::Ggml("encoder has no stacks"));
    }

    let frames = (time + group - 1) / group;
    let grouped = sys::ggml_reshape_2d(ctx, x, width * group, padded / group);
    let kept = sys::ggml_view_2d(ctx, grouped, width * group, frames, (*grouped).nb[1], 0);
    Ok((outputs, rms_norm(b, "enc.out_norm", kept)?))
}

unsafe fn layer(b: &Builder, name: &str, original: Tensor, clock: Clock, shape: &LayerShape) -> Result<Tensor> {
    let ctx = b.ctx;
    let mut x = sys::ggml_add(ctx, original, feed_forward(b, &format!("{name}.feed_forward1"), original)?);
    let normed = rms_norm(b, &format!("{name}.self_attn.in_norm"), original)?;
    let scale = (shape.query_dim as f32).sqrt().recip();
    let attn = attention_weights(b, &format!("{name}.self_attn_weights"), normed, clock.positions, shape, scale)?;
    x = sys::ggml_add(
        ctx,
        x,
        self_attention(b, &format!("{name}.self_attn"), x, attn, clock, shape)?,
    );
    if shape.kernel > 0 {
        x = sys::ggml_add(ctx, x, conv_module(b, &format!("{name}.conv_module"), x, clock, shape)?);
        x = sys::ggml_add(ctx, x, feed_forward(b, &format!("{name}.feed_forward2"), x)?);
    }
    let change = sys::ggml_scale(ctx, sys::ggml_sub(ctx, x, original), LAYER_GAIN);
    let x = causal_norm(b, &format!("{name}.norm"), sys::ggml_add(ctx, original, change), clock)?;
    Ok(sys::ggml_clamp(ctx, x, -LIMIT, LIMIT))
}

unsafe fn feed_forward(b: &Builder, name: &str, x: Tensor) -> Result<Tensor> {
    let hidden = sys::ggml_silu(b.ctx, b.linear(&format!("{name}.in_proj"), x)?);
    b.linear(&format!("{name}.out_proj"), hidden)
}

/// The mean of each row's past, itself included, times that row's weight. `x` has time first.
unsafe fn weighted_past(b: &Builder, name: &str, x: Tensor, clock: Clock) -> Result<Tensor> {
    let ctx = b.ctx;
    let weights = b.weight(&format!("{name}.weighted_mean.weights"))?;
    let weights = sys::ggml_reshape_3d(ctx, weights, 1, (*x).ne[1], (*x).ne[2]);
    Ok(sys::ggml_mul(
        ctx,
        sys::ggml_mul(ctx, sys::ggml_cumsum(ctx, x), clock.shares),
        weights,
    ))
}

/// `out_proj((attn @ u + past(u)) * sigmoid(h))`, `u = v * sigmoid(g)` with `(v, g, h)` the thirds of `in_proj(x)`.
unsafe fn self_attention(b: &Builder, name: &str, x: Tensor, attn: Tensor, clock: Clock, shape: &LayerShape) -> Result<Tensor> {
    let ctx = b.ctx;
    let width = shape.heads * shape.value_dim;
    let projected = b.linear(&format!("{name}.in_proj"), x)?;
    let gate = |index: i64| sys::ggml_sigmoid(ctx, channels(ctx, projected, index * width, width));
    let values = sys::ggml_mul(ctx, channels(ctx, projected, 0, width), gate(1));
    let (values, mixed) = attend(ctx, values, attn, shape);
    let past = weighted_past(b, name, values, clock)?;
    let past = sys::ggml_cont(ctx, sys::ggml_permute(ctx, past, 2, 0, 1, 3));
    let past = sys::ggml_reshape_2d(ctx, past, width, (*x).ne[1]);
    let out = sys::ggml_mul(ctx, sys::ggml_add(ctx, mixed, past), gate(2));
    b.linear(&format!("{name}.out_proj"), out)
}

/// `out_proj(SiLU((causal depthwise(a) + past(a)) * sigmoid(g)))` with `(a, g)` the halves of `in_proj(3 x)`.
unsafe fn conv_module(b: &Builder, name: &str, x: Tensor, clock: Clock, shape: &LayerShape) -> Result<Tensor> {
    let ctx = b.ctx;
    let (dim, time) = (shape.dim, (*x).ne[1]);
    let projected = b.linear(&format!("{name}.in_proj"), sys::ggml_scale(ctx, x, CONV_GAIN))?;
    let gate = sys::ggml_sigmoid(ctx, channels(ctx, projected, dim, dim));
    let input = sys::ggml_cont(ctx, sys::ggml_transpose(ctx, channels(ctx, projected, 0, dim)));
    let kernel = b.weight(&format!("{name}.depthwise_conv.weight"))?;
    let convolved = conv_1d_depthwise(ctx, kernel, input, shape.kernel as i32 - 1);
    let convolved = sys::ggml_cont(ctx, sys::ggml_view_2d(ctx, convolved, time, dim, (*convolved).nb[1], 0));
    let mixed = sys::ggml_add(ctx, convolved, weighted_past(b, name, input, clock)?);
    let mixed = sys::ggml_cont(ctx, sys::ggml_transpose(ctx, mixed));
    b.linear(
        &format!("{name}.out_proj"),
        sys::ggml_silu(ctx, sys::ggml_mul(ctx, mixed, gate)),
    )
}

/// `x * scale / sqrt(mean_c(x^2) + eps^2)`
unsafe fn rms_norm(b: &Builder, name: &str, x: Tensor) -> Result<Tensor> {
    let ctx = b.ctx;
    let floor = b.scalar(&format!("{name}.eps"))?.powi(2).max(1e-12);
    let power = sys::ggml_mean(ctx, sys::ggml_sqr(ctx, x));
    let power = sys::ggml_sqrt(ctx, sys::ggml_scale_bias(ctx, power, 1.0, floor));
    Ok(sys::ggml_scale(
        ctx,
        sys::ggml_div(ctx, x, power),
        b.scalar(&format!("{name}.scale"))?,
    ))
}

/// `x * (scale / rms + offset)`, the level being that of all frames so far and of
/// some imagined ones before them.
unsafe fn causal_norm(b: &Builder, name: &str, x: Tensor, clock: Clock) -> Result<Tensor> {
    let ctx = b.ctx;
    let time = (*x).ne[1];
    let value = |part: &str| b.scalar(&format!("{name}.{part}"));
    let ballast = 100.0 * value("ballast_frames")?.abs();
    let ballast_power = (ballast * value("ballast_rms")?.powi(2)).max(1e-12);
    let power = sys::ggml_reshape_1d(ctx, sys::ggml_mean(ctx, sys::ggml_sqr(ctx, x)), time);
    let total = sys::ggml_scale_bias(ctx, sys::ggml_cumsum(ctx, power), 1.0, ballast_power);
    let frames = sys::ggml_scale_bias(ctx, clock.counts, 1.0, ballast);
    let gain = sys::ggml_sqrt(ctx, sys::ggml_div(ctx, frames, total));
    let gain = sys::ggml_scale_bias(ctx, gain, value("scale")?, value("offset")?);
    Ok(sys::ggml_mul(ctx, x, sys::ggml_reshape_2d(ctx, gain, 1, time)))
}

/// `[2 * time - 1][POS_DIM]`, row `r` being relative position `r - (time - 1)`:
/// the spectra of triangles around 64 frequencies, cosines first, then sines.
fn positional_encoding(time: usize) -> Vec<f32> {
    use std::f64::consts::PI;
    const LOW: f64 = 0.001;
    let (from, to) = (LOW.ln(), (1.0 + LOW).ln());
    let frequency = |index: usize| match index {
        0 => 0.0,
        _ => PI * ((from + (to - from) * index as f64 / (FREQUENCIES - 1) as f64).exp() - LOW),
    };
    let last = FREQUENCIES - 1;
    // Each triangle reaches the neighbouring frequencies; those at the ends are symmetric.
    let triangles = std::array::from_fn::<_, FREQUENCIES, _>(|index| {
        let center = frequency(index);
        let left = if index == 0 {
            frequency(1)
        } else {
            center - frequency(index - 1)
        };
        let right = if index == last { left } else { frequency(index + 1) - center };
        (center, left, right)
    });
    let mut table = vec![0.0f32; (2 * time - 1) * POS_DIM];
    table[(time - 1) * POS_DIM..][..FREQUENCIES].fill(1.0);
    for lag in 1..time {
        let position = lag as f64;
        for (index, &(center, left, right)) in triangles.iter().enumerate() {
            // `left` belongs above the centre and `right` below it: that is how the models were trained.
            let area = 0.5 * (left + right) * position * position;
            let (sin, cos) = (center * position).sin_cos();
            let (sin_below, cos_below) = ((center - right) * position).sin_cos();
            let (sin_above, cos_above) = ((center + left) * position).sin_cos();
            let real = ((cos - cos_below) / right + (cos - cos_above) / left) / area;
            let imaginary = ((sin - sin_below) / right + (sin - sin_above) / left) / area;
            for (row, sign) in [(time - 1 + lag, 1.0), (time - 1 - lag, -1.0)] {
                table[row * POS_DIM + index] = real as f32;
                table[row * POS_DIM + FREQUENCIES + index] = (sign * imaginary) as f32;
            }
        }
    }
    table
}
