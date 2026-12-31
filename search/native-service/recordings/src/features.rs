//! DSP for the beta's 16 kHz mono speech pipeline. Whisper uses Slaney mel
//! filters and a periodic Hann window. The speaker model uses Kaldi-style
//! mean-centered filterbank energies and Hamming windows.
use rustfft::{Fft, FftPlanner, num_complex::Complex64};
use std::{
    f64::consts::TAU,
    sync::{Arc, LazyLock},
};

struct Bank {
    window: [f32; 400],
    fft: Arc<dyn Fft<f64>>,
    weights: Vec<Vec<(usize, f32)>>,
}

impl Bank {
    fn new(whisper: bool) -> Self {
        let len = if whisper { 400 } else { 512 };
        let window = std::array::from_fn(|i| {
            if whisper {
                (0.5 - 0.5 * (TAU * i as f64 / 400.).cos()) as f32
            } else {
                (0.54 - 0.46 * (TAU * i as f64 / 399.).cos()) as f32
            }
        });
        let fft = FftPlanner::new().plan_fft_forward(len);
        let mel = |hz: f64| 1127. * (1. + hz / 700.).ln();
        let boundary = |n: usize| {
            let fraction = n as f64 / 81.;
            if whisper {
                let m = 45.245640471924965 * fraction;
                if m < 15. {
                    200. / 3. * m
                } else {
                    1000. * ((m - 15.) * 6.4_f64.ln() / 27.).exp()
                }
            } else {
                mel(20.) + fraction * (mel(8000.) - mel(20.))
            }
        };
        let weights = (0..80)
            .map(|n| {
                let (left, center, right) = (boundary(n), boundary(n + 1), boundary(n + 2));
                let scale = if whisper { 2. / (right - left) } else { 1. };
                (0..=len / 2)
                    .filter_map(|bin| {
                        let hz = bin as f64 * 16000. / len as f64;
                        let x = if whisper { hz } else { mel(hz) };
                        let w = ((x - left) / (center - left)).min((right - x) / (right - center))
                            * scale;
                        (w > 0.).then_some((bin, w as f32))
                    })
                    .collect()
            })
            .collect();
        Self {
            window,
            fft,
            weights,
        }
    }
    fn compute(&self, samples: &[f32], frames: usize, whisper: bool) -> Vec<f32> {
        let mut result = vec![0.; 80 * frames];
        let mut values = vec![Complex64::default(); self.fft.len()];
        let mut scratch = vec![Complex64::default(); self.fft.get_inplace_scratch_len()];
        let mut power = vec![0.; self.fft.len() / 2 + 1];
        for frame in 0..frames {
            values.fill(Complex64::default());
            let offset = 160 * frame;
            if whisper {
                for (j, w) in self.window.iter().enumerate() {
                    // Centered STFT with reflected left edge and trailing zero pad.
                    let i = (offset + j).abs_diff(200);
                    let padded = samples.len() + 160;
                    let i = if i >= padded {
                        (padded * 2 - 2).saturating_sub(i)
                    } else {
                        i
                    };
                    values[j].re = f64::from(samples.get(i).copied().unwrap_or_default() * w);
                }
            } else {
                let input = &samples[offset..offset + 400];
                let mean = input.iter().sum::<f32>() / 400.;
                let mut prev = input[0] - mean;
                for (j, &x) in input.iter().enumerate() {
                    let x = x - mean;
                    values[j].re = f64::from((x - 0.97 * prev) * 32768. * self.window[j]);
                    prev = x;
                }
            }
            self.fft.process_with_scratch(&mut values, &mut scratch);
            for (x, c) in power.iter_mut().zip(&values) {
                *x = (c.re as f32).hypot(c.im as f32).powi(2);
            }
            for (channel, weights) in self.weights.iter().enumerate() {
                let energy = weights
                    .iter()
                    .fold(0f32, |sum, &(i, w)| power[i].mul_add(w, sum));
                if whisper {
                    result[channel * frames + frame] = energy.max(1e-10).log10();
                } else {
                    result[frame * 80 + channel] = energy.max(f32::EPSILON).ln();
                }
            }
        }
        result
    }
}

pub fn whisper(samples: &[f32]) -> Vec<f32> {
    static BANK: LazyLock<Bank> = LazyLock::new(|| Bank::new(true));
    let mut spec = BANK.compute(samples, samples.len() / 160 + 1, true);
    let min = spec.iter().copied().fold(f32::NEG_INFINITY, f32::max) - 8.;
    for x in &mut spec {
        *x = (x.max(min) + 4.) / 4.;
    }
    spec
}

pub fn speaker(samples: &[f32]) -> Vec<f32> {
    static BANK: LazyLock<Bank> = LazyLock::new(|| Bank::new(false));
    let frames = (samples.len() - 400) / 160 + 1;
    let mut spec = BANK.compute(samples, frames, false);
    for i in 0..80 {
        let mean = spec[i..].iter().step_by(80).sum::<f32>() / frames as f32;
        for x in spec[i..].iter_mut().step_by(80) {
            *x -= mean;
        }
    }
    spec
}

#[cfg(test)]
mod tests {
    #[test]
    fn frontends_match_model_shapes() {
        let x = vec![0.; 16000];
        let y = super::whisper(&x);
        assert_eq!(y.len(), 80 * 101);
        assert!(y.iter().all(|&v| (v + 1.5).abs() < 1e-5));
        assert_eq!(super::speaker(&x).len(), 80 * 98);
    }
}
