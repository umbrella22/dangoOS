//! Factory applications travel with the main image on a Recovery update.
use super::{parse_manifest, AppEntry, IconCache, Manifest, NativeApp, Origin};
use alloc::{format, string::String};

pub(super) struct Package {
    id: &'static str,
    manifest: &'static str,
    #[cfg_attr(not(any(test, target_os = "none")), allow(dead_code))]
    image: &'static [u8],
    icon: &'static [u8],
}

static PACKAGES: &[Package] = include!(concat!(env!("OUT_DIR"), "/builtin_apps.rs"));

fn path(id: &str, manifest: &Manifest) -> String {
    format!("/builtin/apps/{id}/{}", manifest.entry)
}

pub(super) fn contains(id: &str) -> bool {
    PACKAGES.iter().any(|p| p.id == id)
}

pub(super) fn entries(icons: &mut IconCache) -> impl Iterator<Item = AppEntry> + '_ {
    PACKAGES.iter().filter_map(|p| {
        let manifest = parse_manifest(p.manifest, p.id).expect("verified factory manifest");
        if !manifest.visible {
            return None;
        }
        Some(AppEntry {
            app: NativeApp {
                entry: path(p.id, &manifest),
                id: manifest.id,
                args_json: manifest.args_json,
            },
            title: manifest.display_name.unwrap_or_else(|| p.id.into()),
            order: manifest.order,
            origin: Origin::System,
            dir: format!("/builtin/apps/{}", p.id),
            icon: icons.get(p.icon),
        })
    })
}

#[cfg(any(test, target_os = "none"))]
pub(crate) fn entry_bytes(app: &NativeApp) -> Option<&'static [u8]> {
    let relative = app.entry.strip_prefix("/builtin/apps/")?;
    let (id, _) = relative.split_once('/')?;
    if id != app.id {
        return None;
    }
    PACKAGES.iter().find(|p| p.id == app.id).map(|p| p.image)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn factory_packages_are_visible_and_linkable_on_the_current_abi() {
        let mut icons = IconCache::new();
        let mut ids = alloc::vec::Vec::new();
        for entry in entries(&mut icons) {
            assert!(entry.icon.is_some(), "{}", entry.app.id);
            crate::apps::ts::image::validate(entry_bytes(&entry.app).unwrap()).unwrap();
            ids.push(entry.app.id);
        }
        ids.sort();
        assert_eq!(ids, ["2048", "dino", "flappy", "photo", "snake"]);
    }
}
