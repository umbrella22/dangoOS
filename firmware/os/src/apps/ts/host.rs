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
#[cfg(target_os = "none")]
pub(super) fn output<T>(result: Result<T, i32>) -> Result<T, HostError> {
    result.map_err(|code| HostError::new(code, "service rejected output request"))
}

#[cfg(target_os = "none")]
pub(super) fn ui_command(
    operation: &str,
    args: String,
    root: &str,
) -> Result<app_host::ui::UiCommand, HostError> {
    let op = operation
        .strip_prefix("ui.")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("UI operation required"))?;
    if matches!(op, "batch" | "batch_commit") {
        if args.len() > app_host::ui::BATCH_BYTES_MAX {
            return Err(invalid("UI batch exceeds its byte contract"));
        }
        // Decode the bounded batch on the UI owner.
    } else {
        let _: Vec<Value> = arguments(&args)?;
    }
    Ok(app_host::ui::UiCommand {
        op: op.into(),
        args,
        bytes: Vec::new(),
        root: root.into(),
    })
}

fn storage_path(root: &str, value: &Value) -> Result<String, HostError> {
    let path = text(value)?;
    if path.contains('\0') {
        return Err(invalid("file path contains NUL"));
    }
    Ok(if path.starts_with('/') {
        path.into()
    } else {
        format!("{root}/{path}")
    })
}
fn stat_json(meta: fs::Metadata) -> Value {
    json!({"type":if meta.kind==fs::Kind::Dir {"dir"} else {"file"},"size":meta.size})
}

pub(super) fn storage(
    vfs: &mut fs::Vfs,
    root: &str,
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
    let path = storage_path(root, &a[0])?;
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
                let to = storage_path(root, &a[1]).map_err(|_| fs::Errno::INVAL)?;
                vfs.rename(&path, &to)?;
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

    fn storage_call(
        vfs: &mut fs::Vfs,
        operation: &str,
        args: Value,
        limit: usize,
    ) -> Result<String, HostError> {
        storage(
            vfs,
            "/data/appdata/test",
            operation,
            &args.to_string(),
            limit,
        )
    }

    #[test]
    fn storage_preserves_unicode_and_nul_content_and_enforces_reply_size() {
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
