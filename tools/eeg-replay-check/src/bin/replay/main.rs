mod analysis;
mod desktop;
mod source;

use eeg_dsp::{
    ads1299::{self, FrameAssembler, FRAME_BYTES, LSB_UV},
    recording::{Header, HEADER_BYTES},
};
use std::{
    env,
    error::Error,
    fs::File,
    hint::black_box,
    io::{BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
    time::Instant,
};
use tempfile::NamedTempFile;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "replay pack EXPORT_DIR SEGMENT OUTPUT.eeg [FIRST_FRAME FRAME_COUNT]\nreplay verify EXPORT_DIR INPUT.eeg [ENVELOPE.svg]";

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, dir, id, file, clip @ ..] if cmd == "pack" => {
            let source = source::load(Path::new(dir), id.parse()?)?;
            let (first, n) = match clip {
                [] => (0, source.segment.samples),
                [first, n] => (first.parse()?, n.parse()?),
                _ => return Err(USAGE.into()),
            };
            pack(&source, Path::new(file), first, n)?;
        }
        [cmd, dir, file, extra @ ..] if cmd == "verify" && extra.len() <= 1 => {
            verify(
                Path::new(dir),
                Path::new(file),
                extra.first().map(Path::new),
            )?;
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn pack(source: &source::Source, path: &Path, first_frame: u32, frames: u32) -> Result<()> {
    let mut header = Header {
        segment: source.segment,
        first_frame,
        frames,
        payload_crc32: 0,
    };
    let initial = header.encode()?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = NamedTempFile::new_in(parent)?;
    let mut crc = crc32fast::Hasher::new();
    let mut clipped = 0;
    {
        let mut output = BufWriter::new(&mut temp);
        output.write_all(&initial)?;
        for &pair in &source.uv[first_frame as usize..(first_frame + frames) as usize] {
            let (raw, rail_count) = ads1299::encode_eeg(pair)?;
            output.write_all(&raw)?;
            crc.update(&raw);
            clipped += rail_count;
        }
        output.flush()?;
    }
    header.payload_crc32 = crc.finalize();
    temp.seek(SeekFrom::Start(0))?;
    temp.write_all(&header.encode()?)?;
    temp.persist(path)?;
    println!("segment={} first={first_frame} frames={frames} total_bytes={} payload_crc32={:08x} clipped_channels={clipped}", source.segment.id, HEADER_BYTES as u64 + u64::from(frames) * FRAME_BYTES as u64, header.payload_crc32);
    Ok(())
}

/// Elapsed intervals include clock-read overhead. Percentiles use nearest rank.
fn percentiles(name: &str, ns: &mut [u64]) {
    ns.sort_unstable();
    let p = |percent: usize| ns[(ns.len() * percent).div_ceil(100) - 1];
    println!(
        "{name} n={} p50={} p95={} p99={} max={}",
        ns.len(),
        p(50),
        p(95),
        p(99),
        ns[ns.len() - 1]
    );
}

fn measure_batches(input: &mut File, frames: usize) -> Result<()> {
    let mut block = [[0u8; FRAME_BYTES]; 64];
    let width = frames.min(block.len());
    let batch = &mut block[..width];
    let mut times = Vec::with_capacity(frames / width);
    input.seek(SeekFrom::Start(HEADER_BYTES as u64))?;
    for _ in 0..frames / width {
        input.read_exact(batch.as_flattened_mut())?;
        let start = Instant::now();
        for raw in batch.iter() {
            let frame = black_box(ads1299::decode(black_box(raw))?);
            black_box(frame.eeg_uv());
        }
        times.push(start.elapsed().as_nanos() as u64);
    }
    println!(
        "host_decode_batch_width={width} omitted_tail_frames={}",
        frames % width
    );
    percentiles("host_decode_whole_batch_ns", &mut times);
    Ok(())
}

fn verify(dir: &Path, path: &Path, chart: Option<&Path>) -> Result<()> {
    let mut input = File::open(path)?;
    let mut header_bytes = [0; HEADER_BYTES];
    input.read_exact(&mut header_bytes)?;
    let header = Header::parse(&header_bytes)?;
    if input.metadata()?.len()
        != HEADER_BYTES as u64 + u64::from(header.frames) * FRAME_BYTES as u64
    {
        return Err("file length disagrees with frame count".into());
    }
    let source = source::load(dir, header.segment.id)?;
    if source.segment != header.segment {
        return Err("source segment metadata mismatch".into());
    }
    let first = header.first_frame as usize;
    let n = header.frames as usize;
    let original = &source.uv[first..first + n];
    let direct: Vec<_> = original.iter().map(|pair| pair.map(|x| x as f32)).collect();
    let mut decoded = Vec::with_capacity(n);
    let mut times = Vec::with_capacity(n);
    let mut max_quant_error = 0_f64;
    let mut sum_squared_error = 0_f64;
    let mut clipped = 0;
    let mut crc = crc32fast::Hasher::new();
    let mut assembler = FrameAssembler::default();
    let mut block = [0; 4096];
    loop {
        let count = input.read(&mut block)?;
        if count == 0 {
            break;
        }
        crc.update(&block[..count]);
        assembler.feed(&block[..count], |raw| -> Result<()> {
            let t0 = Instant::now();
            let frame = black_box(ads1299::decode(black_box(raw))?);
            let uv = black_box(frame.eeg_uv());
            times.push(t0.elapsed().as_nanos() as u64);
            let expected = original
                .get(decoded.len())
                .ok_or("unexpected extra frame")?;
            if raw[..3] != [0xC0, 0, 0] || frame.counts[2..] != [0; 6] {
                return Err("recording fixture status or inactive channel mismatch".into());
            }
            for (&input_uv, &code) in expected.iter().zip(&frame.counts) {
                let (expected_code, at_rail) = ads1299::quantize(input_uv)?;
                if code != expected_code {
                    return Err(format!("ADC code mismatch at frame {}", decoded.len()).into());
                }
                if at_rail {
                    clipped += 1;
                } else {
                    let diff = f64::from(code) * LSB_UV - input_uv;
                    max_quant_error = max_quant_error.max(diff.abs());
                    sum_squared_error += diff * diff;
                }
            }
            decoded.push(uv);
            Ok(())
        })?;
    }
    assembler.finish()?;
    if decoded.len() != n || crc.finalize() != header.payload_crc32 {
        return Err("payload count or CRC32 mismatch".into());
    }
    if max_quant_error > LSB_UV / 2.0 {
        return Err("non-clipped input exceeds half an LSB".into());
    }
    println!("verified segment={} first={first} frames={n} nominal_seconds={:.3} LSB_uv={LSB_UV:.9} clipped_channels={clipped}", source.segment.id, n as f64 / 500.0);
    let compared = n * 2 - clipped;
    if compared > 0 {
        println!(
            "nonclipped_input_uv max_abs={max_quant_error:.9} rms={:.9}",
            (sum_squared_error / compared as f64).sqrt()
        );
    }
    percentiles("host_frame_decode_ns", &mut times);
    let mut clock_costs: Vec<_> = (0..10_000)
        .map(|_| {
            let t = black_box(Instant::now());
            t.elapsed().as_nanos() as u64
        })
        .collect();
    percentiles("host_clock_control_ns", &mut clock_costs);
    measure_batches(&mut input, n)?;
    let reference = desktop::is_reference_recording(&header);
    if reference {
        desktop::check(&header, &direct, &decoded)?;
    } else {
        println!("reference_fingerprints=not_applicable (requires the full reference segment 9)");
    }
    analysis::compare(&direct, &decoded, reference, chart)?;
    Ok(())
}
