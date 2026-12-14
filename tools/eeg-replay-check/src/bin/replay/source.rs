use super::Result;
use chrono::DateTime;
use eeg_dsp::{ads1299::SAMPLE_RATE, recording::Segment};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

pub struct Source {
    pub segment: Segment,
    pub uv: Vec<[f64; 2]>,
}

fn timestamp(s: &str) -> Result<i64> {
    Ok(DateTime::parse_from_rfc3339(s)?.timestamp_micros())
}

fn rows(path: &Path, header: &str) -> Result<impl Iterator<Item = std::io::Result<String>>> {
    let mut lines = BufReader::new(File::open(path)?).lines();
    if lines.next().transpose()?.as_deref() != Some(header) {
        return Err(format!("unexpected CSV header in {}", path.display()).into());
    }
    Ok(lines)
}

pub fn load(directory: &Path, id: u32) -> Result<Source> {
    let manifest: serde_json::Value =
        serde_json::from_reader(File::open(directory.join("manifest.json"))?)?;
    if manifest["waveform"]["sample_rate"].as_u64() != Some(SAMPLE_RATE.into()) {
        return Err("this recording profile requires a 500 SPS export".into());
    }
    let mut offset = 0_usize;
    let mut selected = None;
    for row in rows(
        &directory.join("eeg_segments.csv"),
        "night_start,index,start,end,samples,reason",
    )? {
        let row = row?;
        let mut cols = row.splitn(6, ',').skip(1);
        let row_id: u32 = cols.next().ok_or("missing segment id")?.parse()?;
        let start = cols.next().ok_or("missing start time")?;
        let end = cols.next().ok_or("missing end time")?;
        let samples: u32 = cols.next().ok_or("missing sample count")?.parse()?;
        if row_id == id {
            selected = Some(Segment {
                id,
                samples,
                start_us: timestamp(start)?,
                end_us: timestamp(end)?,
            });
            break;
        }
        offset = offset
            .checked_add(samples as usize)
            .ok_or("segment offset overflow")?;
    }
    let segment = selected.ok_or("segment id absent from export")?;
    let mut wave = rows(
        &directory.join("eeg_waveform.csv"),
        "night_start,ts,fp1_uv,fp2_uv",
    )?;
    for _ in 0..offset {
        wave.next()
            .ok_or("waveform ends before selected segment")??;
    }
    let mut uv = Vec::new();
    for i in 0..segment.samples {
        let row = wave.next().ok_or("truncated source segment")??;
        let mut cols = row.split(',').skip(1);
        let ts = cols.next().ok_or("missing waveform timestamp")?;
        if (i == 0 && timestamp(ts)? != segment.start_us)
            || (i + 1 == segment.samples && timestamp(ts)? != segment.end_us)
        {
            return Err("waveform endpoints disagree with segment table".into());
        }
        let pair: [f64; 2] = [
            cols.next().ok_or("missing Fp1")?.parse()?,
            cols.next().ok_or("missing Fp2")?.parse()?,
        ];
        if !pair.iter().all(|x| x.is_finite()) {
            return Err("non-finite waveform voltage".into());
        }
        uv.push(pair);
    }
    Ok(Source { segment, uv })
}
