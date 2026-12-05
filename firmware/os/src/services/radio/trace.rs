//! One RTC word identifies the last Classic session reached before a warm reset.
//! Only session start and the first occurrence of each stage write RTC memory.
#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Session = 1,
    Connected = 2,
    Streaming = 4,
    Packet = 8,
    Queued = 16,
    Playing = 32,
    Underrun = 64,
    Stopped = 128,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Stages(u8);

impl Stages {
    fn session() -> Self {
        Self(Stage::Session as u8)
    }

    pub(crate) fn has(self, stage: Stage) -> bool {
        self.0 & stage as u8 != 0
    }

    fn add(self, stage: Stage) -> Option<Self> {
        (self.has(Stage::Session) && !self.has(stage)).then_some(Self(self.0 | stage as u8))
    }

    fn pack(self) -> u32 {
        0x4254_0000 | (u32::from(!self.0) << 8) | u32::from(self.0)
    }

    fn unpack(word: u32) -> Self {
        let stages = Self(word as u8);
        if stages.has(Stage::Session) && stages.pack() == word {
            stages
        } else {
            Self::default()
        }
    }
}

#[cfg(target_os = "none")]
mod retained {
    use super::{Stage, Stages};
    use core::{
        ptr,
        sync::atomic::{AtomicU8, Ordering},
    };

    #[esp_hal::ram(unstable(rtc_fast, persistent))]
    static mut WORD: u32 = 0;
    static CURRENT: AtomicU8 = AtomicU8::new(0);
    static PREVIOUS: AtomicU8 = AtomicU8::new(0);

    pub(crate) fn boot() {
        // Runs before either executor starts. Consume once, including when
        // this boot never enables Classic and the board resets a second time.
        unsafe {
            PREVIOUS.store(
                Stages::unpack(ptr::read_volatile(&raw const WORD)).0,
                Ordering::Relaxed,
            );
            ptr::write_volatile(&raw mut WORD, 0);
        }
    }

    pub(crate) fn previous() -> Stages {
        Stages(PREVIOUS.load(Ordering::Relaxed))
    }

    // All writes, except early boot, are serialized across the two cores.
    fn write(stages: Stages) {
        unsafe { ptr::write_volatile(&raw mut WORD, stages.pack()) };
        CURRENT.store(stages.0, Ordering::Relaxed);
    }

    pub(crate) fn start() {
        critical_section::with(|_| write(Stages::session()));
    }

    pub(crate) fn record(stage: Stage) {
        if Stages(CURRENT.load(Ordering::Relaxed)).has(stage) {
            return;
        }
        critical_section::with(|_| {
            if let Some(next) = Stages(CURRENT.load(Ordering::Relaxed)).add(stage) {
                write(next);
            }
        });
    }
}
#[cfg(target_os = "none")]
pub(crate) use retained::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prior_boot_accepts_only_complete_records_and_new_sessions_reset_progress() {
        let stages = [
            Stage::Connected,
            Stage::Streaming,
            Stage::Packet,
            Stage::Queued,
            Stage::Playing,
            Stage::Underrun,
            Stage::Stopped,
        ];
        let mut current = Stages::session();
        for stage in stages {
            current = current.add(stage).unwrap();
            assert!(current.add(stage).is_none());
            let word = current.pack();
            assert_eq!(Stages::unpack(word).0, current.0);
            for bit in 0..32 {
                assert_eq!(Stages::unpack(word ^ (1 << bit)).0, 0);
            }
        }
        assert_eq!(Stages::unpack(0).0, 0);
        assert_eq!(Stages::unpack(u32::MAX).0, 0);
        assert!(Stages::default().add(Stage::Packet).is_none());
        assert!(!Stages::session().has(Stage::Packet));
    }
}
