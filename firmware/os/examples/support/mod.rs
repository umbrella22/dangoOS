use std::{fs, path::Path};

/// Use the installed directory layout rather than a separate preview roster.
pub fn skin_ids(root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(root).expect("skin directory") {
        let entry = entry.unwrap();
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if os::apps::registry::id_is_valid(&id)
            && id != os::companion::skins::PLACEHOLDER_ID
            && entry.path().join("fox.bin").is_file()
        {
            ids.push(id);
        }
    }
    ids.sort();
    assert!(!ids.is_empty(), "no skins in {}", root.display());
    ids
}
