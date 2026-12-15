//! console functionality.

pub mod protocol;
#[cfg(any(test, target_os = "none"))]
mod record;
#[cfg(target_os = "none")]
pub(crate) mod transport;
