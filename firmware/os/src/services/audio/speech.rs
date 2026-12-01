//! Bounded 24 kHz PCM input for the I2S playback owner.
use super::PcmQueue;
use core::cell::RefCell;
use embassy_sync::{
    blocking_mutex::{raw::CriticalSectionRawMutex, Mutex},
    signal::Signal,
};

pub const RATE: u32 = 24_000;
// At 24 kHz mono the queue holds 384,000 B. Backpressure limits the downloader
// to eight seconds ahead of I2S, including the four seconds used for startup.
const BUFFER_SECONDS: usize = 8;
pub const START_BUFFER_MS: u64 = 4_000;
const _: () = assert!(START_BUFFER_MS < BUFFER_SECONDS as u64 * 1000);
const QUEUE_FRAMES: usize = RATE as usize * BUFFER_SECONDS;

pub struct Playback {
    state: Mutex<CriticalSectionRawMutex, RefCell<State>>,
    pub done: Signal<CriticalSectionRawMutex, Result<(), &'static str>>,
}

struct State {
    pcm: PcmQueue,
    eof: bool,
    aborted: bool,
    result: Option<Result<(), &'static str>>,
}

impl Playback {
    pub fn new() -> Result<Self, &'static str> {
        Ok(Self {
            state: Mutex::new(RefCell::new(State {
                pcm: PcmQueue::try_new(QUEUE_FRAMES).map_err(|_| "语音缓冲区内存不足")?,
                eof: false,
                aborted: false,
                result: None,
            })),
            done: Signal::new(),
        })
    }

    pub fn enqueue(&self, input: &[u8]) -> Result<bool, &'static str> {
        self.state.lock(|state| {
            let mut state = state.borrow_mut();
            if let Some(result) = state.result {
                return result.and(Err("语音播放已停止"));
            }
            if input.len() / 2 > QUEUE_FRAMES - state.pcm.len() {
                return Ok(false);
            }
            state.pcm.push(input, 1)?;
            Ok(true)
        })
    }

    pub fn buffered_ms(&self) -> u64 {
        self.state.lock(|s| Self::duration_ms(s.borrow().pcm.len()))
    }

    pub fn input_done(&self) -> u64 {
        self.state.lock(|s| {
            let mut state = s.borrow_mut();
            state.eof = true;
            Self::duration_ms(state.pcm.len())
        })
    }

    fn duration_ms(frames: usize) -> u64 {
        (frames as u64 * 1000).div_ceil(u64::from(RATE))
    }

    pub fn abort(&self) {
        self.state.lock(|s| s.borrow_mut().aborted = true);
    }

    pub fn fill(&self, out: &mut [u8]) -> (usize, bool) {
        self.state.lock(|state| {
            let mut state = state.borrow_mut();
            if state.aborted {
                return (0, true);
            }
            let bytes = state.pcm.pop_into(out);
            (bytes, state.eof && state.pcm.is_empty())
        })
    }

    pub fn complete(&self, result: Result<(), &'static str>) {
        self.state.lock(|s| s.borrow_mut().result = Some(result));
        self.done.signal(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_24k_playback_drains_final_frames_only_after_the_sender_finishes() {
        let playback = Playback::new().unwrap();
        let mut out = [0; 16];
        let input = [1, 2, 3, 4];
        assert!(playback.enqueue(&input).unwrap());
        assert_eq!(playback.fill(&mut out), (8, false));
        assert_eq!(&out[..8], &[1, 2, 1, 2, 3, 4, 3, 4]);
        assert!(playback.enqueue(&input[..2]).unwrap());
        assert_eq!(playback.input_done(), 1);
        assert_eq!(playback.fill(&mut out), (4, true));
        assert_eq!(&out[..4], &[1, 2, 1, 2]);
        playback.complete(Ok(()));
        assert!(playback.enqueue(&input).is_err());
    }

    #[test]
    fn speech_buffer_accepts_a_whole_reply_and_backpressures_at_capacity() {
        let playback = Playback::new().unwrap();
        let pcm = alloc::vec![1; QUEUE_FRAMES * 2];
        assert!(playback.enqueue(&pcm).unwrap());
        assert_eq!(playback.buffered_ms(), BUFFER_SECONDS as u64 * 1000);
        assert!(!playback.enqueue(&[2, 3]).unwrap());
        let mut stereo_frame = [0; 4];
        assert_eq!(playback.fill(&mut stereo_frame), (4, false));
        assert_eq!(stereo_frame, [1; 4]);
        assert!(playback.enqueue(&[2, 3]).unwrap());
        assert_eq!(playback.input_done(), BUFFER_SECONDS as u64 * 1000);
    }

    #[test]
    fn cancelled_stream_drops_unsent_samples() {
        let playback = Playback::new().unwrap();
        assert!(playback.enqueue(&[1, 2]).unwrap());
        assert_eq!(playback.buffered_ms(), 1);
        playback.abort();
        assert_eq!(playback.fill(&mut [0; 8]), (0, true));
    }
}
