//! Log-mel frontend of `NemotronAsrStreamingFeatureExtractor`, offline (`center=True`) form.
//!
//! Pre-emphasis, a zero-padded centered STFT with a symmetric Hann window,
//! power spectrum, Slaney mel filterbank, `ln(x + 2^-24)`. No normalization.
//! Frames past `floor(len / hop)` are invalid and zeroed, as the HF extractor does.

use std::f64::consts::PI;
use std::ops::Range;
use std::sync::Arc;

use rayon::prelude::*;
use rustfft::num_complex::Complex64;
use rustfft::{Fft, FftPlanner};

const LOG_ZERO_GUARD: f64 = 5.960_464_477_539_063e-8; // 2^-24

#[derive(Debug, Clone)]
pub struct MelConfig {
    pub sample_rate: usize,
    pub num_mels: usize,
    pub n_fft: usize,
    pub win_length: usize,
    pub hop_length: usize,
    pub preemphasis: f32,
}

pub struct MelFrontend {
    config: MelConfig,
    window: Vec<f64>,
    filterbank: Vec<f32>,
    fft: Arc<dyn Fft<f64>>,
}

impl MelFrontend {
    pub fn new(config: MelConfig) -> Self {
        let window = hann_symmetric_padded(config.win_length, config.n_fft);
        let filterbank = slaney_filterbank(&config);
        let fft = FftPlanner::<f64>::new().plan_fft_forward(config.n_fft);
        Self {
            config,
            window,
            filterbank,
            fft,
        }
    }

    /// Frames `samples` of audio make; the last is padding.
    pub fn num_frames(&self, samples: usize) -> usize {
        self.num_valid(samples) + 1
    }

    /// Frames before this index are real audio; the rest are zeroed padding.
    pub fn num_valid(&self, samples: usize) -> usize {
        samples / self.config.hop_length
    }

    /// Time-major `[frames, num_mels]` log-mel features of these frames of `pcm`. A block at a
    /// time, so a long recording never has all of its features in memory at once.
    pub fn compute(&self, pcm: &[f32], frames: Range<usize>) -> Vec<f32> {
        let cfg = &self.config;
        let pad = cfg.n_fft / 2;
        // The pre-emphasized signal, with `pad` zeros on both sides.
        let emphasized = |at: usize| match at.checked_sub(pad) {
            Some(0) => pcm.first().map_or(0.0, |&first| first as f64),
            Some(i) if i < pcm.len() => pcm[i] as f64 - cfg.preemphasis as f64 * pcm[i - 1] as f64,
            _ => 0.0,
        };

        let num_freq = cfg.n_fft / 2 + 1;
        let num_mels = cfg.num_mels;
        let valid = self.num_valid(pcm.len()).saturating_sub(frames.start);
        let mut data = vec![0.0f32; frames.len() * num_mels];
        data.par_chunks_mut(num_mels).enumerate().take(valid).for_each_init(
            || (vec![Complex64::default(); cfg.n_fft], vec![0.0f64; num_freq]),
            |(frame, power), (t, out)| {
                let start = (frames.start + t) * cfg.hop_length;
                for (k, value) in frame.iter_mut().enumerate() {
                    *value = Complex64::new(emphasized(start + k) * self.window[k], 0.0);
                }
                self.fft.process(frame);
                for k in 0..num_freq {
                    power[k] = frame[k].norm_sqr();
                }
                for (m, value) in out.iter_mut().enumerate() {
                    let row = &self.filterbank[m * num_freq..(m + 1) * num_freq];
                    let sum = row.iter().zip(power.iter()).map(|(&w, &p)| w as f64 * p).sum::<f64>();
                    *value = (sum + LOG_ZERO_GUARD).ln() as f32;
                }
            },
        );
        data
    }
}

/// `torch.hann_window(win_length, periodic=False)` centered in an `n_fft` frame, as `torch.stft` pads it.
fn hann_symmetric_padded(win_length: usize, n_fft: usize) -> Vec<f64> {
    let mut window = vec![0.0; n_fft];
    let offset = (n_fft - win_length) / 2;
    for k in 0..win_length {
        window[offset + k] = 0.5 - 0.5 * (2.0 * PI * k as f64 / (win_length - 1) as f64).cos();
    }
    window
}

fn hz_to_mel(hz: f64) -> f64 {
    const FSP: f64 = 200.0 / 3.0;
    if hz < 1000.0 {
        hz / FSP
    } else {
        1000.0 / FSP + (hz / 1000.0).ln() / (6.4f64.ln() / 27.0)
    }
}

fn mel_to_hz(mel: f64) -> f64 {
    const FSP: f64 = 200.0 / 3.0;
    let min_log_mel = 1000.0 / FSP;
    if mel < min_log_mel {
        mel * FSP
    } else {
        1000.0 * ((6.4f64.ln() / 27.0) * (mel - min_log_mel)).exp()
    }
}

/// `librosa.filters.mel(norm="slaney")` over `[0, sr / 2]`, row-major `[num_mels, n_fft / 2 + 1]`.
fn slaney_filterbank(cfg: &MelConfig) -> Vec<f32> {
    let num_freq = cfg.n_fft / 2 + 1;
    let mel_max = hz_to_mel(cfg.sample_rate as f64 / 2.0);
    let bounds = (0..cfg.num_mels + 2)
        .map(|m| mel_to_hz(mel_max * m as f64 / (cfg.num_mels + 1) as f64))
        .collect::<Vec<_>>();
    let mut result = vec![0.0; cfg.num_mels * num_freq];
    for m in 0..cfg.num_mels {
        let (left, center, right) = (bounds[m], bounds[m + 1], bounds[m + 2]);
        let scale = 2.0 / (right - left);
        for k in 0..num_freq {
            let hz = cfg.sample_rate as f64 * k as f64 / cfg.n_fft as f64;
            let lower = (hz - left) / (center - left);
            let upper = (right - hz) / (right - center);
            result[m * num_freq + k] = (lower.min(upper).max(0.0) * scale) as f32;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frontend() -> MelFrontend {
        MelFrontend::new(MelConfig {
            sample_rate: 16_000,
            num_mels: 128,
            n_fft: 512,
            win_length: 400,
            hop_length: 160,
            preemphasis: 0.97,
        })
    }

    #[test]
    fn geometry_matches_center_true() {
        let (frontend, pcm) = (frontend(), vec![0.0; 16_000]);
        assert_eq!((frontend.num_frames(pcm.len()), frontend.num_valid(pcm.len())), (101, 100));
        let features = frontend.compute(&pcm, 0..101);
        assert_eq!(features.len(), 101 * 128);
        assert!(features[100 * 128..].iter().all(|&x| x == 0.0));
        assert!(features.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn blocks_join_into_the_whole() {
        let frontend = frontend();
        let pcm: Vec<f32> = (0..16_123).map(|i| (i as f32 * 0.03).sin() * 0.4).collect();
        let whole = frontend.compute(&pcm, 0..frontend.num_frames(pcm.len()));
        let blocks = [0..1, 1..40, 40..41, 41..101].map(|frames| frontend.compute(&pcm, frames));
        assert!(blocks.concat() == whole);
    }
}
