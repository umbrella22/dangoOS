use super::{percentiles, Result};
use eeg_dsp::sigma::{self, CONTEXT_FRAMES, DECIMATION, PAGE_FRAMES, WINDOW_FRAMES};
use plotters::prelude::*;
use std::{path::Path, time::Instant};

fn fill_page(
    frames: &[[f32; 2]],
    start: usize,
    decimated: &mut [[f32; 2]],
    work: &mut [f32],
    windows: &mut [[f64; 2]],
) -> Result<()> {
    let end = (start + PAGE_FRAMES).min(frames.len());
    let from = start.saturating_sub(CONTEXT_FRAMES);
    let to = (end + CONTEXT_FRAMES).min(frames.len());
    let center = (start - from) / DECIMATION..(end - from) / DECIMATION;
    let groups = frames[from..to].as_chunks::<DECIMATION>().0;
    let run = &mut decimated[..groups.len()];
    for (group, pair) in groups.iter().zip(run.iter_mut()) {
        *pair = sigma::average_five(group);
    }
    let used = sigma::envelope_page(run, center, work, windows)?;
    if used != windows.len() {
        return Err("page output count mismatch".into());
    }
    Ok(())
}

pub fn compare(
    direct: &[[f32; 2]],
    decoded: &[[f32; 2]],
    check_reference: bool,
    chart: Option<&Path>,
) -> Result<()> {
    let mut work = vec![0.0; (PAGE_FRAMES + 2 * CONTEXT_FRAMES) / DECIMATION];
    let mut decimated = vec![[0.0; 2]; work.len()];
    let n = decoded.len() / WINDOW_FRAMES;
    let mut wire_env = vec![[0.0; 2]; n];
    let mut reference = vec![[0.0; 2]; n];
    let mut page_times = Vec::new();
    for start in (0..decoded.len()).step_by(PAGE_FRAMES) {
        let end = (start + PAGE_FRAMES).min(decoded.len());
        let range = start / WINDOW_FRAMES..end / WINDOW_FRAMES;
        fill_page(
            direct,
            start,
            &mut decimated,
            &mut work,
            &mut reference[range.clone()],
        )?;
        let t0 = Instant::now();
        fill_page(
            decoded,
            start,
            &mut decimated,
            &mut work,
            &mut wire_env[range],
        )?;
        page_times.push(t0.elapsed().as_nanos() as u64);
    }
    let mut max_error = [0_f64; 2];
    let mut lit = [0; 2];
    let mut changed = 0;
    for (i, (before, after)) in reference.iter().zip(&wire_env).enumerate() {
        for ch in 0..2 {
            max_error[ch] = max_error[ch].max((before[ch] - after[ch]).abs());
        }
        let a = sigma::alert_from_fp1_rms(before[0]);
        let b = sigma::alert_from_fp1_rms(after[0]);
        lit[0] += usize::from(a);
        lit[1] += usize::from(b);
        if a != b {
            changed += 1;
            println!(
                "badge_flip window_end_frame={} direct_uv={:.9} decoded_uv={:.9}",
                (i + 1) * WINDOW_FRAMES,
                before[0],
                after[0]
            );
        }
    }
    println!("nominal_grid windows={n} tail_frames={} max_rms_diff_uv=[{:.9}, {:.9}] fp1_lit_direct={} fp1_lit_decoded={} changed={changed}", decoded.len() % WINDOW_FRAMES, max_error[0], max_error[1], lit[0], lit[1]);
    percentiles("host_two_channel_sigma_page_ns", &mut page_times);
    // Feed the board collector one acquired frame at a time. Compare every
    // unrounded channel window with the independent random-access page traversal.
    let mut pages = eeg_dsp::page::Pages::new(decoded.len().try_into()?);
    let mut checked = 0;
    let mut fingerprints = eeg_dsp::page::WindowCrc::default();
    for &frame in decoded {
        pages.push(frame);
        while let Some(input) = pages.take_ready() {
            for window in input.analyse()?.windows {
                fingerprints.record(&window);
                if window.end_frame as usize != (checked + 1) * WINDOW_FRAMES
                    || wire_env.get(checked) != Some(&window.rms)
                {
                    return Err(format!("streamed page mismatch at window {checked}").into());
                }
                checked += 1;
            }
        }
    }
    if checked != wire_env.len() {
        return Err("missing streamed RMS windows".into());
    }
    let [rms, gate, bands] = fingerprints.values();
    println!("firmware_page_stream matched_unrounded_stereo_windows={checked} env_crc={rms:08x} badge_crc={gate:08x} bands_crc={bands:08x}");
    if check_reference {
        super::desktop::check_envelopes(&reference, &wire_env)?;
    }
    if let Some(path) = chart {
        plot(&wire_env, path)?;
    }
    Ok(())
}

fn plot(envelopes: &[[f64; 2]], path: &Path) -> Result<()> {
    if envelopes.is_empty() {
        return Err("plot requires at least one complete RMS window".into());
    }
    // Show +10..19 s of longer clips, or the first available page of a short clip.
    let first = if envelopes.len() >= 95 { 50 } else { 0 };
    let last = (first + 45).min(envelopes.len());
    let page = &envelopes[first..last];
    let max_uv = page
        .iter()
        .flatten()
        .copied()
        .fold(sigma::ALERT_UV_RMS, f64::max);
    let start_s = first as f64 * 0.2;
    let end_s = last as f64 * 0.2;
    let canvas = SVGBackend::new(path, (780, 320)).into_drawing_area();
    canvas.fill(&WHITE)?;
    let mut chart = ChartBuilder::on(&canvas)
        .margin(16)
        .x_label_area_size(40)
        .y_label_area_size(62)
        .caption(
            "11–16 Hz Sigma envelope | decoded ADS1299 replay",
            ("sans-serif", 21),
        )
        .build_cartesian_2d(start_s..end_s, 0.0..(max_uv / 5.0 + 1.0).floor() * 5.0)?;
    chart
        .configure_mesh()
        .x_desc("Replay time at window end (s)")
        .y_desc("RMS (µV)")
        .x_labels(10)
        .y_labels(7)
        .max_light_lines(1)
        .bold_line_style(RGBColor(218, 224, 229))
        .light_line_style(RGBColor(244, 246, 248))
        .draw()?;
    let tx = |i: usize| (i + first + 1) as f64 * 0.2;
    for (ch, color, name) in [
        (1, RGBColor(205, 103, 36), "Fp2"),
        (0, RGBColor(0, 112, 132), "Fp1"),
    ] {
        chart
            .draw_series(LineSeries::new(
                page.iter().enumerate().map(|(i, v)| (tx(i), v[ch])),
                color.stroke_width(2),
            ))?
            .label(name)
            .legend(move |(x, y)| PathElement::new([(x, y), (x + 20, y)], color.stroke_width(2)));
    }
    let threshold = sigma::ALERT_UV_RMS;
    chart
        .draw_series(LineSeries::new(
            [(start_s, threshold), (end_s, threshold)],
            RED.mix(0.65),
        ))?
        .label("Fp1 threshold 19 µV")
        .legend(|(x, y)| PathElement::new([(x, y), (x + 20, y)], RED.mix(0.65)));
    chart.draw_series(
        page.iter()
            .enumerate()
            .filter(|(_, v)| sigma::alert_from_fp1_rms(v[0]))
            .map(|(i, v)| Circle::new((tx(i), v[0]), 4, RED.filled())),
    )?;
    chart
        .configure_series_labels()
        .position(SeriesLabelPosition::UpperLeft)
        .background_style(WHITE.mix(0.88))
        .draw()?;
    canvas.present()?;
    Ok(())
}
