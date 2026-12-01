//! Camera captures are serialized by the camera task. Publish a completed JPEG
//! under the next available album name in the same VFS operation that checks it.
use super::image;
use alloc::{format, string::String};
use core::sync::atomic::{AtomicU32, Ordering};
use fs::{global, Errno, OpenFlags, Vfs};

const ROOT: &str = "/data/appdata/photo/photos";
const PENDING: &str = "/data/appdata/photo/photos/.camera-pending";
const STORAGE: &str = "photo-storage";

fn publish(vfs: &mut Vfs) -> Result<String, Errno> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let start = NEXT.load(Ordering::Relaxed);
    for index in (start..=u32::MAX).chain(1..start) {
        let path = format!("{ROOT}/camera-{index:06}.jpg");
        match vfs.stat(&path) {
            Ok(_) => continue,
            Err(Errno::NOENT) => {
                vfs.rename(PENDING, &path)?;
                NEXT.store(index.wrapping_add(1).max(1), Ordering::Relaxed);
                return Ok(path);
            }
            Err(error) => return Err(error),
        }
    }
    Err(Errno::NOSPC)
}

pub(super) fn save(
    source: &[u8],
    width: u16,
    height: u16,
    mirror: bool,
    quality: u8,
) -> Result<String, &'static str> {
    let fd = global::with(|vfs| {
        vfs.create_dir_all(ROOT)?;
        // Truncate any incomplete capture left by a reset.
        vfs.open(PENDING, OpenFlags::WRITE)
    })
    .map_err(|_| STORAGE)?;
    // Release the VFS lock between writes, including all pixel conversion and DCT work.
    let encoded = image::encode_jpeg(source, width, height, mirror, quality, &mut |chunk| {
        global::with(|vfs| {
            if vfs.write(fd, chunk)? == chunk.len() {
                Ok(())
            } else {
                Err(Errno::NOSPC)
            }
        })
        .map_err(|_| ())
    });
    global::with(|vfs| {
        let closed = vfs.close(fd).map_err(|_| STORAGE);
        let result = encoded
            .and(closed)
            .and_then(|_| publish(vfs).map_err(|_| STORAGE));
        if result.is_err() {
            let _ = vfs.unlink(PENDING);
        }
        Ok(result)
    })
    .map_err(|_| STORAGE)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{boxed::Box, vec::Vec};
    use fs::{Fs, Geometry, RamDevice};

    #[test]
    fn disk_full_and_interrupted_capture_preserve_album_and_allow_retry() {
        let geometry = Geometry::flash(12);
        let device = RamDevice::new(geometry.block_size, geometry.block_count);
        let mut vfs = Vfs::new();
        vfs.mount("data", Fs::format(Box::new(device), geometry).unwrap());
        vfs.create_dir_all(ROOT).unwrap();
        let existing = format!("{ROOT}/camera-000001.jpg");
        vfs.write_file(&existing, b"existing photo").unwrap();
        vfs.write_file(PENDING, &[0xee; 2048]).unwrap();
        global::install(vfs);

        let width = 256u16;
        let source: Vec<u8> = (0..usize::from(width).pow(2) * 2)
            .map(|i| (i * 73 + i / 7) as u8)
            .collect();
        assert_eq!(save(&source, width, width, false, 100), Err(STORAGE));
        let next = format!("{ROOT}/camera-000002.jpg");
        global::with(|vfs| {
            assert_eq!(vfs.open_files(), 0);
            assert_eq!(vfs.stat(PENDING), Err(Errno::NOENT));
            assert_eq!(vfs.stat(&next), Err(Errno::NOENT));
            assert_eq!(vfs.read_file(&existing)?, b"existing photo");
            Ok(())
        })
        .unwrap();
        assert_eq!(save(&source[..4], 2, 1, true, 85).unwrap(), next);
        global::with(|vfs| {
            let bytes = vfs.read_file(&next)?;
            let mut expected = Vec::new();
            image::encode_jpeg(&source[..4], 2, 1, true, 85, &mut |c| {
                expected.extend_from_slice(c);
                Ok(())
            })
            .unwrap();
            assert_eq!(expected, bytes);
            assert_eq!(app_host::jpeg::dimensions(&bytes).unwrap(), (2, 1));
            assert_eq!(vfs.open_files(), 0);
            assert_eq!(vfs.stat(PENDING), Err(Errno::NOENT));
            Ok(())
        })
        .unwrap();
        global::install(Vfs::new());
    }
}
