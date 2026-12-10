//! Root traversal, precedence, file reads and launcher ordering.
use super::{
    builtin, id_is_valid, parse_manifest, AppEntry, IconCache, Manifest, NativeApp, Origin,
    Registry, MANIFEST, MANIFEST_MAX_BYTES, MAX_APPS, ROOTS,
};
use ::fs::{Kind, Vfs};
use alloc::{format, string::String, vec::Vec};

impl Registry {
    pub fn find(&self, id: &str) -> Option<usize> {
        self.apps.iter().position(|a| a.app.id == id)
    }

    /// Scan an installed system tree. Packaging tools verify the filesystem
    /// with this entry point so the linked factory apps cannot mask omissions.
    pub fn scan(vfs: &mut Vfs, icons: &mut IconCache, log: &mut dyn FnMut(&str)) -> Registry {
        Self::scan_roots(vfs, icons, log, false)
    }

    #[cfg(any(test, target_os = "none"))]
    pub fn scan_with_factory(
        vfs: &mut Vfs,
        icons: &mut IconCache,
        log: &mut dyn FnMut(&str),
    ) -> Registry {
        Self::scan_roots(vfs, icons, log, true)
    }

    fn scan_roots(
        vfs: &mut Vfs,
        icons: &mut IconCache,
        log: &mut dyn FnMut(&str),
        factory: bool,
    ) -> Registry {
        let mut reg = Registry::default();
        if factory {
            reg.add_factory(icons);
        }
        for (root, origin) in ROOTS {
            let Ok(entries) = vfs.read_dir(root) else {
                continue;
            };
            let mut names: Vec<_> = entries
                .into_iter()
                .filter(|e| e.meta.kind == Kind::Dir && id_is_valid(&e.name))
                .map(|e| e.name)
                .collect();
            names.sort();
            for name in names {
                let previous = reg.find(&name);
                if origin == Origin::System && previous.is_some() {
                    log(&format!("app {name} in {root} is shadowed"));
                    continue;
                }
                if previous.is_none() && reg.apps.len() >= MAX_APPS {
                    log(&format!("too many apps, {root}/{name} skipped"));
                    continue;
                }
                let dir = format!("{root}/{name}");
                match load_dir(vfs, &dir, &name, origin, icons) {
                    Ok(Some(entry)) => match previous {
                        Some(index) => reg.apps[index] = entry,
                        None => reg.apps.push(entry),
                    },
                    Ok(None) => {}
                    Err(error) => log(&format!("app {dir}: {error}")),
                }
            }
        }
        reg.sort();
        reg
    }

    fn add_factory(&mut self, icons: &mut IconCache) {
        for entry in builtin::entries(icons) {
            if self.apps.len() >= MAX_APPS {
                break;
            }
            if self.find(&entry.app.id).is_none() {
                self.apps.push(entry);
            }
        }
    }

    pub fn factory(icons: &mut IconCache) -> Self {
        let mut reg = Self::default();
        reg.add_factory(icons);
        reg.sort();
        reg
    }

    fn sort(&mut self) {
        self.apps
            .sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.title.cmp(&b.title)));
    }
}

pub(crate) fn read_text(vfs: &mut Vfs, path: &str, max: u32) -> Result<String, String> {
    let meta = vfs.stat(path).map_err(|e| format!("{path}: {e}"))?;
    if meta.kind != Kind::File || meta.size > max {
        return Err(format!("{path}: expected a file of at most {max} bytes"));
    }
    let bytes = vfs
        .read_file_exact(path, meta.size as usize)
        .map_err(|e| format!("{path}: {e}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8"))
}

fn manifest(vfs: &mut Vfs, dir: &str, id: &str) -> Result<Manifest, String> {
    let text = read_text(vfs, &format!("{dir}/{MANIFEST}"), MANIFEST_MAX_BYTES)?;
    parse_manifest(&text, id)
}

pub(crate) fn read_native(vfs: &mut Vfs, entry: &str) -> Result<Vec<u8>, String> {
    use crate::apps::ts::image::{validate, MAX_BYTES};
    let meta = vfs.stat(entry).map_err(|e| format!("entry {entry}: {e}"))?;
    if meta.kind != Kind::File || meta.size as usize > MAX_BYTES {
        return Err(format!("invalid S31 App file {entry}"));
    }
    let bytes = vfs
        .read_file_exact(entry, meta.size as usize)
        .map_err(|e| format!("S31 App read: {e}"))?;
    validate(&bytes)?;
    Ok(bytes)
}

/// Uninstall addresses a valid downloaded package, including a hidden one.
/// Clear-data follows launcher precedence.
pub(crate) fn installed_origin(vfs: &mut Vfs, id: &str, removing: bool) -> Option<Origin> {
    let mut hidden = None;
    for (root, origin) in ROOTS {
        if origin == Origin::System && builtin::contains(id) {
            return Some(Origin::System);
        }
        let dir = format!("{root}/{id}");
        let Ok(package) = manifest(vfs, &dir, id) else {
            continue;
        };
        if read_native(vfs, &format!("{dir}/{}", package.entry)).is_ok() {
            if removing || package.visible {
                return Some(origin);
            }
            hidden.get_or_insert(origin);
        }
    }
    hidden
}

fn load_dir(
    vfs: &mut Vfs,
    dir: &str,
    name: &str,
    origin: Origin,
    icons: &mut IconCache,
) -> Result<Option<AppEntry>, String> {
    let m = manifest(vfs, dir, name)?;
    if !m.visible {
        return Ok(None);
    }
    let entry = format!("{dir}/{}", m.entry);
    read_native(vfs, &entry)?;
    let icon = m.icon.as_ref().and_then(|icon| {
        let bytes = vfs.read_file(&format!("{dir}/{icon}")).ok()?;
        icons.get(&bytes)
    });
    Ok(Some(AppEntry {
        title: m.display_name.unwrap_or_else(|| m.id.clone()),
        app: NativeApp {
            id: m.id,
            entry,
            args_json: m.args_json,
        },
        order: m.order,
        origin,
        dir: dir.into(),
        icon,
    }))
}
