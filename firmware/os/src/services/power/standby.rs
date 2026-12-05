//! Screen standby policy, independent of the panel or MCU sleep backend.
//! A bounded screen-off request leaves the CPU running.

/// A manual screen-off request expires within a minute.
pub const MAX_SCREEN_OFF_SECONDS: u8 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Status,
    ScreenOff(u8),
    ScreenOn,
}

impl Command {
    pub fn parse(verb: &str, args: &[&str]) -> Result<Self, &'static str> {
        match (verb, args) {
            ("power-status", []) => Ok(Self::Status),
            ("screen-on", []) => Ok(Self::ScreenOn),
            ("screen-off", [seconds]) if seconds.bytes().all(|b| b.is_ascii_digit()) => {
                match seconds.parse::<u8>() {
                    Ok(n) if (1..=MAX_SCREEN_OFF_SECONDS).contains(&n) => Ok(Self::ScreenOff(n)),
                    _ => Err("screen-off expects 1..60 seconds"),
                }
            }
            _ => Err("expected power-status, screen-on, or screen-off <1..60>"),
        }
    }

    pub const fn verb(self) -> &'static str {
        match self {
            Self::Status => "power-status",
            Self::ScreenOff(_) => "screen-off",
            Self::ScreenOn => "screen-on",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Active,
    Entering,
    ScreenOff,
    Restoring,
    Fault,
}
impl State {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Entering => "entering",
            Self::ScreenOff => "screen-off",
            Self::Restoring => "restoring",
            Self::Fault => "fault",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeReason {
    TouchIrq,
    TouchPoll,
    Button,
    ScreenOn,
    Deadline,
    Work,
    Disconnect,
    Shutdown,
    RequestTimeout,
    EntryFailed,
}

impl WakeReason {
    pub const fn name(self) -> &'static str {
        match self {
            Self::TouchIrq => "touch-irq",
            Self::TouchPoll => "touch-poll",
            Self::Button => "button",
            Self::ScreenOn => "screen-on",
            Self::Deadline => "deadline",
            Self::Work => "work",
            Self::Disconnect => "disconnect",
            Self::Shutdown => "shutdown",
            Self::RequestTimeout => "request-timeout",
            Self::EntryFailed => "entry-failed",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Policy {
    state: State,
    started_ms: u64,
    deadline_ms: u64,
    epoch: u32,
    pub last_wake: Option<(WakeReason, u64)>,
}

impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}
impl Policy {
    pub const fn new() -> Self {
        Self {
            state: State::Active,
            started_ms: 0,
            deadline_ms: 0,
            epoch: 0,
            last_wake: None,
        }
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn epoch(&self) -> u32 {
        self.epoch
    }
    pub fn request(
        &mut self,
        seconds: u8,
        now_ms: u64,
        expected_epoch: u32,
    ) -> Result<(), &'static str> {
        if self.state != State::Active {
            return Err("display not active");
        }
        if self.epoch != expected_epoch {
            return Err("input or work arrived");
        }
        if !(1..=MAX_SCREEN_OFF_SECONDS).contains(&seconds) {
            return Err("screen-off expects 1..60 seconds");
        }
        self.started_ms = now_ms;
        self.deadline_ms = now_ms.saturating_add(u64::from(seconds) * 1000);
        self.last_wake = None;
        self.state = State::Entering;
        Ok(())
    }

    fn restore_from(&mut self, reason: WakeReason, now_ms: u64) {
        if self.last_wake.is_none() {
            // The lease expires at its deadline even if the UI polls late.
            let (reason, at) = if now_ms >= self.deadline_ms {
                (WakeReason::Deadline, self.deadline_ms)
            } else {
                (reason, now_ms)
            };
            self.last_wake = Some((reason, at.saturating_sub(self.started_ms)));
        }
        self.state = State::Restoring;
    }

    pub fn wake(&mut self, reason: WakeReason, now_ms: u64) {
        self.epoch = self.epoch.wrapping_add(1);
        if matches!(
            self.state,
            State::Entering | State::ScreenOff | State::Fault
        ) {
            self.restore_from(reason, now_ms);
        }
    }

    pub fn entered(&mut self, success: bool, now_ms: u64) {
        if self.state == State::Entering {
            if success {
                self.state = State::ScreenOff;
                self.poll(now_ms);
            } else {
                self.restore_from(WakeReason::EntryFailed, now_ms);
            }
        }
    }
    pub fn poll(&mut self, now_ms: u64) {
        if matches!(self.state, State::Entering | State::ScreenOff) && now_ms >= self.deadline_ms {
            self.restore_from(WakeReason::Deadline, now_ms);
        }
    }
    pub fn restored(&mut self, success: bool) {
        self.state = if success { State::Active } else { State::Fault };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_wake_survives_entry_ack_later_input_and_restore() {
        for reason in [
            WakeReason::TouchIrq,
            WakeReason::TouchPoll,
            WakeReason::ScreenOn,
            WakeReason::Button,
        ] {
            let mut p = Policy::new();
            p.request(1, 100, 0).unwrap();
            p.wake(reason, 1099);
            p.wake(WakeReason::Work, 1100);
            p.entered(true, 1101);
            p.poll(2000);
            assert_eq!(p.state(), State::Restoring);
            p.restored(true);
            p.wake(WakeReason::ScreenOn, 2001);
            assert_eq!(p.last_wake, Some((reason, 999)));
            p.request(1, 2002, p.epoch()).unwrap();
            assert_eq!(p.last_wake, None);
        }
    }

    #[test]
    fn deadline_includes_entry_and_wins_ties_even_when_poll_is_late() {
        for touch in [None, Some(1100), Some(1200)] {
            let mut p = Policy::new();
            p.request(1, 100, 0).unwrap();
            p.entered(true, 200);
            p.poll(1099);
            assert_eq!(p.state(), State::ScreenOff);
            if let Some(at) = touch {
                p.wake(WakeReason::TouchIrq, at);
            }
            p.poll(1250);
            assert_eq!(p.state(), State::Restoring);
            assert_eq!(p.last_wake, Some((WakeReason::Deadline, 1000)));
        }
    }

    #[test]
    fn failed_entry_retries_restore_without_erasing_its_cause() {
        let mut p = Policy::new();
        p.request(5, 0, 0).unwrap();
        assert!(p.request(5, 1, 0).is_err());
        p.entered(false, 200);
        assert_eq!(p.state(), State::Restoring);
        p.restored(false);
        assert_eq!(p.state(), State::Fault);
        p.wake(WakeReason::ScreenOn, 6000);
        assert_eq!(p.state(), State::Restoring);
        p.restored(true);
        assert_eq!(p.last_wake, Some((WakeReason::EntryFailed, 200)));
    }

    #[test]
    fn pending_request_rejects_intervening_work_including_epoch_wrap() {
        let mut p = Policy {
            epoch: u32::MAX,
            ..Policy::new()
        };
        p.wake(WakeReason::TouchPoll, 100);
        assert!(p.request(5, 101, u32::MAX).is_err());
        assert_eq!(p.state(), State::Active);
        assert_eq!(p.last_wake, None);
        p.request(5, 102, p.epoch()).unwrap();
    }
    #[test]
    fn screen_off_rejects_durations_outside_the_supported_range() {
        for s in ["0", "61", "256", "-1", "+5", "", "1.0"] {
            assert!(Command::parse("screen-off", &[s]).is_err());
        }
        assert_eq!(
            Command::parse("screen-off", &["60"]),
            Ok(Command::ScreenOff(60))
        );
        assert_eq!(
            Command::parse("screen-off", &["01"]),
            Ok(Command::ScreenOff(1))
        );
        assert!(Command::parse("screen-on", &["extra"]).is_err());
    }
}
