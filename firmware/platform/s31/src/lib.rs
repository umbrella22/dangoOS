//! Shared physical drivers for the ESP-Mosaico S31 v1.1/v1.2 board.
#![no_std]
extern crate alloc;
#[cfg(test)]
extern crate std;
#[cfg(target_os = "none")]
pub mod board;
#[cfg(target_os = "none")]
pub mod boot_display;
#[cfg(target_os = "none")]
pub mod display;
pub mod geometry;
#[cfg(target_os = "none")]
pub mod nand;
pub mod pixels;
#[cfg(target_os = "none")]
pub mod reset;
#[cfg(target_os = "none")]
pub mod shared_i2c;
#[cfg(target_os = "none")]
pub mod touch;

#[cfg(any(test, target_os = "none"))]
const I2C_WAITERS: usize = 8;

#[cfg(test)]
#[test]
fn i2c_admission_saturation_preserves_fifo_and_releases_capacity() {
    use core::{
        future::Future,
        task::{Context, Poll, Waker},
    };
    use embassy_sync::{
        blocking_mutex::raw::NoopRawMutex,
        semaphore::{FairSemaphore, Semaphore, WaitQueueFull},
    };
    let gate = FairSemaphore::<NoopRawMutex, I2C_WAITERS>::new(1);
    let held = gate.try_acquire(1).unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut pending: std::vec::Vec<_> = (0..I2C_WAITERS)
        .map(|_| std::boxed::Box::pin(gate.acquire(1)))
        .collect();
    for w in &mut pending {
        assert!(w.as_mut().poll(&mut cx).is_pending());
    }
    assert!(matches!(
        core::pin::pin!(gate.acquire(1)).poll(&mut cx),
        Poll::Ready(Err(WaitQueueFull))
    ));
    drop(held);
    assert!(pending
        .last_mut()
        .unwrap()
        .as_mut()
        .poll(&mut cx)
        .is_pending());
    for mut w in pending {
        assert!(matches!(w.as_mut().poll(&mut cx), Poll::Ready(Ok(_))));
    }
    assert!(gate.try_acquire(1).is_some());
}
