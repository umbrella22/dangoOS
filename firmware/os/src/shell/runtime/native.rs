//! Foreground engine RPCs on the sole LVGL task.

#[path = "embedts_ui.rs"]
mod embedts;

pub(super) use embedts::{execute, release, Service};
