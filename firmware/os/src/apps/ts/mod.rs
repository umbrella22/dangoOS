//! EmbedTS native application format and device runtime.
#[cfg(target_os = "none")]
mod abi;
#[cfg(target_os = "none")]
mod board;
#[cfg(target_os = "none")]
pub(crate) mod device;
#[cfg(target_os = "none")]
mod graphics;
#[cfg(any(target_os = "none", test))]
mod host;
pub mod image;
#[cfg(any(target_os = "none", test))]
mod input;
#[cfg(target_os = "none")]
mod native;
#[cfg(any(target_os = "none", test))]
mod photos;
