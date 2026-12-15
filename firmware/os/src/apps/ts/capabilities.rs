//! Versioned services are independent of the binary loader ABI.
use super::peripherals::SERVICES as PERIPHERALS;
use crate::formats::manifest_json::{Spanned, Value};
use alloc::{format, string::String};

// Several functions can share a protocol version without sharing an ABI slot.
const SERVICES: &[&str] = &[
    "display",
    "display.waveform",
    "view",
    "view.unmount",
    "view.controls",
    "view.canvas",
    "view.widgets32",
    "storage",
    "app.string_arg",
    "app.rgb_arg",
    "photos.draw",
    "photos.list",
    "photos.remove",
];
// Use exactly the same identity gate for advertising and dispatching operations.
pub(super) fn album_access(id: &str) -> bool {
    id == "photo"
}
fn available(id: &str) -> impl Iterator<Item = &'static str> + '_ {
    SERVICES
        .iter()
        .copied()
        .chain(PERIPHERALS.iter().map(|service| service.name()))
        .filter(move |name| album_access(id) || !name.starts_with("photos."))
}
pub(crate) fn supports(id: &str, name: &str, version: u32) -> bool {
    version == 1 && available(id).any(|s| s == name)
}
// The console truncates at 158 bytes. Query one service at a time so the
// wire contract does not depend on the number of registered services.
fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
pub(crate) fn describe(id: &str, name: &str) -> Result<String, String> {
    if !valid(name) {
        return Err("invalid service name".into());
    }
    let version = u32::from(supports(id, name, 1));
    Ok(format!(
        "ts-capabilities {} {name}={version}",
        super::image::ABI_VERSION
    ))
}
pub(crate) fn validate(root: &Spanned, id: &str) -> Result<(), String> {
    for key in ["requires", "optional"] {
        let Some(field) = root.get(key) else { continue };
        let Value::Object(entries) = &field.value else {
            return Err(format!("{key} must be a service map"));
        };
        for (index, (name, version)) in entries.iter().enumerate() {
            if !valid(name) || entries[..index].iter().any(|(n, _)| n == name) {
                return Err(format!("invalid or repeated {key} service"));
            }
            let Value::Number(n) = version.value else {
                return Err(format!("invalid {key} version"));
            };
            if n < 1. || n > 65535. || n != (n as u16) as f64 {
                return Err(format!("invalid {key} version"));
            }
            if key == "requires" && !supports(id, name, n as u32) {
                return Err(format!("missing service {name} v{n}"));
            }
            if key == "optional" && root.get("requires").is_some_and(|v| v.get(name).is_some()) {
                return Err(format!(
                    "service {name} cannot be both required and optional"
                ));
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::manifest_json::parse;
    #[test]
    fn album_extension_is_not_a_grant() {
        let package: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/extensions/album/package.json"
        )))
        .unwrap();
        let operations = package["embedts"]["services"]["."].as_object().unwrap();
        assert_eq!(operations.len(), 3);
        for op in operations.values() {
            let name = op["service"].as_str().unwrap();
            let version = op["version"].as_u64().unwrap() as u32;
            assert!(supports("photo", name, version));
            assert!(!supports("photo", name, version + 1));
            for id in ["Photo", "photo-test", "another-app"] {
                assert!(!album_access(id));
                assert!(!supports(id, name, version));
                assert!(describe(id, name).unwrap().ends_with("=0"));
            }
        }
    }
    #[test]
    fn checks_versions_scope_and_optional_fallback() {
        let test = |s: &str| validate(&parse(s).unwrap(), "test");
        assert!(test(
            r#"{"requires":{"view":1,"view.unmount":1,"view.controls":1,"view.canvas":1,"view.widgets32":1}}"#
        )
        .is_ok());
        assert!(test(r#"{"requires":{"sensor.motion":1},"optional":{"future":2}}"#).is_ok());
        for bad in [
            r#"{"requires":{"input.wait":2}}"#,
            r#"{"requires":{"view.unmount":2}}"#,
            r#"{"requires":{"view.canvas":2}}"#,
            r#"{"requires":{"photos.draw":1}}"#,
            r#"{"optional":{"future":1.5}}"#,
            r#"{"requires":{"view":1},"optional":{"view":1}}"#,
        ] {
            assert!(test(bad).is_err(), "{bad}");
        }
        assert!(describe("photo", "photos.draw")
            .unwrap()
            .contains("photos.draw=1"));
        assert!(describe("test", "photos.draw")
            .unwrap()
            .ends_with("photos.draw=0"));
    }
}
