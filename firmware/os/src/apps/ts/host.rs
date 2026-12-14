//! JSON service requests exposed to native applications.
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use app_host::esp_err;
use serde_json::{json, Value};

#[derive(Debug)]
pub(super) struct HostError {
    pub(super) code: i32,
    #[cfg_attr(test, allow(dead_code))]
    pub(super) message: String,
}

impl HostError {
    pub(super) fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub(super) fn invalid(message: &str) -> HostError {
    HostError::new(esp_err::INVALID_ARG, message)
}
pub(super) fn arguments(text: &str) -> Result<Vec<Value>, HostError> {
    serde_json::from_str::<Vec<Value>>(text)
        .map_err(|_| invalid("host arguments must be a JSON array"))
}
pub(super) fn count(args: &[Value], n: usize) -> Result<(), HostError> {
    if args.len() == n {
        Ok(())
    } else {
        Err(invalid("wrong number of host arguments"))
    }
}
pub(super) fn text(value: &Value) -> Result<&str, HostError> {
    value.as_str().ok_or_else(|| invalid("string required"))
}

pub(super) fn unsigned_integer(value: &Value) -> Option<u32> {
    // JSON allows whole numbers in either integer or decimal notation.
    let number = value.as_f64()?;
    let integer = number as u32;
    (number == f64::from(integer)).then_some(integer)
}

pub(super) fn button_pressed(hardware: &app_host::HardwareSnapshot, pin: u32) -> bool {
    match pin {
        7 => hardware.onboard.ready != 0 && hardware.onboard.pressed[0] != 0,
        61 => hardware.onboard.ready != 0 && hardware.onboard.pressed[1] != 0,
        _ if hardware.valid & (1 << 6) != 0 => hardware
            .button_pins
            .iter()
            .position(|&gpio| u32::try_from(gpio) == Ok(pin))
            .is_some_and(|key| hardware.button_pressed[key] != 0),
        _ => false,
    }
}

pub(super) fn rgb_argument(value: &Value) -> Option<u32> {
    ["r", "g", "b"].into_iter().try_fold(0, |rgb, component| {
        let channel = value[component].as_f64()? as u8;
        Some((rgb << 8) | u32::from(channel))
    })
}
#[cfg(target_os = "none")]
pub(super) fn output<T>(result: Result<T, i32>) -> Result<T, HostError> {
    result.map_err(|code| HostError::new(code, "service rejected output request"))
}

// The VFS normalizes `..` across mount boundaries. Reject it before joining,
// on *both* sides of a rename. Only the host selects the package directory.
fn storage_path(
    root: &str,
    assets: Option<&str>,
    value: &Value,
    read_only: bool,
) -> Result<String, HostError> {
    let path = text(value)?;
    let (base, relative) = match path.strip_prefix("asset:") {
        Some(name) if read_only => (
            assets.ok_or_else(|| invalid("package assets unavailable"))?,
            name,
        ),
        Some(_) => return Err(invalid("package assets are read-only")),
        None => (root, path),
    };
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains(['\0', '\\', ':'])
        || relative.split('/').any(|part| part == "..")
    {
        return Err(invalid("expected a relative application path"));
    }
    // Never let a mutating operation address the data directory itself.
    if !read_only && relative.split('/').all(|part| matches!(part, "" | ".")) {
        return Err(invalid("expected a child of the data directory"));
    }
    Ok(format!("{base}/{relative}"))
}
fn stat_json(meta: fs::Metadata) -> Value {
    json!({"type":if meta.kind==fs::Kind::Dir {"dir"} else {"file"},"size":meta.size})
}

pub(super) fn storage(
    vfs: &mut fs::Vfs,
    root: &str,
    assets: Option<&str>,
    operation: &str,
    args: &str,
    reply_bytes: usize,
) -> Result<String, HostError> {
    let a = arguments(args)?;
    count(
        &a,
        match operation {
            "storage.rename" | "storage.write_text" => 2,
            _ => 1,
        },
    )?;
    let read_only = matches!(
        operation,
        "storage.exists" | "storage.stat" | "storage.list" | "storage.read_text"
    );
    let path = storage_path(root, assets, &a[0], read_only)?;
    let destination = if operation == "storage.rename" {
        Some(storage_path(root, None, &a[1], false)?)
    } else {
        None
    };
    let result = (|| -> Result<String, fs::Errno> {
        let value = match operation {
            "storage.exists" => match vfs.stat(&path) {
                Ok(_) => json!(true),
                Err(fs::Errno::NOENT | fs::Errno::NOTDIR) => json!(false),
                Err(e) => return Err(e),
            },
            "storage.stat" => stat_json(vfs.stat(&path)?),
            "storage.mkdir" => {
                vfs.create_dir_all(&path)?;
                Value::Null
            }
            "storage.list" => Value::Array(
                vfs.read_dir(&path)?
                    .into_iter()
                    .map(|e| {
                        let mut m = stat_json(e.meta);
                        m["name"] = json!(e.name);
                        m
                    })
                    .collect(),
            ),
            "storage.read_text" => {
                let meta = vfs.stat(&path)?;
                if meta.kind != fs::Kind::File {
                    return Err(fs::Errno::ISDIR);
                }
                if meta.size as usize > reply_bytes.saturating_sub(2) {
                    return Err(fs::Errno::FBIG);
                }
                let text =
                    String::from_utf8(vfs.read_file(&path)?).map_err(|_| fs::Errno::CORRUPT)?;
                let encoded_size = text.bytes().fold(2usize, |n, b| {
                    n.saturating_add(match b {
                        b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
                        0..=31 => 6,
                        _ => 1,
                    })
                });
                if encoded_size > reply_bytes {
                    return Err(fs::Errno::FBIG);
                }
                json!(text)
            }
            "storage.write_text" => {
                let value = a[1].as_str().ok_or(fs::Errno::INVAL)?;
                vfs.write_file(&path, value.as_bytes())?;
                Value::Null
            }
            "storage.remove" => {
                vfs.unlink(&path)?;
                Value::Null
            }
            "storage.rmdir" => {
                vfs.rmdir(&path)?;
                Value::Null
            }
            "storage.rename" => {
                vfs.rename(&path, destination.as_deref().ok_or(fs::Errno::INVAL)?)?;
                Value::Null
            }
            _ => return Err(fs::Errno::INVAL),
        };
        Ok(value.to_string())
    })();
    let reply =
        result.map_err(|e| HostError::new(e.0, format!("{} {}: {}", operation, path, e)))?;
    if reply.len() > reply_bytes {
        return Err(HostError::new(
            fs::Errno::FBIG.0,
            "storage reply exceeds transport budget",
        ));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;

    #[test]
    fn native_number_accepts_integral_json_numbers_in_u32_range() {
        let args = arguments(r#"[8,8.0,8e0,4294967295.0,8.125,-1.0,4294967296.0,"8"]"#).unwrap();
        assert_eq!(
            args.iter().map(unsigned_integer).collect::<Vec<_>>(),
            [
                Some(8),
                Some(8),
                Some(8),
                Some(u32::MAX),
                None,
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn gpio_reads_only_sampled_onboard_and_slot_keys() {
        let mut snapshot = app_host::HardwareSnapshot {
            button_pins: [10, 11],
            button_pressed: [1, 0],
            ..Default::default()
        };
        snapshot.onboard.pressed = [0, 1];
        assert!(!button_pressed(&snapshot, 10));
        assert!(!button_pressed(&snapshot, 61));
        snapshot.valid |= 1 << 6;
        snapshot.onboard.ready = 1;
        assert!(button_pressed(&snapshot, 10));
        assert!(!button_pressed(&snapshot, 11));
        assert!(!button_pressed(&snapshot, 7));
        assert!(button_pressed(&snapshot, 61));
        assert!(!button_pressed(&snapshot, 25));
    }

    #[test]
    fn rgb_argument_packs_legacy_color_channels() {
        assert_eq!(
            rgb_argument(&json!({"r": 280.5, "g": 43.5, "b": -7.0})),
            Some(0xff2b00)
        );
        assert_eq!(rgb_argument(&json!({"r": 20, "g": 40})), None);
    }

    fn storage_call(
        vfs: &mut fs::Vfs,
        operation: &str,
        args: Value,
        limit: usize,
    ) -> Result<String, HostError> {
        storage(
            vfs,
            "/data/appdata/test",
            Some("/data/apps/test"),
            operation,
            &args.to_string(),
            limit,
        )
    }

    fn storage_disk() -> fs::Vfs {
        let mut vfs = fs::Vfs::new();
        vfs.mount(
            "data",
            fs::Fs::mount_or_format(
                Box::new(fs::RamDevice::new(4096, 32)),
                fs::Geometry::flash(32),
            )
            .unwrap()
            .0,
        );
        vfs.create_dir_all("/data/appdata/test").unwrap();
        vfs
    }
    #[test]
    fn data_is_private_and_asset_paths_are_read_only() {
        let mut v = storage_disk();
        v.create_dir_all("/data/apps/test").unwrap();
        v.write_file("/data/apps/test/sample", b"asset").unwrap();
        v.write_file("/data/appdata/test/source", b"save").unwrap();
        assert_eq!(
            storage_call(&mut v, "storage.read_text", json!(["asset:sample"]), 128).unwrap(),
            "\"asset\""
        );
        for path in [
            "/data/settings/foo",
            "../other",
            "dir//../x",
            "asset:../foo",
            "asset:/etc",
            "x\\y",
        ] {
            assert!(storage_call(&mut v, "storage.exists", json!([path]), 128).is_err());
        }
        for path in ["/other", "../outside", "asset:sample", "./.", ""] {
            assert!(storage_call(&mut v, "storage.write_text", json!([path, "bad"]), 128).is_err());
            assert!(storage_call(&mut v, "storage.rename", json!(["source", path]), 128).is_err());
            assert!(storage_call(&mut v, "storage.rename", json!([path, "target"]), 128).is_err());
        }
        assert_eq!(v.read_file("/data/appdata/test/source").unwrap(), b"save");
        assert_eq!(v.read_file("/data/apps/test/sample").unwrap(), b"asset");
    }
    #[test]
    fn storage_preserves_unicode_and_nul_content_and_enforces_reply_size() {
        let mut vfs = storage_disk();
        storage_call(
            &mut vfs,
            "storage.write_text",
            json!(["团子.txt", "团子\0\n"]),
            1024,
        )
        .unwrap();
        assert_eq!(
            storage_call(&mut vfs, "storage.read_text", json!(["团子.txt"]), 1024).unwrap(),
            json!("团子\0\n").to_string()
        );
        assert_eq!(
            storage_call(&mut vfs, "storage.stat", json!(["missing"]), 1024)
                .unwrap_err()
                .code,
            fs::Errno::NOENT.0
        );
        assert_eq!(
            storage_call(&mut vfs, "storage.stat", json!(["bad\0path"]), 1024)
                .unwrap_err()
                .code,
            esp_err::INVALID_ARG
        );
        vfs.write_file("/data/appdata/test/plain", b"12345678")
            .unwrap();
        assert_eq!(
            storage_call(&mut vfs, "storage.read_text", json!(["plain"]), 10).unwrap(),
            "\"12345678\""
        );
        vfs.write_file("/data/appdata/test/escape", &[0, 0])
            .unwrap();
        assert_eq!(
            storage_call(&mut vfs, "storage.read_text", json!(["escape"]), 10)
                .unwrap_err()
                .code,
            fs::Errno::FBIG.0
        );
        // The text response ceiling does not impose a six-times-smaller file rule.
        assert_eq!(
            vfs.read_file("/data/appdata/test/plain").unwrap(),
            b"12345678"
        );
    }
}
