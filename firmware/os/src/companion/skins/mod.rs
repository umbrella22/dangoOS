//! Skin validation, transactional replacement and durable selection on a VFS.
use crate::services::resources::install;
use ::fs::{Errno, Kind, OpenFlags, Vfs};
use alloc::{
    format,
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use {
    crate::apps::registry, crate::formats::crc32::crc32, crate::formats::manifest_json as json,
    crate::formats::manifest_json::Spanned, crate::formats::manifest_json::Value,
};
use {
    crate::companion::render::skin::Skin, crate::companion::render::skin::MAX_BYTES,
    crate::companion::render::H, crate::companion::render::W,
};

pub const ROOT: &str = "/data/skins";
pub const STAGING: &str = "/data/skins/.incoming";
const SELECTED: &str = "/data/skins/.selected";
pub const PLACEHOLDER_ID: &str = "placeholder";
pub const PLACEHOLDER_NAME: &str = "团子虚影";
pub struct Loaded {
    pub id: String,
    pub skin: Rc<Skin>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}
/// Settings reads manifests and fixed-size headers, never every image blob.
/// Full validation remains part of selecting and loading one resource.
/// The built-in placeholder is a missing-resource fallback, not a character choice.
pub fn choices(v: &mut Vfs) -> Result<Vec<Choice>, String> {
    let mut choices = Vec::new();
    let entries = match v.read_dir(ROOT) {
        Ok(entries) => entries,
        Err(Errno::NOENT) => return Ok(choices),
        Err(e) => return Err(e.to_string()),
    };
    for entry in entries {
        if entry.meta.kind != Kind::Dir || valid_id(&entry.name).is_err() {
            continue;
        }
        let dir = format!("{ROOT}/{}", entry.name);
        let Ok(info) = manifest(v, &dir, &entry.name) else {
            continue;
        };
        if matches!(current_header(v, &dir), Ok(Some(size)) if size == info.bytes) {
            choices.push(Choice {
                id: entry.name,
                name: info.name,
            });
        }
    }
    let order = |id: &str| match id {
        "default" => 0,
        "eclipse" => 1,
        "normal" => 2,
        "black-blue" => 3,
        "gemini" => 4,
        _ => 5,
    };
    choices.sort_by(|a, b| {
        order(&a.id)
            .cmp(&order(&b.id))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(choices)
}
fn valid_id(id: &str) -> Result<(), String> {
    if !registry::id_is_valid(id) || id == PLACEHOLDER_ID {
        Err("invalid/reserved skin id".into())
    } else {
        Ok(())
    }
}
fn num(value: Option<&Spanned>) -> Result<u32, String> {
    match value.map(|v| &v.value) {
        Some(Value::Number(n))
            if *n >= 0.0 && *n <= u32::MAX as f64 && *n == (*n as u32) as f64 =>
        {
            Ok(*n as u32)
        }
        _ => Err("skin manifest integer".into()),
    }
}
fn text<'a>(v: &'a Spanned, k: &str) -> Result<&'a str, String> {
    match v.get(k).map(|v| &v.value) {
        Some(Value::Str(s)) => Ok(s),
        _ => Err(format!("skin manifest {k}")),
    }
}
fn read(v: &mut Vfs, path: &str, max: usize) -> Result<Vec<u8>, String> {
    let meta = v.stat(path).map_err(|e| format!("{path}: {e}"))?;
    if meta.kind != Kind::File || meta.size as usize > max {
        return Err(format!("{path}: file type/size"));
    }
    v.read_file_exact(path, meta.size as usize)
        .map_err(|e| format!("{path}: {e}"))
}
// Distinguish a rejected header from I/O errors: a failed read must not
// authorize discarding either side of a prior installation.
fn current_header(v: &mut Vfs, dir: &str) -> Result<Option<usize>, Errno> {
    let path = format!("{dir}/fox.bin");
    let meta = v.stat(&path)?;
    let mut buf = [0; crate::companion::render::skin::HEADER];
    let size = meta.size as usize;
    if meta.kind != Kind::File || size < buf.len() {
        return Ok(None);
    }
    let fd = v.open(&path, OpenFlags::READ)?;
    let result = (|| {
        let mut rest = &mut buf[..];
        while !rest.is_empty() {
            let n = v.read(fd, rest)?;
            if n == 0 {
                return Err(Errno::IO);
            }
            rest = &mut rest[n..];
        }
        Ok(())
    })();
    result.and(v.close(fd))?;
    Ok(Skin::header(&buf, size).ok().map(|_| size))
}
struct Manifest {
    name: String,
    bytes: usize,
    crc: u32,
}
fn manifest(v: &mut Vfs, dir: &str, id: &str) -> Result<Manifest, String> {
    valid_id(id)?;
    let bytes = read(v, &format!("{dir}/skin.json"), 4096)?;
    let manifest = json::parse(core::str::from_utf8(&bytes).map_err(|_| "skin manifest UTF-8")?)?;
    let Value::Object(fields) = &manifest.value else {
        return Err("skin manifest object".into());
    };
    let allowed = [
        "schema_version",
        "id",
        "name",
        "version",
        "canvas",
        "binary_bytes",
        "binary_crc32",
    ];
    if fields.len() != allowed.len()
        || allowed
            .iter()
            .any(|k| fields.iter().filter(|(n, _)| n == k).count() != 1)
    {
        return Err("skin manifest missing/duplicate/unknown fields".into());
    }
    if num(manifest.get("schema_version"))? != 1 || text(&manifest, "id")? != id {
        return Err("skin manifest version/id mismatch".into());
    }
    for (key, max) in [("name", 96), ("version", 32)] {
        let s = text(&manifest, key)?;
        if s.is_empty() || s.len() > max || s.chars().any(char::is_control) {
            return Err(format!("skin manifest {key} length/control"));
        }
    }
    let Some(Value::Array(canvas)) = manifest.get("canvas").map(|v| &v.value) else {
        return Err("skin manifest canvas".into());
    };
    if canvas.len() != 2 || num(canvas.first())? != W as u32 || num(canvas.get(1))? != H as u32 {
        return Err("skin manifest canvas mismatch".into());
    }
    Ok(Manifest {
        name: text(&manifest, "name")?.into(),
        bytes: num(manifest.get("binary_bytes"))? as usize,
        crc: num(manifest.get("binary_crc32"))?,
    })
}
pub fn load_dir(v: &mut Vfs, dir: &str, id: &str) -> Result<Rc<Skin>, String> {
    let info = manifest(v, dir, id)?;
    let binary = read(v, &format!("{dir}/fox.bin"), MAX_BYTES)?;
    if info.bytes != binary.len() || info.crc != crc32(&binary) {
        return Err("skin manifest binary length/checksum mismatch".into());
    }
    Skin::parse(binary)
}
fn remove_if_present(v: &mut Vfs, path: &str) -> Result<(), String> {
    match v.remove_tree(path) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(format!("{path}: {e}")),
    }
}
/// Recover an interrupted two-rename replacement. A valid old copy is never
/// removed until a valid target exists; bad/missing target restores the backup.
pub fn recover(v: &mut Vfs, id: &str) -> Result<(), String> {
    valid_id(id)?;
    let target = format!("{ROOT}/{id}");
    let backup = format!("{ROOT}/.previous/{id}");
    match v.stat(&backup) {
        Ok(_) => {}
        Err(Errno::NOENT) => return Ok(()),
        Err(e) => return Err(format!("skin backup stat: {e}")),
    }
    if load_dir(v, &target, id).is_ok() {
        return remove_if_present(v, &backup);
    }
    load_dir(v, &backup, id).map_err(|e| format!("skin recovery kept backup: {e}"))?;
    remove_if_present(v, &target)?;
    v.rename(&backup, &target)
        .map_err(|e| format!("skin restore: {e}"))
}
pub fn selected(v: &mut Vfs) -> Result<String, String> {
    match v.stat(SELECTED) {
        Err(Errno::NOENT) => Ok("default".into()),
        Err(e) => Err(format!("selection: {e}")),
        Ok(_) => {
            let b = read(v, SELECTED, 63)?;
            let id = core::str::from_utf8(&b).map_err(|_| "selection UTF-8")?;
            if id != PLACEHOLDER_ID {
                valid_id(id)?;
            }
            Ok(id.into())
        }
    }
}
fn persist(v: &mut Vfs, id: &str) -> Result<(), String> {
    v.create_dir_all(ROOT)
        .map_err(|e| format!("skin root: {e}"))?;
    let temp = format!("{SELECTED}.new");
    let fd = v
        .open(&temp, OpenFlags::WRITE)
        .map_err(|e| format!("selection open: {e}"))?;
    let result = (|| {
        let n = v.write(fd, id.as_bytes())?;
        if n != id.len() {
            return Err(Errno::NOSPC);
        }
        v.fsync(fd)
    })();
    let close = v.close(fd);
    result
        .and(close)
        .map_err(|e| format!("selection write: {e}"))?;
    v.rename(&temp, SELECTED)
        .map_err(|e| format!("selection rename: {e}"))
}
pub fn select(v: &mut Vfs, id: &str) -> Result<(), String> {
    if id != PLACEHOLDER_ID {
        recover(v, id)?;
        load_dir(v, &format!("{ROOT}/{id}"), id)?;
    }
    persist(v, id)
}
/// Validate and persist a UI selection once, retaining the validated resource
/// for activation. The previous live skin survives any read or write failure.
pub fn select_loaded(v: &mut Vfs, id: &str) -> Result<Loaded, String> {
    let skin = if id == PLACEHOLDER_ID {
        Skin::builtin()
    } else {
        recover(v, id)?;
        load_dir(v, &format!("{ROOT}/{id}"), id)?
    };
    persist(v, id)?;
    Ok(Loaded {
        id: id.into(),
        skin,
    })
}
pub fn restore(v: &mut Vfs, log: &mut dyn FnMut(&str)) -> Loaded {
    let result = (|| {
        let id = selected(v)?;
        if id == PLACEHOLDER_ID {
            return Ok(Loaded {
                id,
                skin: Skin::builtin(),
            });
        }
        recover(v, &id)?;
        let skin = load_dir(v, &format!("{ROOT}/{id}"), &id)?;
        Ok::<_, String>(Loaded { id, skin })
    })();
    result.unwrap_or_else(|reason| {
        // Do not rewrite the saved ID: installing the missing package can
        // restore that character on the next reload, including legacy default.
        log(&format!("skin fallback {PLACEHOLDER_ID}: {reason}"));
        Loaded {
            id: PLACEHOLDER_ID.into(),
            skin: Skin::builtin(),
        }
    })
}
pub fn commit(v: &mut Vfs, id: &str) -> Result<(), String> {
    valid_id(id)?;
    let staged = format!("{STAGING}/{id}");
    load_dir(v, &staged, id)?; // complete validation before touching installed data
    let target = format!("{ROOT}/{id}");
    let backup = format!("{ROOT}/.previous/{id}");
    v.create_dir_all(&format!("{ROOT}/.previous"))
        .map_err(|e| e.to_string())?;
    if install::exists(v, &target)? && install::exists(v, &backup)? {
        // A full install must also work when neither previous generation
        // belongs to this firmware. No old decoder is needed for that case.
        let obsolete = |v: &mut Vfs, dir: &str| match current_header(v, dir) {
            Ok(header) => Ok(header.is_none()),
            Err(Errno::NOENT) => Ok(true),
            Err(e) => Err(format!("skin header: {e}")),
        };
        if obsolete(v, &target)? && obsolete(v, &backup)? {
            remove_if_present(v, &backup)?;
        } else {
            recover(v, id)?;
        }
    }
    install::publish(v, &staged, &target, &backup, |v| {
        load_dir(v, &target, id).map(drop)
    })
}
pub fn remove(v: &mut Vfs, id: &str) -> Result<(), String> {
    valid_id(id)?;
    if selected(v)? == id {
        persist(v, PLACEHOLDER_ID)?;
    }
    remove_if_present(v, &format!("{ROOT}/.previous/{id}"))?;
    v.remove_tree(&format!("{ROOT}/{id}"))
        .map_err(|e| format!("skin remove (selection may now be {PLACEHOLDER_ID}): {e}"))
}
pub fn list(v: &mut Vfs) -> Result<String, String> {
    let mut ids = match v.read_dir(ROOT) {
        Ok(entries) => entries
            .into_iter()
            .filter(|e| e.meta.kind == Kind::Dir && valid_id(&e.name).is_ok())
            .map(|e| e.name)
            .collect::<Vec<_>>(),
        Err(Errno::NOENT) => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    ids.sort();
    Ok(format!(
        "skin-ls {PLACEHOLDER_ID}{}",
        ids.iter().map(|s| format!(" {s}")).collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::fs::{Fs, Geometry, RamDevice};
    use alloc::boxed::Box;
    use alloc::vec;
    use {
        crate::companion::render::skin::fixture, crate::companion::render::FoxPose,
        crate::companion::render::FoxRenderer, crate::companion::render::Scene,
        crate::companion::render::PIXELS,
    };
    fn disk() -> Vfs {
        let mut v = Vfs::new();
        v.mount(
            "data",
            Fs::mount_or_format(Box::new(RamDevice::new(4096, 1024)), Geometry::flash(1024))
                .unwrap()
                .0,
        );
        v
    }
    fn install(v: &mut Vfs, id: &str, xor: u16) {
        let dir = format!("{STAGING}/{id}");
        v.create_dir_all(&dir).unwrap();
        let binary = fixture(xor);
        let manifest = format!(
            r#"{{"schema_version":1,"id":"{id}","name":"Test","version":"1","canvas":[352,336],"binary_bytes":{},"binary_crc32":{}}}"#,
            binary.len(),
            crc32(&binary)
        );
        v.write_file(&format!("{dir}/fox.bin"), &binary).unwrap();
        v.write_file(&format!("{dir}/skin.json"), manifest.as_bytes())
            .unwrap();
        commit(v, id).unwrap();
    }
    fn pixels(skin: Rc<Skin>) -> Vec<u16> {
        let mut out = vec![0; PIXELS];
        FoxRenderer::new().render(&Scene::with_skin(FoxPose::Idle, skin), &mut out);
        out
    }
    #[test]
    fn external_default_retains_saved_identity_and_missing_art_uses_the_placeholder() {
        let mut v = disk();
        // A previous firmware's default selection must keep meaning the full
        // character, even while its external package has not been installed.
        persist(&mut v, "default").unwrap();
        let fallback = restore(&mut v, &mut |_| {});
        assert_eq!(fallback.id, PLACEHOLDER_ID);
        assert_eq!(pixels(fallback.skin), pixels(Skin::builtin()));
        assert_eq!(selected(&mut v).unwrap(), "default");
        assert!(choices(&mut v).unwrap().is_empty());
        assert!(select(&mut v, "default").is_err());

        install(&mut v, "default", 0);
        let loaded = restore(&mut v, &mut |_| panic!("external default fell back"));
        assert_eq!(loaded.id, "default");
        assert_ne!(pixels(loaded.skin), pixels(Skin::builtin()));
        let catalog = choices(&mut v).unwrap();
        assert_eq!(
            (catalog[0].id.as_str(), catalog[0].name.as_str()),
            ("default", "Test")
        );
        assert_eq!(catalog.len(), 1);
        assert_eq!(list(&mut v).unwrap(), "skin-ls placeholder default");

        // An explicitly selected placeholder stays selected after installing
        // a character, and no package can overwrite the built-in fallback.
        select(&mut v, PLACEHOLDER_ID).unwrap();
        install(&mut v, "default", 0x07e0);
        assert_eq!(restore(&mut v, &mut |_| {}).id, PLACEHOLDER_ID);
        assert!(commit(&mut v, PLACEHOLDER_ID).is_err());
        select(&mut v, "default").unwrap();
        remove(&mut v, "default").unwrap();
        assert_eq!(selected(&mut v).unwrap(), PLACEHOLDER_ID);
        assert_eq!(restore(&mut v, &mut |_| {}).id, PLACEHOLDER_ID);
    }
    #[test]
    fn catalog_uses_manifest_name_and_rejects_wrong_headers_without_decoding_layers() {
        let mut v = disk();
        install(&mut v, "eclipse", 0);
        let path = format!("{ROOT}/eclipse/fox.bin");
        let mut bytes = v.read_file(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        v.write_file(&path, &bytes).unwrap();
        assert_eq!(choices(&mut v).unwrap()[0].name, "Test");
        assert!(select(&mut v, "eclipse").is_err());
        bytes[8..12].fill(0);
        v.write_file(&path, &bytes).unwrap();
        assert!(choices(&mut v).unwrap().is_empty());
        assert_eq!(v.open_files(), 0);
    }
    #[test]
    fn two_incompatible_generations_do_not_block_a_valid_install() {
        let mut v = disk();
        install(&mut v, "good", 0);
        select(&mut v, "good").unwrap();
        let dir = format!("{ROOT}/good");
        let backup = format!("{ROOT}/.previous/good");
        v.create_dir_all(&backup).unwrap();
        let mut old = fixture(0);
        old[8..12].copy_from_slice(&3u32.to_le_bytes());
        let manifest = format!(
            r#"{{"schema_version":1,"id":"good","name":"Old","version":"3","canvas":[352,336],"binary_bytes":{},"binary_crc32":{}}}"#,
            old.len(),
            crc32(&old)
        );
        for path in [&dir, &backup] {
            v.write_file(&format!("{path}/fox.bin"), &old).unwrap();
            v.write_file(&format!("{path}/skin.json"), manifest.as_bytes())
                .unwrap();
        }
        assert!(choices(&mut v).unwrap().is_empty());
        assert!(commit(&mut v, "good").is_err());
        assert!(v.stat(&dir).is_ok() && v.stat(&backup).is_ok());
        install(&mut v, "good", 0x7800);
        assert_eq!(selected(&mut v).unwrap(), "good");
        assert_eq!(restore(&mut v, &mut |_| panic!()).id, "good");
        assert!(matches!(v.stat(&backup), Err(Errno::NOENT)));
    }
    #[test]
    fn prepared_selection_reuses_validated_pixels_and_preserves_the_previous_choice_on_failure() {
        let mut v = disk();
        install(&mut v, "one", 0x07e0);
        let loaded = select_loaded(&mut v, "one").unwrap();
        assert_eq!(loaded.id, "one");
        assert_eq!(selected(&mut v).unwrap(), "one");
        let expected = pixels(Rc::clone(&loaded.skin));
        // Activation uses its owned bytes even if storage is unavailable later.
        v.remove_tree(&format!("{ROOT}/one")).unwrap();
        assert_eq!(pixels(loaded.skin), expected);
        assert!(select_loaded(&mut v, "missing").is_err());
        assert_eq!(selected(&mut v).unwrap(), "one");
        v.create_dir_all(&format!("{SELECTED}.new")).unwrap();
        assert!(select_loaded(&mut v, PLACEHOLDER_ID).is_err());
        assert_eq!(selected(&mut v).unwrap(), "one");
    }
    #[test]
    fn family_catalog_persists_a_validated_choice_and_reloads_that_character() {
        let mut v = disk();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/skins");
        for id in ["default", "eclipse", "normal", "black-blue", "gemini"] {
            let manifest = std::fs::read(root.join(id).join("skin.json")).unwrap();
            let binary = std::fs::read(root.join(id).join("fox.bin")).unwrap();
            let path = format!("{ROOT}/{id}");
            v.create_dir_all(&path).unwrap();
            v.write_file(&format!("{path}/skin.json"), &manifest)
                .unwrap();
            v.write_file(&format!("{path}/fox.bin"), &binary).unwrap();
        }
        let catalog = choices(&mut v).unwrap();
        assert_eq!(
            catalog.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            [
                "鸣潮 · 心月狐团子",
                "玄灵 · 月蚀",
                "玄灵 · 常态",
                "智谱团子",
                "Gemini 团子"
            ]
        );
        select(&mut v, "normal").unwrap();
        assert_eq!(selected(&mut v).unwrap(), "normal");
        let normal = restore(&mut v, &mut |_| panic!("valid selection fell back"));
        assert_eq!(normal.id, "normal");
        let gemini = select_loaded(&mut v, "gemini").unwrap();
        let before = pixels(gemini.skin);
        assert_ne!(before, pixels(normal.skin));
        let reloaded = restore(&mut v, &mut |_| panic!("Gemini fell back"));
        assert_eq!(reloaded.id, "gemini");
        assert_eq!(pixels(reloaded.skin), before);
        v.write_file(&format!("{ROOT}/eclipse/fox.bin"), b"broken")
            .unwrap();
        assert!(select(&mut v, "eclipse").is_err());
        assert_eq!(selected(&mut v).unwrap(), "gemini");
        assert_eq!(pixels(restore(&mut v, &mut |_| {}).skin), before);
    }
    #[test]
    fn selection_cold_load_replacement_same_id_and_delete_return_to_builtin() {
        let mut v = disk();
        install(&mut v, "recolor", 0x7800);
        select(&mut v, "recolor").unwrap();
        let old = restore(&mut v, &mut |_| panic!("unexpected fallback"));
        let before = pixels(old.skin);
        assert_eq!(old.id, "recolor");
        assert_eq!(selected(&mut v).unwrap(), "recolor");
        // A new restore has no RAM selection state: it reads the durable id.
        assert_eq!(pixels(restore(&mut v, &mut |_| {}).skin), before);
        install(&mut v, "recolor", 0x07e0);
        assert_ne!(pixels(restore(&mut v, &mut |_| {}).skin), before);
        remove(&mut v, "recolor").unwrap();
        assert_eq!(selected(&mut v).unwrap(), PLACEHOLDER_ID);
        assert_eq!(
            pixels(restore(&mut v, &mut |_| {}).skin),
            pixels(Skin::builtin())
        );
    }
    #[test]
    fn bad_package_and_failed_selection_write_preserve_installed_selection() {
        let mut v = disk();
        install(&mut v, "good", 0);
        select(&mut v, "good").unwrap();
        v.create_dir_all(&format!("{SELECTED}.new")).unwrap();
        assert!(select(&mut v, PLACEHOLDER_ID).is_err());
        assert_eq!(selected(&mut v).unwrap(), "good");
        let dir = format!("{STAGING}/good");
        v.create_dir_all(&dir).unwrap();
        v.write_file(&format!("{dir}/skin.json"), b"{}").unwrap();
        assert!(commit(&mut v, "good").is_err());
        assert_eq!(
            restore(&mut v, &mut |_| panic!("old package lost")).id,
            "good"
        );
    }
    #[test]
    fn missing_corrupt_and_invalid_identity_fall_back_with_reasons() {
        let mut v = disk();
        install(&mut v, "good", 0);
        select(&mut v, "good").unwrap();
        v.write_file(&format!("{ROOT}/good/fox.bin"), b"broken")
            .unwrap();
        let mut lines = Vec::new();
        assert_eq!(
            restore(&mut v, &mut |line| lines.push(line.to_string())).id,
            PLACEHOLDER_ID
        );
        assert!(lines[0].contains("length/checksum"));
        v.remove_tree(&format!("{ROOT}/good")).unwrap();
        lines.clear();
        assert_eq!(
            restore(&mut v, &mut |l| lines.push(l.to_string())).id,
            PLACEHOLDER_ID
        );
        assert!(lines[0].contains("not found"));
        for id in ["../bad", "white space", "", "bad/id", "a.b"] {
            assert!(select(&mut v, id).is_err());
            assert!(commit(&mut v, id).is_err());
        }
    }
    #[test]
    fn a_legacy_backup_does_not_block_reinstalling_the_selected_v4_skin() {
        let mut v = disk();
        install(&mut v, "good", 0);
        select(&mut v, "good").unwrap();
        let backup = format!("{ROOT}/.previous/good");
        v.rename(&format!("{ROOT}/good"), &backup).unwrap();
        // Simulate an interrupted pre-v4 replacement with intact manifest CRC.
        let mut old = fixture(0);
        old[8..12].copy_from_slice(&3u32.to_le_bytes());
        let manifest = format!(
            r#"{{"schema_version":1,"id":"good","name":"Old","version":"3","canvas":[352,336],"binary_bytes":{},"binary_crc32":{}}}"#,
            old.len(),
            crc32(&old)
        );
        v.write_file(&format!("{backup}/fox.bin"), &old).unwrap();
        v.write_file(&format!("{backup}/skin.json"), manifest.as_bytes())
            .unwrap();
        assert_eq!(restore(&mut v, &mut |_| {}).id, PLACEHOLDER_ID);
        assert_eq!(selected(&mut v).unwrap(), "good");
        assert!(commit(&mut v, "good").is_err()); // No replacement staged yet.
        assert!(v.stat(&backup).is_ok());
        install(&mut v, "good", 0x7800);
        assert_eq!(restore(&mut v, &mut |_| panic!("v4 fell back")).id, "good");
        assert!(matches!(v.stat(&backup), Err(Errno::NOENT)));
    }
    #[test]
    fn backup_recovers_after_interrupted_directory_swap_and_preserves_valid_old_data() {
        let mut v = disk();
        install(&mut v, "good", 0x7800);
        select(&mut v, "good").unwrap();
        let expected = pixels(restore(&mut v, &mut |_| {}).skin);
        v.rename(&format!("{ROOT}/good"), &format!("{ROOT}/.previous/good"))
            .unwrap();
        assert_eq!(pixels(restore(&mut v, &mut |_| {}).skin), expected);
        v.rename(&format!("{ROOT}/good"), &format!("{ROOT}/.previous/good"))
            .unwrap();
        v.create_dir_all(&format!("{ROOT}/good")).unwrap();
        v.write_file(&format!("{ROOT}/good/skin.json"), b"{}")
            .unwrap();
        assert_eq!(pixels(restore(&mut v, &mut |_| {}).skin), expected);
    }
    #[test]
    fn skin_protocol_upload_select_interruption_and_bad_replacement_do_not_touch_apps_or_active_skin(
    ) {
        use {crate::console::protocol::Effect, crate::console::protocol::Session};
        fn command(v: &mut Vfs, s: &mut Session, line: &str) -> Vec<Effect> {
            let mut effects = Vec::new();
            s.feed(v, format!("@mosaico {line}\n").as_bytes(), &mut |e| {
                effects.push(e)
            });
            effects
        }
        fn file(v: &mut Vfs, s: &mut Session, name: &str, b: &[u8]) {
            let effects = command(v, s, &format!("file {name} {} {:08x}", b.len(), crc32(b)));
            assert!(matches!(&effects[0],Effect::Reply(t) if t.starts_with("@ok ready")));
            let mut effects = Vec::new();
            for chunk in b.chunks(997) {
                s.feed(v, chunk, &mut |e| effects.push(e));
            }
            assert!(matches!(&effects[0],Effect::Reply(t) if t.starts_with("@ok file")));
        }
        let mut v = disk();
        let mut session = Session::new();
        assert!(command(&mut v, &mut session, "skin-begin placeholder")
            .iter()
            .any(|e| matches!(e,Effect::Reply(t) if t.starts_with("@err"))));
        let b = fixture(0x7800);
        let m = format!(
            r#"{{"schema_version":1,"id":"default","name":"Test","version":"1","canvas":[352,336],"binary_bytes":{},"binary_crc32":{}}}"#,
            b.len(),
            crc32(&b)
        );
        command(&mut v, &mut session, "skin-begin default");
        file(&mut v, &mut session, "skin.json", m.as_bytes());
        file(&mut v, &mut session, "fox.bin", &b);
        assert!(
            command(&mut v, &mut session, "skin-commit default").contains(&Effect::SkinsChanged)
        );
        command(&mut v, &mut session, "skin-select default");
        assert_eq!(selected(&mut v).unwrap(), "default");
        assert!(v.stat("/data/apps/default").is_err());
        command(&mut v, &mut session, "skin-begin default");
        command(&mut v, &mut session, "file fox.bin 100 00000000");
        session.feed(&mut v, b"half", &mut |_| {});
        session.reset(&mut v);
        assert_eq!(
            restore(&mut v, &mut |_| panic!(
                "interruption damaged installed skin"
            ))
            .id,
            "default"
        );
        command(&mut v, &mut session, "skin-begin default");
        file(&mut v, &mut session, "skin.json", b"{}");
        assert!(command(&mut v, &mut session, "skin-commit default")
            .iter()
            .any(|e| matches!(e,Effect::Reply(t) if t.starts_with("@err"))));
        assert_eq!(
            restore(&mut v, &mut |_| panic!(
                "bad replacement damaged installed skin"
            ))
            .id,
            "default"
        );
        assert!(command(&mut v, &mut session, "skin-rm default").contains(&Effect::SkinsChanged));
        assert_eq!(selected(&mut v).unwrap(), PLACEHOLDER_ID);
    }
}

#[cfg(target_os = "none")]
pub(crate) mod device;
