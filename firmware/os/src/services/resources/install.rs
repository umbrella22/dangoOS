//! Publication of a verified application or skin directory. Callers hold the
//! VFS lock throughout and reconcile a previous interrupted swap first.
use ::fs::{Errno, Vfs};
use alloc::{format, string::String};

pub(crate) fn exists(v: &mut Vfs, path: &str) -> Result<bool, String> {
    match v.stat(path) {
        Ok(_) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(e) => Err(format!("stat {path}: {e}")),
    }
}

pub(crate) fn publish(
    v: &mut Vfs,
    staged: &str,
    target: &str,
    backup: &str,
    verify: impl FnOnce(&mut Vfs) -> Result<(), String>,
) -> Result<(), String> {
    let old = exists(v, target)?;
    if old {
        v.rename(target, backup)
            .map_err(|e| format!("backup {target}: {e}"))?;
    }
    if let Err(e) = v.rename(staged, target) {
        if old {
            v.rename(backup, target)
                .map_err(|r| format!("rename {e}; rollback pending {r}"))?;
        }
        return Err(format!("publish {target}: {e}"));
    }
    // A failed readback leaves both generations recoverable. Successful
    // publication is not undone by interrupted or failed backup cleanup.
    verify(v)?;
    let _ = v.remove_tree(backup);
    Ok(())
}
