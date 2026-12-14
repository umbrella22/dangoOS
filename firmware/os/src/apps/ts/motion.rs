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
    use core::sync::atomic::{AtomicBool, Ordering};
    // Skip the cross-core lock when no app subscribes. Ring.active, checked
    // under the lock, remains authoritative across STOP.
    static SUBSCRIBED: AtomicBool = AtomicBool::new(false);
    use core::cell::RefCell;
    use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
    static RING: critical_section::Mutex<RefCell<Ring>> =
        critical_section::Mutex::new(RefCell::new(Ring::EMPTY));
    static EVENT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
    static TOUCH: Signal<CriticalSectionRawMutex, ()> = Signal::new();
    pub(crate) fn subscribed() -> bool {
        SUBSCRIBED.load(Ordering::Acquire)
    }
    pub(crate) fn publish(at: u64, accel: Option<[i16; 3]>, gyro: Option<[i16; 3]>) {
        if !subscribed() {
            return;
        }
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
        critical_section::with(|cs| {
            SUBSCRIBED.store(false, Ordering::Release);
            *RING.borrow_ref_mut(cs) = Ring::EMPTY;
        });
        EVENT.reset();
        TOUCH.reset();
    }
    async fn wait(motion: bool, timeout: u32) {
        use embassy_time::{with_timeout, Duration};
        // Arm before checking readiness. The signal preserves edges during the race to wait.
        let ready = motion
            && critical_section::with(|cs| {
                let mut r = RING.borrow_ref_mut(cs);
                r.active = true;
                SUBSCRIBED.store(true, Ordering::Release);
                r.len != 0
            });
        let signal = if motion { &EVENT } else { &TOUCH };
        if timeout != 0 && !ready {
            let _ = with_timeout(Duration::from_millis(timeout.into()), signal.wait()).await;
        } else {
            signal.reset();
        }
    }
    pub(crate) async fn touch(timeout: u32) -> embedts_device::Touch {
        wait(false, timeout).await;
        input::snapshot().sample()
    }
    pub(crate) async fn read(timeout: u32, live: u32, peak: u32) -> embedts_device::Motion {
        wait(true, timeout).await;
        let (sample, sequence, dropped, pending) =
            critical_section::with(|cs| RING.borrow_ref_mut(cs).pop());
        let magnetic_ut = crate::services::input::sensors::sample(|hw| {
            (hw.valid & 16 != 0).then_some(hw.magnetic)
        })
        .flatten();
        // Independent limits: a high-water warning must not mask a bad field
        // in the same burst. Only the foreground consumer updates these.
        if sample.is_some() && (pending >= super::CAPACITY / 2 || magnetic_ut.is_none()) {
            use core::sync::atomic::AtomicU32;
            static BACKLOG: AtomicU32 = AtomicU32::new(0);
            static INVALID: AtomicU32 = AtomicU32::new(0);
            let last = if magnetic_ut.is_none() {
                &INVALID
            } else {
                &BACKLOG
            };
            let ms = clock_us() / 1000;
            let previous = last.load(Ordering::Relaxed);
            if previous == 0 || (ms as u32).wrapping_sub(previous) >= 1000 {
                last.store(ms as u32, Ordering::Relaxed);
                log::warn!("motion.diag dequeue ms={ms} seq={sequence} pending={pending} dropped={dropped} valid={}", magnetic_ut.is_some());
            }
        }
        embedts_device::Motion {
            touch: input::snapshot().sample(),
            sequence,
            dropped,
            pending: pending as u32,
            sample_ms: sample.map(|s| s.at),
            accel_mg: sample.and_then(|s| s.accel).map(|axes| axes.map(i32::from)),
            gyro_dps: sample.and_then(|s| s.gyro).map(|axes| axes.map(i32::from)),
            magnetic_ut,
            heap_bytes: live,
            peak_bytes: peak,
        }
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
