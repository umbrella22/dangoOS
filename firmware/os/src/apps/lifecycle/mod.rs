//! Application install and removal transactions on the data volume.
pub mod uninstall;

use crate::services::resources::install;
use ::fs::Vfs;
use alloc::{
    format,
    string::{String, ToString},
};

const PREVIOUS: &str = "/data/apps/.previous";

/// Only validated directories can be renamed into the live namespace. An
/// absent target means interruption before publication. Never touch appdata.
fn reconcile(v: &mut Vfs, id: &str) -> Result<(), String> {
    let backup = format!("{PREVIOUS}/{id}");
    if !install::exists(v, &backup)? {
        return Ok(());
    }
    let target = format!("/data/apps/{id}");
    if install::exists(v, &target)? {
        v.remove_tree(&backup)
    } else {
        v.rename(&backup, &target)
    }
    .map_err(|e| format!("recover {id}: {e}"))
}

pub(crate) fn publish(v: &mut Vfs, id: &str, staged: &str) -> Result<(), String> {
    uninstall::ensure_ready(v, id)?;
    let target = format!("/data/apps/{id}");
    let backup = format!("{PREVIOUS}/{id}");
    v.create_dir_all(PREVIOUS).map_err(|e| e.to_string())?;
    install::publish(v, staged, &target, &backup, |_| Ok(()))
}
