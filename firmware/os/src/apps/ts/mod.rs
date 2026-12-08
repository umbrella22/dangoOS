//! EmbedTS native application format and device runtime.
#[cfg(all(feature = "ts-native-app", target_os = "none"))]
mod abi;
#[cfg(all(feature = "ts-native-app", target_os = "none"))]
mod board;
#[cfg(all(feature = "ts-native-app", target_os = "none"))]
pub(crate) mod device;
#[cfg(all(feature = "ts-native-app", target_os = "none"))]
mod graphics;
#[cfg(all(feature = "ts-native-app", any(target_os = "none", test)))]
mod host;
pub mod image;
#[cfg(all(feature = "ts-native-app", target_os = "none"))]
mod native;
