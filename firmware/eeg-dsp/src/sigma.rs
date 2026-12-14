//! BrainScanner 1.0.29 (`eegPdf.ts`), 500 SPS source profile.

pub const ALERT_UV_RMS: f64 = 19.0;
pub const DECIMATION: usize = 5;
pub const GRID_HZ: usize = 100;
pub const PAGE_FRAMES: usize = 9 * 500;
pub const CONTEXT_FRAMES: usize = 3 * 500;
/// Device-envelope candidate: complete, nonoverlapping 200 ms windows on the 100 Hz grid.
pub const ENVELOPE_SAMPLES: usize = 20;
pub const WINDOW_FRAMES: usize = DECIMATION * ENVELOPE_SAMPLES;

#[derive(Clone, Copy)]
pub enum Channel {
    Fp1,
    Fp2,
    PairMean,
}

#[derive(Clone, Copy)]
struct Section {
    b: [f64; 3],
    a: [f64; 2],
}

// BrainScanner v1.0.29, eegPdf.ts, SOS_SIGMA_100 at 100 Hz.
const SIGMA: [Section; 2] = [
    Section {
        b: [
            0.02008336556421126,
            0.04016673112842251,
            0.02008336556421126,
        ],
        a: [-1.0288602219864948, 0.782949500977218],
    },
    Section {
        b: [1.0, -2.0, 1.0],
        a: [-1.3554379512004324, 0.8191480258395678],
    },
];

impl Section {
    fn apply<'a>(self, values: impl Iterator<Item = &'a mut f32>) {
        let [mut x1, mut x2, mut y1, mut y2] = [0.0_f64; 4];
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        // JS Number state; Float32Array rounds only the inter-section samples.
        for value in values {
            let x = f64::from(*value);
            let y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            *value = y as f32;
            x2 = x1;
            x1 = x;
            y2 = y1;
            y1 = y;
        }
    }
}

pub fn filter_run(samples: &mut [f32]) {
    if samples.is_empty() {
        return;
    }
    let mean = samples.iter().map(|&x| f64::from(x)).sum::<f64>() / samples.len() as f64;
    for x in samples.iter_mut() {
        *x = (f64::from(*x) - mean) as f32;
    }
    for section in SIGMA {
        section.apply(samples.iter_mut());
    }
    for section in SIGMA {
        section.apply(samples.iter_mut().rev());
    }
}

pub fn average_five(group: &[[f32; 2]; DECIMATION]) -> [f32; 2] {
    let mut sum = [0.0_f64; 2];
    for frame in group {
        sum[0] += f64::from(frame[0]);
        sum[1] += f64::from(frame[1]);
    }
    sum.map(|v| (v / DECIMATION as f64) as f32)
}

/// Filter a continuous run with both margins present; the caller selects the central page.
pub fn sigma_500<'a>(
    frames: &[[f32; 2]],
    channel: Channel,
    work: &'a mut [f32],
) -> Result<&'a [f32], &'static str> {
    let samples = work
        .get_mut(..frames.len() / DECIMATION)
        .ok_or("Sigma workspace too small")?;
    for (group, out) in frames
        .as_chunks::<DECIMATION>()
        .0
        .iter()
        .zip(samples.iter_mut())
    {
        let [fp1, fp2] = average_five(group);
        *out = match channel {
            Channel::Fp1 => fp1,
            Channel::Fp2 => fp2,
            Channel::PairMean => ((f64::from(fp1) + f64::from(fp2)) * 0.5) as f32,
        };
    }
    filter_run(samples);
    Ok(samples)
}

pub fn rms(samples: &[f32]) -> Option<f64> {
    let mut sum = 0.0;
    let mut count = 0;
    for &x in samples {
        if x.is_finite() {
            sum += f64::from(x) * f64::from(x);
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some(libm::sqrt(sum / f64::from(count)))
    }
}

pub fn alert_from_fp1_rms(rms_uv: f64) -> bool {
    rms_uv >= ALERT_UV_RMS
}

/// A missing sample invalidates the whole device window. Desktop page stats use `rms`.
pub fn window_rms(samples: &[f32; ENVELOPE_SAMPLES]) -> Option<f64> {
    if samples.iter().all(|v| v.is_finite()) {
        rms(samples)
    } else {
        None
    }
}

/// Compute Fp1 and Fp2 envelopes for `central` within one continuous 100 Hz run.
/// The caller supplies the available margins, mutable scratch and output slots.
/// A partial window at the right edge produces no output.
pub fn envelope_page(
    run: &[[f32; 2]],
    central: core::ops::Range<usize>,
    work: &mut [f32],
    output: &mut [[f64; 2]],
) -> Result<usize, &'static str> {
    if central.start > central.end || central.end > run.len() {
        return Err("central page outside continuous run");
    }
    let scratch = work
        .get_mut(..run.len())
        .ok_or("Sigma workspace too small")?;
    let count = central.len() / ENVELOPE_SAMPLES;
    let slots = output.get_mut(..count).ok_or("envelope output too small")?;
    for ch in 0..2 {
        for (pair, value) in run.iter().zip(scratch.iter_mut()) {
            *value = pair[ch];
        }
        filter_run(scratch);
        let windows = scratch[central.clone()].as_chunks::<ENVELOPE_SAMPLES>().0;
        for (window, out) in windows.iter().zip(slots.iter_mut()) {
            out[ch] = window_rms(window).ok_or("invalid continuous RMS window")?;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_includes_equality() {
        let bits = ALERT_UV_RMS.to_bits();
        assert!(!alert_from_fp1_rms(f64::from_bits(bits - 1)));
        assert!(alert_from_fp1_rms(ALERT_UV_RMS));
        assert!(alert_from_fp1_rms(f64::from_bits(bits + 1)));
    }

    #[test]
    fn opposite_polarities_cancel_only_in_pair_mean() {
        let mut frames = [[0.0_f32; 2]; 1_000];
        for (i, frame) in frames.iter_mut().enumerate() {
            let value =
                (20.0 * libm::sin(2.0 * core::f64::consts::PI * 13.0 * i as f64 / 500.0)) as f32;
            *frame = [value, -value];
        }
        let mut work = [0.0; 200];
        assert_eq!(
            rms(sigma_500(&frames, Channel::PairMean, &mut work).unwrap()),
            Some(0.0)
        );
        let fp1 = rms(sigma_500(&frames, Channel::Fp1, &mut work).unwrap()).unwrap();
        let fp2 = rms(sigma_500(&frames, Channel::Fp2, &mut work).unwrap()).unwrap();
        assert!(fp1 > 10.0);
        assert_eq!(fp1, fp2);
    }
}
