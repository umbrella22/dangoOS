//! EmbedTS native application format and device runtime.
#[cfg(target_os = "none")]
use embedts_device::abi;
#[cfg(target_os = "none")]
mod board;
pub(crate) mod capabilities;
#[cfg(target_os = "none")]
pub(crate) mod device;
#[cfg(target_os = "none")]
mod graphics;
#[cfg(any(target_os = "none", test))]
mod host;
pub mod image;
#[cfg(any(target_os = "none", test))]
mod input;
#[cfg(any(target_os = "none", test))]
pub(crate) mod motion;
#[cfg(target_os = "none")]
mod native;
mod peripherals;
#[cfg(any(target_os = "none", test))]
mod photos;
