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
