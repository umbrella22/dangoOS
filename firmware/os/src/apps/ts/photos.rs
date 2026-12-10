//! Album operations use the same application data directory as camera and USB.
use super::host::{arguments, count, invalid, text, unsigned_integer, HostError};
use alloc::{format, string::String, vec::Vec};
use app_host::image::{Format, Frame, FILE_MAX, PIXELS_MAX};
use fs::{Errno, Kind, Vfs};
use serde_json::Value;

const MAX_DEPTH: usize = 12;

fn image_extension(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["jpg", "jpeg", "png", "bin"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

fn clean_part(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('.') && !s.contains(['/', '\\', '\0'])
}

fn relative(path: &str, max: usize) -> Result<&str, HostError> {
    if path.split('/').count() > max || !path.split('/').all(clean_part) {
        return Err(invalid("unsafe photo path"));
    }
    Ok(path)
}

fn scan(
    vfs: &mut Vfs,
    root: &str,
    prefix: &str,
    depth: usize,
    result: &mut Vec<String>,
) -> Result<(), Errno> {
    let entries = match vfs.read_dir(&format!("{root}/{prefix}")) {
        Ok(entries) => entries,
        Err(Errno::NOENT) if depth == 0 => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        if !clean_part(&entry.name) {
            continue;
        }
        let name = format!("{prefix}{}", entry.name);
        if entry.meta.kind == Kind::Dir {
            if depth < MAX_DEPTH {
                scan(vfs, root, &format!("{name}/"), depth + 1, result)?;
            }
        } else if image_extension(&name) {
            result.push(name);
        }
    }
    Ok(())
}

fn album_root(data_root: &str, dir: &str) -> Result<String, HostError> {
    Ok(format!("{data_root}/{}", relative(dir, MAX_DEPTH)?))
}

fn photo_path(root: &str, name: &str) -> Result<String, HostError> {
    if !image_extension(name) {
        return Err(invalid("unsupported photo extension"));
    }
    Ok(format!("{root}/{}", relative(name, MAX_DEPTH + 1)?))
}

pub(super) fn list(vfs: &mut Vfs, data_root: &str, args: &str) -> Result<Value, HostError> {
    let args = arguments(args)?;
    count(&args, 1)?;
    let root = album_root(data_root, text(&args[0])?)?;
    let mut names = Vec::new();
    scan(vfs, &root, "", 0, &mut names)
        .map_err(|error| HostError::new(error.0, format!("photo list: {error}")))?;
    // NAND LittleFS does not record file times. Camera numbers sort by sequence.
    names.sort_unstable();
    Ok(serde_json::json!(names))
}

pub(super) fn remove(vfs: &mut Vfs, data_root: &str, args: &str) -> Result<Value, HostError> {
    let args = arguments(args)?;
    count(&args, 2)?;
    let root = album_root(data_root, text(&args[0])?)?;
    let path = photo_path(&root, text(&args[1])?)?;
    Ok(Value::Bool(
        vfs.stat(&path).is_ok_and(|m| m.kind == Kind::File) && vfs.unlink(&path).is_ok(),
    ))
}

pub(super) struct Draw {
    path: String,
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
}

impl Draw {
    pub(super) fn parse(data_root: &str, args: &str) -> Result<Self, HostError> {
        use crate::services::display::geometry::{HEIGHT, WIDTH};
        let args = arguments(args)?;
        count(&args, 6)?;
        let root = album_root(data_root, text(&args[0])?)?;
        let path = photo_path(&root, text(&args[1])?)?;
        let coord = |v: &Value| {
            unsigned_integer(v)
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| invalid("invalid photo bounds"))
        };
        let (x, y, w, h) = (
            coord(&args[2])?,
            coord(&args[3])?,
            coord(&args[4])?,
            coord(&args[5])?,
        );
        if w == 0
            || h == 0
            || usize::from(x) + usize::from(w) > WIDTH
            || usize::from(y) + usize::from(h) > HEIGHT
        {
            return Err(invalid("photo bounds exceed screen"));
        }
        Ok(Self {
            path,
            x: x.into(),
            y: y.into(),
            width: w,
            height: h,
        })
    }

    pub(super) fn read(&self, vfs: &mut Vfs) -> Result<Vec<u8>, Errno> {
        let info = vfs.stat(&self.path)?;
        if info.kind != Kind::File || info.size == 0 || info.size as usize > FILE_MAX {
            return Err(Errno::INVAL);
        }
        vfs.read_file_exact(&self.path, info.size as usize)
    }

    pub(super) fn decode(&self, bytes: Vec<u8>) -> Result<Frame, i32> {
        fit(bytes, self.width, self.height)
    }
}

fn decode(bytes: Vec<u8>) -> Result<Frame, i32> {
    if bytes.starts_with(&[0x19]) {
        // LVGL v9 uncompressed RGB565 image header, including padded rows.
        let invalid = app_host::esp_err::INVALID_ARG;
        let header = bytes.get(..12).ok_or(invalid)?;
        let field = |offset| u16::from_le_bytes([header[offset], header[offset + 1]]);
        let (width, height, stride) = (field(4), field(6), usize::from(field(8)));
        let packed = usize::from(width) * 2;
        let size = stride.checked_mul(usize::from(height)).ok_or(invalid)?;
        if header[1] != 0x12
            || field(2) != 0
            || width == 0
            || height == 0
            || usize::from(width) * usize::from(height) > PIXELS_MAX
            || stride < packed
            || bytes.len() - 12 != size
        {
            return Err(invalid);
        }
        let mut pixels = app_host::graphics::buffer(packed * usize::from(height))?;
        for (dest, row) in pixels
            .chunks_exact_mut(packed)
            .zip(bytes[12..].chunks_exact(stride))
        {
            dest.copy_from_slice(&row[..packed]);
        }
        Frame::raw(width, height, Format::Rgb565, pixels)
    } else if bytes.starts_with(b"\xff\xd8") {
        let (width, height) = app_host::jpeg::dimensions(&bytes)?;
        Frame::raw(width, height, Format::Jpeg, bytes)
    } else {
        Frame::decode(&bytes)
    }
}

fn fit(bytes: Vec<u8>, width: u16, height: u16) -> Result<Frame, i32> {
    let frame = decode(bytes)?;
    let scale_w = u32::from(width) * u32::from(frame.height);
    let scale_h = u32::from(height) * u32::from(frame.width);
    let (w, h) = if scale_w < scale_h {
        (width, (scale_w / u32::from(frame.width)).max(1) as u16)
    } else {
        ((scale_h / u32::from(frame.height)).max(1) as u16, height)
    };
    frame.resize(w, h, Format::Rgb565, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use fs::{Fs, Geometry, RamDevice};

    const ROOT: &str = "/data/appdata/photo";
    #[test]
    fn album_lists_nested_files_and_removes_only_the_selected_photo() {
        let mut vfs = Vfs::new();
        let geometry = Geometry::flash(24);
        vfs.mount(
            "data",
            Fs::format(Box::new(RamDevice::new(4096, 24)), geometry).unwrap(),
        );
        assert_eq!(
            list(&mut vfs, ROOT, r#"["photos"]"#).unwrap(),
            serde_json::json!([])
        );
        vfs.create_dir_all(&format!("{ROOT}/photos/nested"))
            .unwrap();
        for name in ["a.jpg", "nested/b.PNG", ".camera-pending", "ignored.txt"] {
            vfs.write_file(&format!("{ROOT}/photos/{name}"), b"fixture")
                .unwrap();
        }
        assert_eq!(
            list(&mut vfs, ROOT, r#"["photos"]"#).unwrap(),
            serde_json::json!(["a.jpg", "nested/b.PNG"])
        );
        assert!(remove(&mut vfs, ROOT, r#"["photos","../saved.jpg"]"#).is_err());
        assert_eq!(
            remove(&mut vfs, ROOT, r#"["photos","nested/b.PNG"]"#).unwrap(),
            true
        );
        assert_eq!(
            list(&mut vfs, ROOT, r#"["photos"]"#).unwrap(),
            serde_json::json!(["a.jpg"])
        );

        let draw = Draw::parse(ROOT, r#"["photos","a.jpg",12.0,54.0,141.0,116.0]"#).unwrap();
        assert_eq!(
            (draw.x, draw.y, draw.width, draw.height),
            (12, 54, 141, 116)
        );
        assert!(draw.decode(draw.read(&mut vfs).unwrap()).is_err());
        assert!(Draw::parse(ROOT, r#"["photos","a.jpg",470,0,100,80]"#).is_err());
    }

    #[test]
    fn draw_accepts_camera_jpeg_png_and_lvgl_bin_and_rejects_bad_input() {
        const JPEG: &[u8] = include_bytes!("../../../tests/fixtures/photos/orientation.jpg");
        const PNG: &[u8] = include_bytes!("../../../tests/fixtures/photos/alpha.png");
        const BIN: &[u8] = include_bytes!("../../../tests/fixtures/photos/orientation-rgb565.bin");
        for bytes in [JPEG, PNG, BIN] {
            let frame = fit(bytes.to_vec(), 96, 96).unwrap();
            assert!(frame.width == 96 || frame.height == 96);
            assert!(frame.pixels.iter().any(|byte| *byte != 0));
        }
        assert!(fit(BIN[..100].to_vec(), 96, 96).is_err());
    }
}
