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

#[cfg(any(test, target_os = "none"))]
const TICK_MS: u64 = 20;
/// Fixed by the BMI270 ODR, independently of the task's wakeup cadence.
#[cfg(any(test, target_os = "none"))]
const IMU_SAMPLE_MS: u64 = 20;

/// Ticker normally tracks absolute time. After missing an entire period,
/// skip obsolete wakeups: the FIFO, not host tick count, retains samples.
#[cfg(any(test, target_os = "none"))]
fn rebase_tick(gap_ms: u64) -> bool {
    gap_ms >= 2 * TICK_MS
}

#[cfg(any(test, target_os = "none"))]
fn sample_time(at_ms: u64, depth: usize, index: usize, previous: u64) -> u64 {
    let age = (depth - 1 - index) as u64 * IMU_SAMPLE_MS;
    at_ms.saturating_sub(age).max(previous)
}

#[test]
fn stalled_fifo_drains_on_real_ticks_without_collapsing_sample_times() {
    assert!(!rebase_tick(21));
    assert!(rebase_tick(40));
    assert!(rebase_tick(1100));
    let mut last = 1000;
    // 55 accumulated samples, then one more arriving on each recovery tick.
    for (tick, depth) in [55, 40, 25, 10].into_iter().enumerate() {
        for index in 0..depth.min(16) {
            let next = sample_time(2100 + tick as u64 * 20, depth, index, last);
            assert_eq!(next - last, 20);
            last = next;
        }
    }
    assert_eq!(last, 2160);
    assert_eq!(sample_time(5, 16, 0, 0), 0);
    assert_eq!(sample_time(2161, 2, 0, last), last);
}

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
