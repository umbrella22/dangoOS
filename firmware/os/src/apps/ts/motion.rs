//! Dedicated foreground IMU tap. Never drain the companion's sensor queue.
//! Overflow evicts the oldest sample and is counted until STOP.
const CAPACITY: usize = 32;
#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub at: u32,
    pub accel: Option<[i16; 3]>,
    pub gyro: Option<[i16; 3]>,
}
struct Ring {
    active: bool,
    queue: [Option<Sample>; CAPACITY],
    next: usize,
    len: usize,
    dropped: u32,
    sequence: u32,
}
impl Ring {
    const EMPTY: Self = Self {
        active: false,
        queue: [None; CAPACITY],
        next: 0,
        len: 0,
        dropped: 0,
        sequence: 0,
    };
    fn push(&mut self, sample: Sample) -> bool {
        if !self.active {
            return false;
        }
        if self.len == CAPACITY {
            self.next = (self.next + 1) % CAPACITY;
            self.dropped = self.dropped.saturating_add(1);
            self.len -= 1;
        }
        self.queue[(self.next + self.len) % CAPACITY] = Some(sample);
        self.len += 1;
        self.sequence = self.sequence.wrapping_add(1);
        true
    }
    fn pop(&mut self) -> (Option<Sample>, u32, u32, usize) {
        self.active = true;
        let seq = self.sequence.wrapping_sub(self.len as u32);
        let item = if self.len == 0 {
            None
        } else {
            let s = self.queue[self.next].take();
            self.len -= 1;
            self.next = (self.next + 1) % CAPACITY;
            s
        };
        (
            item,
            seq.wrapping_add(u32::from(item.is_some())),
            self.dropped,
            self.len,
        )
    }
}
#[cfg(target_os = "none")]
pub(crate) use device::*;
#[cfg(target_os = "none")]
mod device {
    use super::super::{device::clock_us, input};
    use super::{Ring, Sample};
    pub(crate) struct Packet {
        bytes: [u8; 96],
        len: usize,
    }
    impl Packet {
        pub(super) fn put(&mut self, word: u32) {
            self.bytes[self.len..self.len + 4].copy_from_slice(&word.to_le_bytes());
            self.len += 4;
        }
        pub(crate) fn as_slice(&self) -> &[u8] {
            &self.bytes[..self.len]
        }
    }
    use core::cell::RefCell;
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
    static RING: critical_section::Mutex<RefCell<Ring>> =
        critical_section::Mutex::new(RefCell::new(Ring::EMPTY));
    static EVENT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
    static TOUCH: Signal<CriticalSectionRawMutex, ()> = Signal::new();
    pub(crate) fn publish(at: u64, accel: Option<[i16; 3]>, gyro: Option<[i16; 3]>) {
        if critical_section::with(|cs| {
            RING.borrow_ref_mut(cs).push(Sample {
                at: at as u32,
                accel,
                gyro,
            })
        }) {
            EVENT.signal(())
        }
    }
    pub(crate) fn contact() {
        TOUCH.signal(());
        EVENT.signal(());
    }
    pub(crate) fn reset() {
        critical_section::with(|cs| *RING.borrow_ref_mut(cs) = Ring::EMPTY);
        EVENT.reset();
        TOUCH.reset();
    }
    pub(crate) async fn read(motion: bool, timeout: u32, live: u32, peak: u32) -> Packet {
        use embassy_time::{with_timeout, Duration};
        // Arm before checking readiness. The signal preserves edges during the race to wait.
        let ready = motion
            && critical_section::with(|cs| {
                let mut r = RING.borrow_ref_mut(cs);
                r.active = true;
                r.len != 0
            });
        let signal = if motion { &EVENT } else { &TOUCH };
        if timeout != 0 && !ready {
            let _ = with_timeout(Duration::from_millis(timeout.into()), signal.wait()).await;
        } else {
            signal.reset();
        }
        let (sample, seq, lost, pending) = if motion {
            critical_section::with(|cs| RING.borrow_ref_mut(cs).pop())
        } else {
            (None, 0, 0, 0)
        };
        let touch = input::snapshot();
        let mut bytes = Packet {
            bytes: [0; 96],
            len: 0,
        };
        let mut put = |v: u32| bytes.put(v);
        for word in touch.words() {
            put(word)
        }
        if motion {
            let hw = crate::services::input::sensors::hardware_snapshot();
            let accel = sample.and_then(|s| s.accel);
            let gyro = sample.and_then(|s| s.gyro);
            put(seq);
            put(lost);
            put(pending as u32);
            put(sample.map_or(0, |s| s.at));
            put(u32::from(accel.is_some())
                | (u32::from(gyro.is_some()) << 1)
                | (hw.valid & 16)
                | (u32::from(sample.is_some()) << 2));
            for axis in accel
                .unwrap_or_default()
                .into_iter()
                .chain(gyro.unwrap_or_default())
            {
                put(axis as i32 as u32)
            }
            for axis in hw.magnetic {
                put(axis.to_bits())
            }
            put(live);
            put(peak);
        }
        bytes
    }
    pub(crate) fn time_ms() -> u32 {
        (clock_us() / 1000) as u32
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_order_and_counts_dropped_values() {
        let mut r = Ring::EMPTY;
        let sample = |at| Sample {
            at,
            accel: Some([1, 2, 3]),
            gyro: None,
        };
        assert!(!r.push(sample(0)));
        assert!(r.pop().0.is_none());
        for t in 1..=35 {
            assert!(r.push(sample(t)))
        }
        for t in 4..=35 {
            let (s, n, dropped, len) = r.pop();
            let s = s.unwrap();
            assert_eq!((s.at, n, dropped, len), (t, t, 3, 35 - t as usize));
            assert_eq!(s.accel, Some([1, 2, 3]));
            assert!(s.gyro.is_none())
        }
        assert!(r.pop().0.is_none());
    }
}
