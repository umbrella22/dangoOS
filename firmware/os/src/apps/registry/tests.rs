//! Application manifest, precedence and icon regression cases.
use super::icons::scale_to_box;
use super::*;
use crate::apps::ts::image::TEST_IMAGE;
use ::fs::{Fs, Geometry, RamDevice, Vfs};
use alloc::{boxed::Box, format, string::String, vec::Vec};

fn vfs() -> Vfs {
    let mut v = Vfs::new();
    for (name, blocks) in [("system", 64), ("data", 64)] {
        let fs = Fs::mount_or_format(
            Box::new(RamDevice::new(4096, blocks)),
            Geometry::flash(blocks),
        )
        .unwrap()
        .0;
        v.mount(name, fs);
    }
    v
}

fn put(v: &mut Vfs, path: &str, data: &str) {
    let dir = path.rsplit_once('/').unwrap().0;
    v.create_dir_all(dir).unwrap();
    v.write_file(path, data.as_bytes()).unwrap();
}

fn manifest(id: &str, extra: &str) -> String {
    format!(r#"{{"schema_version":1,"id":"{id}","entry":"scripts/main.etapp"{extra}}}"#)
}

#[test]
fn manifests_follow_the_official_rules() {
    let ok = parse_manifest(
        r#"{"schema_version":1,"id":"dino","entry":"scripts/dino.etapp","display_name":"Dino",
                "icon":"assets/icon.jpg","args":{ "a" : [1] },"order":10,"visible":true}"#,
        "dino",
    )
    .unwrap();
    assert_eq!(ok.display_name.as_deref(), Some("Dino"));
    assert_eq!(ok.args_json, r#"{ "a" : [1] }"#);
    assert_eq!((ok.order, ok.visible), (10, true));
    let min = parse_manifest(&manifest("x", ""), "x").unwrap();
    assert_eq!(
        (min.args_json.as_str(), min.order, min.visible, min.icon),
        ("{}", 0, true, None)
    );
    for (bad, dir) in [
        (manifest("x", ""), "y"),
        (
            manifest("x", "").replace("\"schema_version\":1", "\"schema_version\":2"),
            "x",
        ),
        (
            manifest("x", "").replace("\"schema_version\":1", "\"schema_version\":1.5"),
            "x",
        ),
        (
            manifest("x", "").replace("scripts/main.etapp", "/abs.etapp"),
            "x",
        ),
        (
            manifest("x", "").replace("scripts/main.etapp", "../up.etapp"),
            "x",
        ),
        (
            manifest("x", "").replace("scripts/main.etapp", "main.py"),
            "x",
        ),
        (manifest("x", r#","icon":"a.png""#), "x"),
        (manifest("x", r#","display_name":"""#), "x"),
        (manifest("x", r#","args":[]"#), "x"),
        (manifest("x", r#","order":1.5"#), "x"),
        (manifest("x", r#","visible":1"#), "x"),
        (manifest("a b", ""), "a b"),
        ("[]".into(), "x"),
        ("{".into(), "x"),
    ] {
        assert!(parse_manifest(&bad, dir).is_err(), "{bad}");
    }
    assert!(id_is_valid(&"a".repeat(63)) && !id_is_valid(&"a".repeat(64)));
}

fn app(v: &mut Vfs, root: &str, id: &str, extra: &str, image: &[u8]) {
    let dir = format!("/{root}/apps/{id}");
    put(v, &format!("{dir}/launcher.json"), &manifest(id, extra));
    v.create_dir_all(&format!("{dir}/scripts")).unwrap();
    v.write_file(&format!("{dir}/scripts/main.etapp"), image)
        .unwrap();
}

#[test]
fn scan_merges_roots_with_shadowing_and_order() {
    let mut v = vfs();
    app(
        &mut v,
        "system",
        "dino",
        r#","display_name":"Dino","order":10"#,
        TEST_IMAGE,
    );
    app(&mut v, "system", "album", r#","order":12"#, TEST_IMAGE);
    app(
        &mut v,
        "system",
        "hidden",
        r#","visible":false"#,
        TEST_IMAGE,
    );
    put(
        &mut v,
        "/system/apps/broken/launcher.json",
        &manifest("other", ""),
    );
    put(
        &mut v,
        "/system/apps/noentry/launcher.json",
        &manifest("noentry", ""),
    );
    app(
        &mut v,
        "data",
        "dino",
        r#","display_name":"Dino 2","order":10"#,
        TEST_IMAGE,
    );
    app(&mut v, "data", "oled", r#","order":-1"#, TEST_IMAGE);
    v.create_dir_all("/data/apps/.incoming/x").unwrap();

    let mut logs = Vec::new();
    let reg = Registry::scan(&mut v, &mut IconCache::new(), &mut |l| {
        logs.push(String::from(l))
    });
    let ids: Vec<&str> = reg.apps.iter().map(|a| a.app.id.as_str()).collect();
    assert_eq!(ids, ["oled", "dino", "album"], "{logs:?}");
    let dino = &reg.apps[reg.find("dino").unwrap()];
    assert_eq!((dino.title.as_str(), dino.origin), ("Dino 2", Origin::Data));
    assert_eq!(dino.app.entry, "/data/apps/dino/scripts/main.etapp");
    for needle in ["dino in /system/apps is shadowed", "broken", "noentry"] {
        assert!(
            logs.iter().any(|l| l.contains(needle)),
            "{needle}: {logs:?}"
        );
    }
    assert!(!logs.iter().any(|l| l.contains("hidden")), "{logs:?}");
}

#[test]
fn main_only_upgrade_uses_factory_apps_and_keeps_installed_data() {
    let mut v = vfs();
    for (root, id) in [("system", "2048"), ("data", "photo"), ("data", "custom")] {
        let dir = format!("/{root}/apps/{id}");
        let lua = manifest(id, "").replace("main.etapp", "main.lua");
        put(&mut v, &format!("{dir}/launcher.json"), &lua);
        put(&mut v, &format!("{dir}/scripts/main.lua"), "return 42");
    }
    put(
        &mut v,
        "/data/appdata/photo/photos/test.jpg",
        "original photo",
    );
    app(&mut v, "data", "dino", "", b"corrupt");
    app(
        &mut v,
        "data",
        "snake",
        r#","display_name":"My Snake""#,
        TEST_IMAGE,
    );

    let mut icons = IconCache::new();
    let reg = Registry::scan_with_factory(&mut v, &mut icons, &mut |_| {});
    assert_eq!(reg.apps.len(), 5);
    for id in ["2048", "dino", "flappy", "photo", "snake"] {
        let entry = &reg.apps[reg.find(id).unwrap()];
        if id == "snake" {
            assert_eq!(entry.origin, Origin::Data);
            assert_eq!(entry.title, "My Snake");
        } else {
            assert_eq!(entry.origin, Origin::System);
            assert!(entry.icon.is_some());
            let image = builtin::entry_bytes(&entry.app).unwrap();
            crate::apps::ts::image::validate(image).unwrap();
        }
    }
    assert_eq!(
        v.read_file("/data/apps/photo/scripts/main.lua").unwrap(),
        b"return 42"
    );
    assert_eq!(
        v.read_file("/data/appdata/photo/photos/test.jpg").unwrap(),
        b"original photo"
    );
    assert!(reg.find("custom").is_none());

    v.remove_tree("/data/apps/snake").unwrap();
    let fallback = Registry::scan_with_factory(&mut v, &mut icons, &mut |_| {});
    assert_eq!(
        fallback.apps[fallback.find("snake").unwrap()].origin,
        Origin::System
    );
}

#[test]
fn rejected_formats_are_absent_from_the_launcher() {
    let mut v = vfs();
    for (id, extension) in [("lua", "lua"), ("legacy", "s31app"), ("bytecode", "etb")] {
        let launcher = manifest(id, "").replace("main.etapp", &format!("main.{extension}"));
        let dir = format!("/data/apps/{id}");
        put(&mut v, &format!("{dir}/launcher.json"), &launcher);
        v.create_dir_all(&format!("{dir}/scripts")).unwrap();
        v.write_file(&format!("{dir}/scripts/main.{extension}"), TEST_IMAGE)
            .unwrap();
    }
    let mut previous = *TEST_IMAGE;
    previous[8] = 2;
    app(&mut v, "data", "old-abi", "", &previous);
    app(&mut v, "data", "native", "", TEST_IMAGE);
    let registry = Registry::scan(&mut v, &mut IconCache::new(), &mut |_| {});
    assert_eq!(registry.apps.len(), 1);
    assert!(registry.find("native").is_some());
}

#[test]
fn icons_scale_into_the_box_and_are_cached() {
    let img = app_host::jpeg::Rgb888 {
        width: 48,
        height: 24,
        pixels: alloc::vec![255; 48 * 24 * 3],
    };
    let i = scale_to_box(&img);
    assert_eq!((i.width, i.height, i.rgb565.len()), (96, 48, 96 * 48 * 2));
    assert_eq!(&i.rgb565[..2], &[0xFF, 0xFF]);
    let big = app_host::jpeg::Rgb888 {
        width: 200,
        height: 100,
        pixels: alloc::vec![0; 200 * 100 * 3],
    };
    let b = scale_to_box(&big);
    assert_eq!((b.width, b.height), (96, 48));
    let mut cache = IconCache::new();
    let a = cache
        .get(include_bytes!(
            "../../../../../apps/builtin/games/snake/assets/icon.jpg"
        ))
        .unwrap();
    let again = cache
        .get(include_bytes!(
            "../../../../../apps/builtin/games/snake/assets/icon.jpg"
        ))
        .unwrap();
    assert!(alloc::sync::Arc::ptr_eq(&a, &again));
    let old = alloc::sync::Arc::downgrade(&a);
    drop((a, again));
    assert!(old.upgrade().is_none());
    assert!(cache.get(b"nope").is_none());
}
