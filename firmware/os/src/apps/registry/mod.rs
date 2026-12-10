//! EmbedTS launcher manifests and application discovery.
//!
//! A valid Data package overrides the factory copy. The firmware supplies
//! the five factory packages on a main-image update. Other system apps can
//! still be supplied by the read-only system partition.

mod builtin;
mod icons;
mod manifest;
mod scan;
#[cfg(test)]
mod tests;

use alloc::{string::String, vec::Vec};
#[cfg(target_os = "none")]
pub(crate) use builtin::entry_bytes;
pub use icons::{Icon, IconCache};
pub use manifest::{id_is_valid, parse_manifest, relative_path_is_valid, Manifest};
pub(crate) use scan::{installed_origin, read_native, read_text};

pub const MANIFEST: &str = "launcher.json";
pub const MANIFEST_MAX_BYTES: u32 = 4096;
pub const MAX_APPS: usize = 64;
pub const ID_MAX_LEN: usize = 63;
pub const ICON_BOX: u16 = 96;

const ROOTS: [(&str, Origin); 2] = [
    ("/data/apps", Origin::Data),
    ("/system/apps", Origin::System),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Data,
    System,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeApp {
    pub id: String,
    pub entry: String,
    pub args_json: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub app: NativeApp,
    pub title: String,
    pub order: i32,
    pub origin: Origin,
    pub dir: String,
    pub icon: Option<alloc::sync::Arc<Icon>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    pub apps: Vec<AppEntry>,
}
