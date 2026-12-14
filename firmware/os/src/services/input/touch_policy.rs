//! Keep IRQ wake immediate and service releases at the interactive rate.
pub(super) fn fallback_ms(screen_off: bool, pressed: bool) -> u64 {
    if screen_off && !pressed {
        40
    } else {
        5
    }
}

#[derive(Default)]
pub(super) struct Recovery {
    errors: u8,
    retries: u8,
}
impl Recovery {
    /// Ignore isolated NACKs. A successful probe alone is not proof of recovery:
    /// reset the backoff only when report transport works again.
    pub fn reprobe(&mut self, bus_error: bool) -> bool {
        if !bus_error {
            *self = Self::default();
            return false;
        }
        self.errors += 1;
        if self.errors < 8 {
            return false;
        }
        self.errors = 0;
        true
    }
    pub fn backoff_ms(&mut self) -> u64 {
        let delay = (250u64 << self.retries.min(7)).min(30_000);
        self.retries = self.retries.saturating_add(1);
        delay
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standby_slows_only_idle_polling() {
        assert_eq!(fallback_ms(true, false), 40);
        assert_eq!(fallback_ms(true, true), 5);
        assert_eq!(fallback_ms(false, false), 5);
    }
    #[test]
    fn probe_retry_is_bounded_and_needs_consecutive_transport_failures() {
        let mut r = Recovery::default();
        assert_eq!(r.backoff_ms(), 250);
        assert_eq!(r.backoff_ms(), 500);
        for _ in 0..300 {
            r.backoff_ms();
        }
        assert_eq!(r.backoff_ms(), 30000);
        for _ in 0..7 {
            assert!(!r.reprobe(true));
        }
        assert!(!r.reprobe(false));
        for _ in 0..7 {
            assert!(!r.reprobe(true));
        }
        assert!(r.reprobe(true));
        assert_eq!(r.backoff_ms(), 250);
    }
}
