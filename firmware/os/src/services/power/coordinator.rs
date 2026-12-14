//! The UI owns standby admission and lifecycle; the plane owns panel commands.
//! No PMU, rail, clock, filesystem, or MCU sleep operations occur here.
use crate::services::power::standby::{Command, Policy, State, WakeReason};
use alloc::{format, string::String};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::{select, Either};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Instant, Timer};
use {
    crate::services::display::status::{BRIGHTNESS_RESTORED, FIRST_FRAME},
    crate::services::power::wake::WakeCycle,
};

static NEXT_REQUEST: AtomicU32 = AtomicU32::new(1);
static ACTIVE_REQUEST: AtomicU32 = AtomicU32::new(0);
static POLICY: critical_section::Mutex<RefCell<Policy>> =
    critical_section::Mutex::new(RefCell::new(Policy::new()));
static RESTORE: critical_section::Mutex<Cell<WakeCycle>> =
    critical_section::Mutex::new(Cell::new(WakeCycle::new()));
static PENDING: Signal<CriticalSectionRawMutex, Request> = Signal::new();
static DONE: Signal<CriticalSectionRawMutex, (u32, Result<(), &'static str>)> = Signal::new();

struct Request {
    id: u32,
    command: Command,
    wake_epoch: u32,
}

// Advisory fast path only. The IRQ stays armed even at the slow poll rate.
static SLOW_POLL: AtomicBool = AtomicBool::new(false);
pub(crate) fn screen_off() -> bool {
    SLOW_POLL.load(Ordering::Relaxed)
}
fn with_policy<T>(f: impl FnOnce(&mut Policy) -> T) -> T {
    critical_section::with(|cs| {
        let mut policy = POLICY.borrow_ref_mut(cs);
        let before = policy.state();
        let value = f(&mut policy);
        if policy.state() != before {
            SLOW_POLL.store(policy.state() == State::ScreenOff, Ordering::Relaxed);
        }
        value
    })
}

pub fn wake_for(reason: WakeReason) {
    with_policy(|p| p.wake(reason, Instant::now().as_millis()));
}

pub fn wake() {
    wake_for(WakeReason::Work);
}

fn update_restore(f: impl FnOnce(&mut WakeCycle)) {
    critical_section::with(|cs| {
        let mut restore = RESTORE.borrow(cs).get();
        f(&mut restore);
        RESTORE.borrow(cs).set(restore);
    });
}
fn restore_cycle() -> WakeCycle {
    critical_section::with(|cs| RESTORE.borrow(cs).get())
}
pub fn cycle() -> u32 {
    restore_cycle().cycle
}
pub fn panel_ready(cycle: u32) {
    update_restore(|t| t.panel_ready(cycle));
}
pub fn frame_done(cycle: u32) {
    update_restore(|t| t.frame_done(cycle));
}
pub fn brightness_done(cycle: u32) {
    update_restore(|t| {
        t.brightness_done(cycle);
    });
}
fn snapshot() -> (Policy, WakeCycle) {
    critical_section::with(|cs| (*POLICY.borrow_ref(cs), RESTORE.borrow(cs).get()))
}
fn frame_ready_from(state: State, t: WakeCycle) -> bool {
    state == State::Active
        && if t.cycle == 0 {
            FIRST_FRAME.load(Ordering::Acquire) && BRIGHTNESS_RESTORED.load(Ordering::Acquire)
        } else {
            t.complete()
        }
}
fn frame_ready() -> bool {
    let (p, t) = snapshot();
    frame_ready_from(p.state(), t)
}
fn state() -> State {
    with_policy(|p| p.state())
}
pub fn status() -> String {
    let (p, t) = snapshot();
    let state = p.state();
    let (reason, elapsed) = p.last_wake.map_or(("none", 0), |(r, ms)| (r.name(), ms));
    format!(
        "@ok power-status state={} mcu=running mode=manual cycle={} frame_ready={} wake_reason={reason} wake_after_ms={elapsed}",
        state.name(),
        t.cycle,
        frame_ready_from(state, t) as u8
    )
}

pub async fn execute(command: Command) -> String {
    if command == Command::Status {
        return status();
    }
    if command == Command::ScreenOn {
        wake_for(WakeReason::ScreenOn);
    }
    match request(command).await {
        Ok(()) => format!("@ok {} state={}", command.verb(), state().name()),
        Err(error) => format!("@err {} {error}", command.verb()),
    }
}

async fn request(command: Command) -> Result<(), &'static str> {
    let id = loop {
        let id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        if id != 0 {
            break id;
        }
    };
    if ACTIVE_REQUEST
        .compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("power service busy");
    }
    DONE.reset();
    PENDING.signal(Request {
        id,
        command,
        wake_epoch: with_policy(|p| p.epoch()),
    });
    let deadline = Instant::now() + embassy_time::Duration::from_secs(5);
    let result = loop {
        match select(DONE.wait(), Timer::at(deadline)).await {
            Either::First((reply_id, result)) if reply_id == id => break result,
            Either::First(_) => continue, // Late reply to a cancelled request.
            Either::Second(()) => {
                wake_for(WakeReason::RequestTimeout);
                break Err("power service timeout; wake requested");
            }
        }
    };
    let _ = ACTIVE_REQUEST.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Acquire);
    result
}

/// Deferred operations such as OTA must wait for the restore acknowledgement.
pub async fn ensure_awake() -> bool {
    wake();
    if state() != State::Active && request(Command::ScreenOn).await.is_err() {
        return false;
    }
    // The UI must render after Sleep Out before OTA suspends it. Panel-command
    // acknowledgement alone leaves a window with brightness still at zero.
    let deadline = Instant::now() + embassy_time::Duration::from_secs(2);
    while state() == State::Active && !frame_ready() {
        if Instant::now() >= deadline {
            return false;
        }
        Timer::after_millis(5).await;
    }
    frame_ready()
}

fn begin_standby(seconds: u8, epoch: u32) -> Result<(), &'static str> {
    critical_section::with(|cs| {
        POLICY
            .borrow_ref_mut(cs)
            .request(seconds, Instant::now().as_millis(), epoch)?;
        let mut cycle = RESTORE.borrow(cs).get();
        cycle.begin();
        RESTORE.borrow(cs).set(cycle);
        Ok(())
    })
}

fn forced_wake() -> Option<WakeReason> {
    if crate::services::power::button_task::shutdown_requested() {
        Some(WakeReason::Shutdown)
    } else if crate::services::update::boot::device::active() {
        Some(WakeReason::Work)
    } else if !crate::console::transport::connected() {
        Some(WakeReason::Disconnect)
    } else {
        None
    }
}

pub struct Coordinator {
    restore_haptics: bool,
}
pub struct Poll {
    pub paused: bool,
    pub redraw: bool,
}
impl Coordinator {
    pub const fn new() -> Self {
        Self {
            restore_haptics: true,
        }
    }
    async fn restore(&mut self) -> bool {
        update_restore(WakeCycle::restoring);
        let restored = crate::services::display::plane::set_sleep(false).await;
        with_policy(|p| p.restored(restored));
        if restored {
            crate::services::feedback::lights::set_suspended(false);
            crate::services::feedback::haptic::set_enabled(self.restore_haptics);
        }
        log::info!("power: restore={} (fresh full frame required)", restored);
        restored
    }

    /// Called before the UI handles OTA or renders. Admission uses current UI
    /// state, not a cached permission from the console or a timer callback.
    pub async fn poll(&mut self, blocker: Option<&'static str>) -> Poll {
        let mut redraw = false;
        if matches!(state(), State::Entering | State::ScreenOff) {
            if let Some(reason) = forced_wake() {
                wake_for(reason);
            }
            with_policy(|p| p.poll(Instant::now().as_millis()));
        }
        if state() == State::Restoring {
            redraw |= self.restore().await;
        }

        if let Some(request) = PENDING.try_take() {
            if ACTIVE_REQUEST.load(Ordering::Acquire) == request.id {
                let result = match request.command {
                    Command::Status => Ok(()),
                    Command::ScreenOn if state() == State::Active => Ok(()),
                    Command::ScreenOn => {
                        wake_for(WakeReason::ScreenOn);
                        if self.restore().await {
                            redraw = true;
                            Ok(())
                        } else {
                            Err("panel restore failed")
                        }
                    }
                    Command::ScreenOff(seconds) => {
                        let blocker = blocker
                            .or_else(|| {
                                crate::services::voice::device::busy()
                                    .then_some("voice session active")
                            })
                            .or_else(|| {
                                crate::services::update::boot::device::blocks_standby()
                                    .then_some("OTA or boot health window")
                            })
                            .or_else(|| {
                                crate::services::power::button_task::shutdown_requested()
                                    .then_some("shutdown pending")
                            })
                            .or_else(|| {
                                (!crate::console::transport::connected())
                                    .then_some("console disconnected")
                            });
                        if let Some(error) = blocker {
                            Err(error)
                        } else if let Err(error) = begin_standby(seconds, request.wake_epoch) {
                            Err(error)
                        } else {
                            self.restore_haptics = crate::services::feedback::haptic::enabled();
                            crate::services::feedback::lights::set_suspended(true);
                            let quiet = if crate::services::feedback::haptic::available() {
                                matches!(
                                    select(
                                        crate::services::feedback::haptic::quiesce(),
                                        Timer::after_millis(100)
                                    )
                                    .await,
                                    Either::First(())
                                )
                            } else {
                                crate::services::feedback::haptic::set_enabled(false);
                                true
                            };
                            let entered =
                                quiet && crate::services::display::plane::set_sleep(true).await;
                            if ACTIVE_REQUEST.load(Ordering::Acquire) != request.id {
                                wake_for(WakeReason::RequestTimeout);
                            }
                            if let Some(reason) = forced_wake() {
                                wake_for(reason);
                            }
                            with_policy(|p| p.entered(entered, Instant::now().as_millis()));
                            if state() == State::Restoring {
                                redraw |= self.restore().await;
                                Err(if entered {
                                    "standby interrupted; wake requested"
                                } else {
                                    "peripheral standby failed"
                                })
                            } else {
                                log::info!("power: ScreenOff; CPU running, bounded manual lease");
                                Ok(())
                            }
                        }
                    }
                };
                DONE.signal((request.id, result));
            }
        }
        Poll {
            paused: state() != State::Active,
            redraw,
        }
    }
}
