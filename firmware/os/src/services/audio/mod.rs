//! PCM service contracts shared by the codec, local files and Bluetooth audio.
//! Transport callbacks enqueue whole frames; only the audio task touches I2S.
use alloc::{collections::VecDeque, string::String};

#[cfg(any(test, target_os = "none"))]
pub(crate) mod speech;
pub mod volume;
pub mod wav;
#[cfg(any(test, target_os = "none"))]
mod wave_file;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u8,
}
impl Format {
    pub const SPEECH: Self = Self {
        rate: 16_000,
        channels: 1,
    };
    pub fn new(rate: u32, channels: u8) -> Result<Self, &'static str> {
        if !matches!(rate, 16_000 | 32_000 | 44_100 | 48_000) || !matches!(channels, 1 | 2) {
            return Err("PCM requires 16/32/44.1/48 kHz, mono/stereo, signed 16-bit LE");
        }
        Ok(Self { rate, channels })
    }
    pub const fn frame_bytes(self) -> usize {
        self.channels as usize * 2
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Off,
    Starting,
    Ready,
    Playing,
    Recording,
    Fault,
}
impl State {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Playing => "playing",
            Self::Recording => "recording",
            Self::Fault => "fault",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub state: State,
    pub rate: u32,
    pub volume: u8,
    pub muted: bool,
    pub output_ceiling: volume::OutputCeiling,
    pub tx_frames: u32,
    pub rx_frames: u32,
    pub underruns: u32,
    pub overruns: u32,
    pub peak: u16,
    pub error: Option<&'static str>,
}
impl Snapshot {
    pub const fn new() -> Self {
        Self {
            state: State::Off,
            rate: 0,
            volume: 50,
            muted: false,
            output_ceiling: volume::OutputCeiling::DEFAULT,
            tx_frames: 0,
            rx_frames: 0,
            underruns: 0,
            overruns: 0,
            peak: 0,
            error: None,
        }
    }
}
impl Default for Snapshot {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Status,

    Play(String),
    Record { path: String, ms: u16 },

    Volume(u8),
    Mute(bool),
    Stop,
}
impl Command {
    pub fn parse(verb: &str, args: &[&str]) -> Result<Self, &'static str> {
        let number = |v: &str| v.parse::<u16>().map_err(|_| "invalid audio number");
        let path = |p: &str| {
            if !p.starts_with("/data/")
                || p.split('/').any(|v| matches!(v, "." | ".."))
                || p.len() > 240
                || p.bytes().any(|b| b < 32)
                || !p.ends_with(".wav")
            {
                Err("audio file requires an absolute /data/*.wav path")
            } else {
                Ok(String::from(p))
            }
        };
        Ok(match (verb, args) {
            ("audio-status", []) => Self::Status,
            ("audio-stop", []) => Self::Stop,

            ("audio-volume", [value]) => {
                let value = number(value)?;
                if value > 100 {
                    return Err("volume requires 0..100");
                }
                Self::Volume(value as u8)
            }
            ("audio-mute", ["0"]) => Self::Mute(false),
            ("audio-mute", ["1"]) => Self::Mute(true),
            ("audio-play", [p]) => Self::Play(path(p)?),
            ("audio-record", [p, ms]) => {
                let ms = number(ms)?;
                if !(100..=30_000).contains(&ms) {
                    return Err("record requires 100..30000 ms");
                }
                Self::Record { path: path(p)?, ms }
            }

            _ => return Err("invalid audio command"),
        })
    }
    pub const fn verb(&self) -> &'static str {
        match self {
            Self::Status => "audio-status",

            Self::Play(_) => "audio-play",
            Self::Record { .. } => "audio-record",

            Self::Volume(_) => "audio-volume",
            Self::Mute(_) => "audio-mute",
            Self::Stop => "audio-stop",
        }
    }
}

/// Bluetooth uses 800 ms of capacity at its maximum supported sample rate.
/// Real Wi-Fi coexistence delivered PCM in gaps approaching 300 ms; leave
/// headroom on both sides of the 400 ms startup waterline for those bursts.
pub const BLUETOOTH_QUEUE_FRAMES: usize = 48_000 * 800 / 1000;

pub const fn bluetooth_prefill_frames(format: Format) -> usize {
    format.rate as usize * 400 / 1000
}

/// Counters for one native host session, retained after bt-off for inspection.
#[cfg(any(target_os = "none", test))]
#[derive(Default, Clone, Copy)]
pub(crate) struct BluetoothProgress {
    pub packets: u32,
    pub accepted_frames: u32,
    pub rejected_packets: u32,
    pub starts: u32,
    pub underruns: u32,
}

#[cfg(any(target_os = "none", test))]
struct Bluetooth {
    epoch: u32,
    format: Option<Format>,
    active: bool,
    queue: Option<PcmQueue>,
    drops: u32,
    progress: BluetoothProgress,
}

#[cfg(any(target_os = "none", test))]
impl Bluetooth {
    const fn new() -> Self {
        Self {
            epoch: 0,
            format: None,
            active: false,
            queue: None,
            drops: 0,
            progress: BluetoothProgress {
                packets: 0,
                accepted_frames: 0,
                rejected_packets: 0,
                starts: 0,
                underruns: 0,
            },
        }
    }

    fn clear_samples(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if let Some(queue) = &mut self.queue {
            queue.clear();
        }
    }

    fn set_format(&mut self, rate: u32, channels: u8) {
        self.clear_samples();
        self.format = Format::new(rate, channels).ok();
    }

    fn set_active(&mut self, active: bool) {
        self.clear_samples();
        self.active = active;
    }

    fn install_queue(&mut self, queue: PcmQueue) {
        self.progress = BluetoothProgress::default();
        self.queue = Some(queue);
    }

    /// Report only the transition across the startup watermark.
    fn push(&mut self, pcm: &[u8]) -> bool {
        if pcm.is_empty() {
            return false;
        }
        self.progress.packets = self.progress.packets.saturating_add(1);
        if self.active {
            if let (Some(format), Some(queue)) = (self.format, &mut self.queue) {
                let before = queue.len();
                if let Ok(frames) = queue.push(pcm, format.channels) {
                    self.progress.accepted_frames =
                        self.progress.accepted_frames.saturating_add(frames as u32);
                    let needed = bluetooth_prefill_frames(format);
                    return before < needed && queue.len() >= needed;
                }
                self.drops = self.drops.saturating_add(1);
            }
        }
        self.progress.rejected_packets = self.progress.rejected_packets.saturating_add(1);
        false
    }

    /// Called once native callbacks have stopped. Drop the allocation outside the mutex.
    fn release_queue(&mut self) -> Option<PcmQueue> {
        let queue = self.queue.take();
        self.set_active(false);
        self.format = None;
        queue
    }
}

/// Mono samples for the ES8311's single DAC, duplicated to stereo at output.
/// A rejected packet never changes the queue.
pub struct PcmQueue {
    frames: VecDeque<i16>,
    capacity: usize,
}
impl PcmQueue {
    pub fn new(capacity: usize) -> Self {
        Self::try_new(capacity).expect("PCM queue allocation")
    }
    fn try_new(capacity: usize) -> Result<Self, alloc::collections::TryReserveError> {
        let mut frames = VecDeque::new();
        frames.try_reserve_exact(capacity)?;
        Ok(Self { frames, capacity })
    }
    pub fn len(&self) -> usize {
        self.frames.len()
    }
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
    pub fn clear(&mut self) {
        self.frames.clear();
    }
    pub fn push(&mut self, pcm: &[u8], channels: u8) -> Result<usize, &'static str> {
        if !matches!(channels, 1 | 2) || pcm.len() % (usize::from(channels) * 2) != 0 {
            return Err("incomplete PCM frame");
        }
        let count = pcm.len() / (usize::from(channels) * 2);
        if count > self.capacity - self.frames.len() {
            return Err("PCM queue full");
        }
        for frame in pcm.chunks_exact(usize::from(channels) * 2) {
            let left = i16::from_le_bytes([frame[0], frame[1]]);
            let right = if channels == 2 {
                i16::from_le_bytes([frame[2], frame[3]])
            } else {
                left
            };
            // ES8311 has one DAC. Downmix before duplicating so right-only
            // material remains audible and summation cannot overflow.
            let mono = ((i32::from(left) + i32::from(right)) / 2) as i16;
            self.frames.push_back(mono);
        }
        Ok(count)
    }
    pub fn pop_into(&mut self, out: &mut [u8]) -> usize {
        let mut count = 0;
        for slot in out.chunks_exact_mut(4) {
            let Some(frame) = self.frames.pop_front() else {
                break;
            };
            let bytes = frame.to_le_bytes();
            slot[..2].copy_from_slice(&bytes);
            slot[2..].copy_from_slice(&bytes);
            count += 4;
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bluetooth_queue_lives_for_one_native_session() {
        let mut bt = Bluetooth::new();
        assert!(bt.queue.is_none());
        for _ in 0..2 {
            bt.queue = Some(PcmQueue::try_new(BLUETOOTH_QUEUE_FRAMES).unwrap());
            bt.set_format(48_000, 2);
            bt.set_active(true);
            bt.push(&[1, 0, 3, 0]);
            assert_eq!(bt.queue.as_ref().unwrap().len(), 1);
            bt.set_active(false);
            assert!(bt.queue.as_ref().unwrap().is_empty());
            bt.set_active(true);
            bt.push(&[2, 0, 4, 0]);
            let epoch = bt.epoch;
            let queue = bt.release_queue().unwrap();
            assert_eq!(queue.len(), 1);
            assert_ne!(bt.epoch, epoch);
            assert!(!bt.active);
            assert!(bt.format.is_none() && bt.queue.is_none());
        }
    }
    #[test]
    fn pcm_progress_distinguishes_early_rejected_and_queued_audio_across_sessions() {
        let mut bt = Bluetooth::new();
        let format = Format::new(48_000, 2).unwrap();
        let threshold = bluetooth_prefill_frames(format);
        bt.install_queue(PcmQueue::new(threshold));
        assert!(!bt.push(&[]));
        assert!(!bt.push(&[0; 4]));
        bt.set_active(true);
        assert!(!bt.push(&[0; 4]));
        bt.set_format(format.rate, format.channels);
        assert!(!bt.push(&[0; 3]));
        assert!(!bt.push(&[0; 4]));
        assert!(bt.push(&vec![0; (threshold - 1) * 4]));
        assert!(!bt.push(&[0; 4]));
        assert_eq!(bt.progress.packets, 6);
        assert_eq!(bt.progress.rejected_packets, 4);
        assert_eq!(bt.drops, 2);
        assert_eq!(bt.progress.accepted_frames, threshold as u32);
        drop(bt.release_queue());
        assert_eq!(bt.progress.packets, 6);
        bt.install_queue(PcmQueue::new(4));
        assert_eq!(bt.progress.packets, 0);
        assert_eq!(bt.progress.accepted_frames, 0);
        assert_eq!((bt.progress.starts, bt.progress.underruns), (0, 0));
        assert_eq!(bt.drops, 2); // existing audio-status overrun lifetime
    }

    #[test]
    fn bluetooth_buffer_survives_300ms_delivery_gaps_and_bursts() {
        fn enqueue(q: &mut PcmQueue, mut frames: usize) {
            let packet = [0u8; 1024 * 4];
            while frames != 0 {
                let count = frames.min(1024);
                assert_eq!(q.push(&packet[..count * 4], 2), Ok(count));
                frames -= count;
            }
        }
        fn consume(q: &mut PcmQueue, mut frames: usize) {
            let mut out = [0u8; 128 * 4];
            while frames != 0 {
                let count = frames.min(128);
                assert_eq!(
                    q.pop_into(&mut out[..count * 4]),
                    count * 4,
                    "producer gap exhausted the playback queue"
                );
                frames -= count;
            }
        }
        for rate in [16_000, 32_000, 44_100, 48_000] {
            let format = Format::new(rate, 2).unwrap();
            let prefill = bluetooth_prefill_frames(format);
            let burst = rate as usize * 300 / 1000;
            for early_burst in [false, true] {
                let mut q = PcmQueue::new(BLUETOOTH_QUEUE_FRAMES);
                enqueue(&mut q, prefill);
                for _ in 0..3 {
                    if early_burst {
                        enqueue(&mut q, burst);
                        consume(&mut q, burst);
                    } else {
                        consume(&mut q, burst);
                        enqueue(&mut q, burst);
                    }
                    assert_eq!(q.len(), prefill);
                }
            }
        }
    }
    #[test]
    fn queue_rejects_overflow_and_partial_frames_atomically() {
        let mut q = PcmQueue::new(2);
        q.push(&[1, 0, 3, 0], 2).unwrap();
        assert!(q.push(&[0; 8], 2).is_err());
        assert!(q.push(&[1, 2, 3], 2).is_err());
        assert_eq!(q.len(), 1);
        let mut out = [0; 8];
        assert_eq!(q.pop_into(&mut out), 4);
        assert_eq!(&out[..4], &[2, 0, 2, 0]);
    }
    #[test]
    fn stereo_downmix_preserves_both_channels_without_clipping() {
        let mut q = PcmQueue::new(3);
        q.push(&[255, 127, 255, 127, 0, 128, 0, 128, 0, 0, 16, 0], 2)
            .unwrap();
        let mut out = [0; 12];
        q.pop_into(&mut out);
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), i16::MAX);
        assert_eq!(i16::from_le_bytes([out[4], out[5]]), i16::MIN);
        assert_eq!(i16::from_le_bytes([out[8], out[9]]), 8);
    }
    #[test]
    fn commands_bound_real_hardware_work_and_paths() {
        assert!(Command::parse("audio-volume", &["101"]).is_err());
        assert!(Command::parse("audio-tone", &["440", "65535"]).is_err());
        assert!(Command::parse("audio-record", &["/data/a.wav", "30001"]).is_err());
        assert!(Command::parse("audio-play", &["/data/../system/a.wav"]).is_err());
        assert!(Command::parse("audio-record", &["/data/audio/test.wav", "1000"]).is_ok());
    }
}

#[cfg(target_os = "none")]
pub(crate) mod capture;
#[cfg(target_os = "none")]
pub(crate) mod task;
