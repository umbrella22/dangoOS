//! Link the repository's compiled factory apps into the Recovery update image.
use serde_json::Value;
use std::{env, fs, path::PathBuf};

const FACTORY: &[&str] = &[
    "games/2048",
    "games/dino",
    "games/flappy",
    "games/snake",
    "tools/photo",
];

fn relative(path: &str) -> bool {
    !path.is_empty() && !path.starts_with('/') && !path.contains("..") && !path.contains('\\')
}

pub fn generate() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../apps/builtin");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut packages = String::from("&[\n");
    for app in FACTORY {
        let directory = root.join(app);
        let id = directory.file_name().unwrap().to_str().unwrap();
        let source = directory.join("launcher.json");
        println!("cargo:rerun-if-changed={}", source.display());
        let mut manifest: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
        assert_eq!(manifest["id"], id, "{app} launcher ID");
        let entry = manifest["entry"].as_str().unwrap();
        assert!(relative(entry), "{app} launcher entry");
        let entry = format!(
            "{}.etapp",
            entry
                .strip_suffix(".ts")
                .or_else(|| entry.strip_suffix(".tsx"))
                .expect("factory source entry must be TypeScript")
        );
        let icon = manifest["icon"].as_str().unwrap();
        assert!(relative(icon), "{app} launcher icon");
        let image = directory.join(&entry);
        let icon = directory.join(icon);
        println!("cargo:rerun-if-changed={}", image.display());
        println!("cargo:rerun-if-changed={}", icon.display());
        let encoded =
            fs::read(&image).unwrap_or_else(|error| panic!("{}: {error}", image.display()));
        assert!(
            encoded.starts_with(b"DGTSAOT\0\x04\0\0\0"),
            "{app} requires an ABI 4 image"
        );
        manifest["entry"] = Value::String(entry);
        let metadata = out.join(format!("{id}-launcher.json"));
        fs::write(&metadata, serde_json::to_vec(&manifest).unwrap()).unwrap();
        packages.push_str(&format!(
            "Package {{ id: {id:?}, manifest: include_str!({metadata:?}), image: include_bytes!({image:?}), icon: include_bytes!({icon:?}) }},\n",
        ));
    }
    packages.push_str("]\n");
    fs::write(out.join("builtin_apps.rs"), packages).unwrap();
}
