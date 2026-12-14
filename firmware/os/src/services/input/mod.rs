//! services / input functionality.

#[cfg(any(test, target_os = "none"))]
mod queue;
#[cfg(target_os = "none")]
pub(crate) mod sensors;
pub mod snapshot;
#[cfg(target_os = "none")]
pub(crate) mod touch;

#[cfg(any(test, target_os = "none"))]
mod touch_policy;

/// Keep the 50 Hz sensor ODR and staggered key/magnet polls. Only batch
/// FIFO reads when the panel is off and no foreground client needs low latency.
#[cfg(any(test, target_os = "none"))]
fn drain_imu(tick: u32, screen_off: bool, subscribed: bool) -> bool {
    !screen_off || subscribed || tick % 2 == 0
}

#[test]
fn standby_batches_only_unobserved_imu_reads() {
    for tick in [0, 1, 2, u32::MAX] {
        assert!(drain_imu(tick, false, false));
        assert!(drain_imu(tick, true, true));
        assert_ne!(
            drain_imu(tick, true, false),
            drain_imu(tick.wrapping_add(1), true, false)
        );
    }
}
