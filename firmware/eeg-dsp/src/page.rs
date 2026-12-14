//! Bounded pages from one continuous ADS recording. Each acquired frame is
//! decoded once. Only overlap retained between pages is analysed twice.
use crate::{
    power::Spectrum,
    sigma::{self, CONTEXT_FRAMES, DECIMATION, PAGE_FRAMES, WINDOW_FRAMES},
};
use alloc::{vec, vec::Vec};

pub use crate::power::Bands;
const CAPACITY: usize = PAGE_FRAMES + 2 * CONTEXT_FRAMES;

pub struct Pages {
    raw: Vec<[f32; 2]>,
    origin: usize,
    start: usize,
    total: usize,
}
pub struct Input {
    raw: Vec<[f32; 2]>,
    origin: usize,
    start: usize,
    end: usize,
}
#[derive(Clone, Copy, Default, Debug)]
pub struct Window {
    pub end_frame: u32,
    pub rms: [f64; 2],
    /// Updated on a complete 1 s hop. The display retains the last estimate.
    pub bands: Option<Bands>,
}
/// Whole-pass fingerprints, in window order. Power contributes only on a
/// complete 1 s hop; its five bins retain their f32 wire representation.
#[derive(Default)]
pub struct WindowCrc {
    rms: crate::PayloadCrc,
    gate: crate::PayloadCrc,
    bands: crate::PayloadCrc,
}
impl WindowCrc {
    pub fn record(&mut self, window: &Window) {
        for value in window.rms {
            self.rms.update(&(value as f32).to_le_bytes());
        }
        self.gate
            .update(&[u8::from(sigma::alert_from_fp1_rms(window.rms[0]))]);
        if let Some(bands) = window.bands {
            for band in bands {
                self.bands.update(&band.to_le_bytes());
            }
        }
    }
    pub fn values(&self) -> [u32; 3] {
        [&self.rms, &self.gate, &self.bands].map(|crc| crc.clone().finalize())
    }
}
pub struct Output {
    pub required_frames: u32,
    pub windows: Vec<Window>,
}
impl Pages {
    pub fn new(total_frames: u32) -> Self {
        Self {
            raw: Vec::with_capacity(CAPACITY.min(total_frames as usize)),
            origin: 0,
            start: 0,
            total: total_frames as usize,
        }
    }
    pub fn push(&mut self, pair: [f32; 2]) {
        self.raw.push(pair);
    }

    /// Drain all ready pages, including the shorter last page at EOF.
    pub fn take_ready(&mut self) -> Option<Input> {
        let end = self.start.saturating_add(PAGE_FRAMES).min(self.total);
        let through = end.saturating_add(CONTEXT_FRAMES).min(self.total);
        if self.start == self.total || self.raw.len() < through - self.origin {
            return None;
        }
        let next_origin = end.saturating_sub(CONTEXT_FRAMES);
        let mut next = Vec::with_capacity(if end == self.total {
            0
        } else {
            CAPACITY.min(self.total - next_origin)
        });
        if end < self.total {
            next.extend_from_slice(&self.raw[next_origin - self.origin..]);
        }
        let raw = core::mem::replace(&mut self.raw, next);
        let page = Input {
            raw,
            origin: self.origin,
            start: self.start,
            end,
        };
        self.origin = next_origin;
        self.start = end;
        Some(page)
    }
}
impl Input {
    pub fn analyse(&self) -> Result<Output, &'static str> {
        self.analyse_with_sigma_timer(|| {})
    }
    pub fn analyse_with_sigma_timer(
        &self,
        sigma_finished: impl FnOnce(),
    ) -> Result<Output, &'static str> {
        let grid: Vec<_> = self
            .raw
            .as_chunks::<DECIMATION>()
            .0
            .iter()
            .map(sigma::average_five)
            .collect();
        let center = (self.start - self.origin) / DECIMATION..(self.end - self.origin) / DECIMATION;
        let mut envelopes = vec![[0.0; 2]; center.len() / sigma::ENVELOPE_SAMPLES];
        sigma::envelope_page(&grid, center, &mut vec![0.0; grid.len()], &mut envelopes)?;

        sigma_finished();
        let spectrum = Spectrum::new();
        let fp1 = spectrum.decimate(&self.raw);
        let mut previous = None;
        let mut windows = Vec::with_capacity(envelopes.len());
        for (i, rms) in envelopes.into_iter().enumerate() {
            let end = self.start + (i + 1) * WINDOW_FRAMES;
            let bands = if end >= 1000 && end % 500 == 0 {
                let b = (end - self.origin) / DECIMATION;
                let current = spectrum.periodogram(&fp1[b - 200..b]);
                let older = previous.or_else(|| {
                    (end >= 1500).then(|| spectrum.periodogram(&fp1[b - 300..b - 100]))
                });
                previous = Some(current);
                Some(older.map_or(current, |old| {
                    core::array::from_fn(|k| (old[k] + current[k]) * 0.5)
                }))
            } else {
                None
            };
            windows.push(Window {
                end_frame: end as u32,
                rms,
                bands,
            });
        }
        Ok(Output {
            required_frames: (self.origin + self.raw.len()) as u32,
            windows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn powers(hz: f64) -> Bands {
        let mut pages = Pages::new(3000);
        for i in 0..3000 {
            pages.push([
                (20.0 * libm::sin(i as f64 * core::f64::consts::TAU * hz / 500.0)) as f32,
                0.0,
            ]);
        }
        pages.take_ready().unwrap().analyse().unwrap().windows[19]
            .bands
            .unwrap()
    }
    #[test]
    fn welch_calibration_and_80_hz_alias_rejection() {
        assert!((powers(10.0)[2] - 200.0).abs() < 2.0);
        assert!((powers(14.0)[3] - 200.0).abs() < 2.0);
        assert!(powers(80.0)[4] < 0.01);
    }
    fn check_pages(frames: impl Iterator<Item = [f32; 2]>) -> (u32, [u32; 3]) {
        let mut pages = Pages::new(10000);
        let mut count = 0;
        let mut lit = 0;
        let mut fingerprints = WindowCrc::default();
        let mut ends = Vec::new();
        for frame in frames {
            pages.push(frame);
            while let Some(input) = pages.take_ready() {
                let out = input.analyse().unwrap();
                ends.push(out.required_frames);
                for window in out.windows {
                    fingerprints.record(&window);
                    count += 1;
                    assert_eq!(window.end_frame, count * 100);
                    lit += u32::from(sigma::alert_from_fp1_rms(window.rms[0]));
                }
            }
        }
        assert_eq!(ends, [6000, 10000, 10000]);
        assert_eq!(count, 100);
        (lit, fingerprints.values())
    }
    #[test]
    fn page_crossings_and_clipped_right_margin() {
        // A 12.5 Hz square wave spans all three pages without a private recording.
        let frames = (0..10000).map(|i| {
            let amplitude = if i < 4500 { 8.0 } else { 48.0 };
            let value = if i % 40 < 20 { amplitude } else { -amplitude };
            let (frame, _) = crate::ads1299::encode_eeg([value, -value]).unwrap();
            crate::ads1299::decode(&frame).unwrap().eeg_uv()
        });
        let (lit, _) = check_pages(frames);
        assert_eq!(lit, 55);
    }
    #[test]
    #[ignore = "requires the local segment 9 reference recording"]
    fn page_crossings_and_clipped_right_margin_match_offline() {
        extern crate std;
        let bytes = std::fs::read("../../resources/eeg/seg9-first20s.eeg").unwrap();
        let frames = bytes[64..]
            .chunks_exact(27)
            .map(|frame| crate::ads1299::decode(frame).unwrap().eeg_uv());
        assert_eq!(
            check_pages(frames),
            (2, [0xfd9f08e1, 0x2d99df97, 0x1d290deb])
        );
    }
}
