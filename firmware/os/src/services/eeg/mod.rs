//! Flash playback of 8-channel ADS1299 DOUT frames. Only Fp1/Fp2 are plotted.
use eeg_dsp::{page::Window, sigma::alert_from_fp1_rms};
pub const NAND_PATH: &str = "/data/eeg/replay.eeg";
pub const STAGING: &str = "/data/eeg/.incoming";
#[cfg(feature = "eeg-demo")]
pub const DEMO: &[u8] = include_bytes!("../../../../../resources/eeg/seg9-first20s.eeg");
pub const POINTS: usize = 52;
#[cfg(target_os = "none")]
pub mod device;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Nor,
    Nand,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Prefetch,
    Paced,
    Fast,
}
impl Mode {
    pub fn next(self) -> Self {
        match self {
            Self::Prefetch => Self::Paced,
            Self::Paced => Self::Fast,
            Self::Fast => Self::Prefetch,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Prefetch => "Preload",
            Self::Paced => "Paced",
            Self::Fast => "Fast",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub source: Source,
    pub mode: Mode,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Open(Option<Config>),
    Close,
}
impl Config {
    pub fn parse(source: &str, mode: &str) -> Option<Self> {
        Some(Self {
            source: match source {
                "nor" if cfg!(feature = "eeg-demo") => Source::Nor,
                "nand" => Source::Nand,
                _ => return None,
            },
            mode: match mode {
                "preload" => Mode::Prefetch,
                "paced" => Mode::Paced,
                "fast" => Mode::Fast,
                _ => return None,
            },
        })
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            source: if cfg!(feature = "eeg-demo") {
                Source::Nor
            } else {
                Source::Nand
            },
            mode: Mode::Prefetch,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Checking,
    Buffering,
    Playing,
    Complete,
    Error(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    pub n: u32,
    pub p50: u32,
    pub p95: u32,
    pub p99: u32,
    pub max: u32,
}

/// Whole-pass nearest ranks. The first 64 buckets have width STEP microseconds,
/// then each doubling has 32 buckets. The last bucket uses the observed maximum.
pub struct Histogram<const STEP: u32, const N: usize> {
    bins: [u32; N],
    n: u32,
    max: u32,
}
impl<const STEP: u32, const N: usize> Histogram<STEP, N> {
    pub const fn new() -> Self {
        Self {
            bins: [0; N],
            n: 0,
            max: 0,
        }
    }
    pub fn record(&mut self, us: u32) {
        self.n += 1;
        self.max = self.max.max(us);
        let units = us.div_ceil(STEP);
        let bucket = if units <= 64 {
            units
        } else {
            let shift = (units - 1).ilog2() - 5;
            1 + 32 * shift + ((units - 1) >> shift)
        };
        self.bins[(bucket as usize).min(N - 1)] += 1;
    }
    pub fn timing(&self) -> Timing {
        let q = |p: u64| {
            if self.n == 0 {
                return 0;
            }
            let rank = (u64::from(self.n) * p).div_ceil(100) as u32;
            let mut count = 0;
            for (i, &n) in self.bins.iter().enumerate() {
                count += n;
                if count >= rank {
                    let units = if i <= 64 {
                        i as u64
                    } else {
                        let group = i - 65;
                        (33 + group as u64 % 32) << (1 + group / 32)
                    };
                    return if i + 1 == N {
                        self.max
                    } else {
                        (units * u64::from(STEP)).min(u64::from(self.max)) as u32
                    };
                }
            }
            self.max
        };
        Timing {
            n: self.n,
            p50: q(50),
            p95: q(95),
            p99: q(99),
            max: self.max,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub run: u32,
    pub window: u32,
    pub at_us: u64,
    /// Nominal end of the sample window on the pause-adjusted paced clock.
    pub window_due_us: Option<u64>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub read: Timing,
    pub decode: Timing,
    pub clock: Timing,
    pub dsp: Timing,
    pub sigma: Timing,
    pub envelopes_crc: u32,
    pub badges_crc: u32,
    pub bands_crc: u32,
    pub work_us: u64,
    pub panel: Timing,
    pub window_to_panel: Timing,
    pub late: u32,
    pub acquired: u32,
    pub merged: u32,
    pub panel_errors: u32,
    pub crc_us: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub phase: Phase,
    pub total: u32,
    pub segment: u32,
    pub first_frame: u32,
    pub end_frame: u32,
    pub required_frames: u32,
    pub ready_age_us: u64,
    pub points: [[u16; 2]; POINTS],
    pub used: usize,
    pub rms: [f64; 2],
    pub bands: Option<[f32; 5]>,
    pub lit: bool,
    pub lit_windows: u32,
    pub stats: Metrics,
    pub stamp: Stamp,
    pub revision: u32,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            phase: Phase::Checking,
            total: 0,
            segment: 0,
            first_frame: 0,
            end_frame: 0,
            required_frames: 0,
            ready_age_us: 0,
            points: [[0; 2]; POINTS],
            used: 0,
            rms: [0.0; 2],
            bands: None,
            lit: false,
            lit_windows: 0,
            stats: Metrics::default(),
            stamp: Stamp::default(),
            revision: 0,
        }
    }
}
impl Snapshot {
    pub fn append(&mut self, window: Window, required_frames: u32) {
        if self.used == POINTS {
            self.points.copy_within(1.., 0);
        } else {
            self.used += 1;
        }
        self.points[self.used - 1] = window.rms.map(|v| (v * 10.0 + 0.5) as u16);
        self.lit = alert_from_fp1_rms(window.rms[0]);
        self.lit_windows += u32::from(self.lit);
        self.rms = window.rms;
        if let Some(bands) = window.bands {
            self.bands = Some(bands);
        }
        self.required_frames = required_frames;
        self.end_frame = window.end_frame;
        self.phase = Phase::Playing;
    }
}
#[cfg(target_os = "none")]
mod storage;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranked_timings_resolve_long_dsp_pages_and_keep_exact_decoder_ticks() {
        let mut h = Histogram::<1000, 320>::new();
        for i in 1..=1000 {
            h.record(i * 1000);
        }
        let t = h.timing();
        assert_eq!((t.n, t.max), (1000, 1_000_000));
        assert!((500_000..=512_000).contains(&t.p50));
        assert!((950_000..=976_000).contains(&t.p95));
        assert!((990_000..=1_000_000).contains(&t.p99));
        let mut h = Histogram::<1, 128>::new();
        for i in 1..=64 {
            h.record(i);
        }
        h.record(u32::MAX);
        let t = h.timing();
        assert_eq!((t.p50, t.p95, t.p99), (33, 62, u32::MAX));
    }
}
