use super::Result;
use eeg_dsp::{
    recording::Header,
    sigma::{self, Channel, DECIMATION, GRID_HZ},
};

// CRC-32/ISO-HDLC of the 900 little-endian f32 bins produced by BrainScanner
// 1.0.29 (7b88563), eegPdf.ts loadPage(), on this export before ADC simulation.
const PAGES: [(u32, u32); 5] = [
    (0, 0x8c75_401a),
    (10, 0x49a2_6110),
    (90, 0xb408_8cd6),
    (347, 0x8199_ebe0),
    (510, 0x02f8_1dd1),
];
const BINS: usize = 9 * GRID_HZ;

fn page(frames: &[[f32; 2]], start: f64, end: f64, offset_s: u32) -> Result<[f32; BINS]> {
    let t0 = start + f64::from(offset_s);
    let span = end - start;
    let index =
        |t: f64| (((t - start) / span).clamp(0.0, 1.0) * frames.len() as f64).round() as usize;
    let a = index(t0 - 3.0);
    let b = index(t0 + 9.0 + 3.0);
    let time = |i: usize| start + i as f64 / frames.len() as f64 * span;
    let run_t0 = time(a);
    let output_rate = (b - a - 1) as f64 / (time(b - 1) - run_t0) / DECIMATION as f64;
    let mut work = vec![0.0; (b - a) / DECIMATION];
    let track = sigma::sigma_500(&frames[a..b], Channel::PairMean, &mut work)?;
    let mut grid = [0.0; BINS];
    let mut counts = [0_u16; BINS];
    for (i, &sample) in track.iter().enumerate() {
        let x = (run_t0 + i as f64 / output_rate - t0) * GRID_HZ as f64;
        let bin = (x + 0.5).floor() as isize; // Math.round, including negative half ties
        if (0..BINS as isize).contains(&bin) {
            grid[bin as usize] += sample;
            counts[bin as usize] += 1;
        }
    }
    for (value, count) in grid.iter_mut().zip(counts) {
        *value = if count == 0 {
            f32::NAN
        } else {
            *value / f32::from(count)
        };
    }
    Ok(grid)
}

pub fn is_reference_recording(header: &Header) -> bool {
    let seg = header.segment;
    seg.id == 9
        && seg.start_us == 1_795_154_710_917_175
        && seg.end_us == 1_795_155_231_381_454
        && seg.samples == 260_650
        && header.frames == seg.samples
}

pub fn check(header: &Header, direct: &[[f32; 2]], decoded: &[[f32; 2]]) -> Result<()> {
    let seg = header.segment;
    // The desktop importer (waveform.rs parse_ts) truncates UTC endpoints to milliseconds.
    let start = seg.start_us.div_euclid(1_000) as f64 / 1_000.0;
    let end = seg.end_us.div_euclid(1_000) as f64 / 1_000.0;
    let mut max_error = 0_f32;
    for (offset, expected) in PAGES {
        let reference = page(direct, start, end, offset)?;
        let adc = page(decoded, start, end, offset)?;
        let mut crc = crc32fast::Hasher::new();
        for (&v, q) in reference.iter().zip(adc) {
            crc.update(&v.to_le_bytes());
            if v.is_nan() != q.is_nan() {
                return Err("desktop sample availability changed".into());
            }
            max_error = max_error.max((v - q).abs());
        }
        let actual = crc.finalize();
        if actual != expected {
            return Err(
                format!("desktop +{offset}s CRC {actual:08x}, expected {expected:08x}").into(),
            );
        }
    }
    println!(
        "desktop_oracle pages={} matched_f32_bins={} post_adc_sigma_max_abs_uv={max_error:.9}",
        PAGES.len(),
        PAGES.len() * BINS
    );
    Ok(())
}

// Independent nominal-clock reference: original TS decimator and forward/backward
// sections, applied per channel to each 9 s page and its available 3 s margins.
// Store just the two track fingerprints and the unrounded Fp1 decisions, not EEG data.
pub fn check_envelopes(direct: &[[f64; 2]], adc: &[[f64; 2]]) -> Result<()> {
    for (track, expected) in [(direct, 0xb724_2e57), (adc, 0x4373_88a2)] {
        let mut envelope = crc32fast::Hasher::new();
        let mut badges = crc32fast::Hasher::new();
        for pair in track {
            for &value in pair {
                envelope.update(&(value as f32).to_le_bytes());
            }
            badges.update(&[u8::from(sigma::alert_from_fp1_rms(pair[0]))]);
        }
        if envelope.finalize() != expected || badges.finalize() != 0x1366_7d35 {
            return Err(
                "nominal-grid envelope or fixed-threshold decisions diverge from reference".into(),
            );
        }
    }
    println!("device_window_oracle direct_crc=b7242e57 adc_crc=437388a2 fp1_badge_crc=13667d35");
    Ok(())
}
