//! Main-image health and handoff to the independently bootable installer.
pub use boot_contract::{image, State};

/// A candidate must keep producing healthy UI-loop observations for 30 seconds.
#[derive(Default)]
pub struct HealthWindow {
    last: Option<u64>,
    since: Option<u64>,
    in_flight: bool,
    failures: u8,
    retry_at: u64,
}
impl HealthWindow {
    pub const fn new() -> Self {
        Self {
            last: None,
            since: None,
            in_flight: false,
            failures: 0,
            retry_at: 0,
        }
    }
    /// Continue observing while the service task is busy. True reserves the
    /// sole confirmation attempt; only a failure releases it for another try.
    pub fn observe(&mut self, now_ms: u64, healthy: bool) -> bool {
        if !healthy {
            self.last = None;
            self.since = None;
            return false;
        }
        if self
            .last
            .is_none_or(|last| now_ms < last || now_ms - last > 1000)
        {
            self.since = Some(now_ms);
        }
        self.last = Some(now_ms);
        if !self.in_flight && now_ms >= self.retry_at && self.fresh(now_ms) {
            self.in_flight = true;
            return true;
        }
        false
    }
    pub fn fresh(&self, now_ms: u64) -> bool {
        self.last.zip(self.since).is_some_and(|(last, since)| {
            last <= now_ms && now_ms - last <= 1000 && last.saturating_sub(since) >= 30_000
        })
    }
    pub fn failed(&mut self, now_ms: u64) -> u64 {
        let delay = (1000u64 << self.failures.min(6)).min(60_000);
        self.failures = self.failures.saturating_add(1);
        self.retry_at = now_ms.saturating_add(delay);
        self.in_flight = false;
        delay
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebootAck {
    Waiting,
    Sent,
    TimedOut,
}
pub fn reboot_ack(sent: bool, elapsed_ms: u64) -> RebootAck {
    if sent {
        RebootAck::Sent
    } else if elapsed_ms >= 3000 {
        RebootAck::TimedOut
    } else {
        RebootAck::Waiting
    }
}

#[cfg(target_os = "none")]
pub(crate) mod device;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_request_in_flight_with_bounded_backoff_and_stale_observation_guard() {
        let mut h = HealthWindow::new();
        for i in 0..30 {
            assert!(!h.observe(i * 1000, true));
        }
        let mut now = 30_000;
        assert!(h.observe(now, true));
        assert!(!h.observe(now + 40, true));
        assert!(!h.fresh(now + 1041));
        now += 40;
        for delay in [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000] {
            assert_eq!(h.failed(now), delay);
            for elapsed in (40..delay).step_by(40) {
                assert!(!h.observe(now + elapsed, true));
            }
            now += delay;
            assert!(h.observe(now, true));
        }
        assert!(!h.observe(now + 10, false));
        assert!(!h.fresh(now + 10));
    }
    #[test]
    fn health_requires_continuity_and_restarts_after_clock_or_frame_gaps() {
        let mut h = HealthWindow::new();
        for n in 0..30 {
            assert!(!h.observe(n * 1000, true));
        }
        assert!(h.observe(30_000, true));
        h.failed(30_000);
        assert!(!h.observe(31_001, true));
        assert!(!h.observe(1, true));
        assert!(!h.observe(2, false));
        for n in 0..30 {
            assert!(!h.observe(100_000 + n * 1000, true));
        }
        assert!(h.observe(130_000, true));
        assert_eq!(reboot_ack(false, 2999), RebootAck::Waiting);
        assert_eq!(reboot_ack(false, 3000), RebootAck::TimedOut);
        assert_eq!(reboot_ack(true, 3001), RebootAck::Sent);
    }
}
