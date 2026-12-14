//! Fp1 display spectrum. Independent of the desktop Sigma decimator.
//! Symmetric 101-tap Kaiser (beta=5) low-pass, then 100 Hz symmetric Hann
//! periodograms. The displayed Welch estimate averages the last two complete
//! windows (2 s each, 1 s hop); the first estimate uses one window.
use alloc::vec::Vec;
use core::f64::consts::PI;

pub const N: usize = 200;
pub type Bands = [f32; 5];
// Inclusive 0.5 Hz bins, matching sidecar's integration at shared boundaries.
const BINS: [(usize, usize); 5] = [(1, 8), (8, 16), (16, 26), (22, 32), (26, 60)];

fn i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..20 {
        term *= (x / (2 * k) as f64) * (x / (2 * k) as f64);
        sum += term;
    }
    sum
}

pub struct Spectrum {
    fir: [f32; 101],
    hann: [f32; N],
    goertzel: [f32; 61],
    scale: f32,
}
impl Spectrum {
    pub fn new() -> Self {
        let mut fir = [0.0; 101];
        let mut sum = 0.0;
        for (i, h) in fir.iter_mut().enumerate() {
            let x = i as f64 - 50.0;
            let sinc = if x == 0.0 {
                0.2
            } else {
                libm::sin(0.2 * PI * x) / (PI * x)
            };
            *h = (sinc * i0(5.0 * libm::sqrt(1.0 - (x / 50.0) * (x / 50.0))) / i0(5.0)) as f32;
            sum += *h;
        }
        for h in &mut fir {
            *h /= sum;
        }
        let hann = core::array::from_fn(|i| {
            (0.5 - 0.5 * libm::cos(2.0 * PI * i as f64 / (N - 1) as f64)) as f32
        });
        let cg_sum: f32 = hann.iter().sum();
        let goertzel =
            core::array::from_fn(|k| (2.0 * libm::cos(2.0 * PI * k as f64 / N as f64)) as f32);
        Self {
            fir,
            hann,
            goertzel,
            scale: 4.0 / (cg_sum * cg_sum * 2.0 * 1.5),
        }
    }

    pub fn decimate(&self, raw: &[[f32; 2]]) -> Vec<f32> {
        (0..raw.len() / 5)
            .map(|i| {
                let center = i * 5;
                let lo = center.saturating_sub(50);
                let hi = (center + 51).min(raw.len());
                self.fir[(lo + 50 - center)..]
                    .iter()
                    .zip(&raw[lo..hi])
                    .map(|(h, x)| h * x[0])
                    .sum()
            })
            .collect()
    }

    pub fn periodogram(&self, x: &[f32]) -> Bands {
        debug_assert_eq!(x.len(), N);
        let mean = x.iter().sum::<f32>() / N as f32;
        let window: [f32; N] = core::array::from_fn(|i| (x[i] - mean) * self.hann[i]);
        let mut ps = [0.0; 61];
        for (p, &a) in ps[1..].iter_mut().zip(&self.goertzel[1..]) {
            let (mut prev, mut prev2) = (0.0, 0.0);
            for &v in &window {
                let y = v + a * prev - prev2;
                prev2 = prev;
                prev = y;
            }
            *p = (prev * prev + prev2 * prev2 - a * prev * prev2).max(0.0) * self.scale;
        }
        BINS.map(|(lo, hi)| ps[lo..=hi].iter().sum())
    }
}
