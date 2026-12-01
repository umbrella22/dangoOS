//! The transient reply and tool context share a 2 MiB logical littlefs volume.
use crate::platform::runtime::buffers::ExternalBytes;
use alloc::{boxed::Box, vec::Vec};
use core::ops::Range;
use fs::{BlockDevice, Errno, Fs, Geometry, Vfs};

const GEOMETRY: Geometry = Geometry::flash(512);
const BLOCK_BYTES: usize = GEOMETRY.block_size as usize;

pub(super) fn mount() -> Result<Vfs, Errno> {
    let volume = Fs::format(Box::new(ScratchDevice::new()?), GEOMETRY)?;
    let mut v = Vfs::new();
    v.mount("data", volume);
    Ok(v)
}

struct ScratchDevice {
    // An empty slot represents an entire erased sector.
    blocks: Vec<Option<ExternalBytes>>,
}

impl ScratchDevice {
    fn new() -> Result<Self, Errno> {
        let mut blocks = Vec::new();
        let count = GEOMETRY.block_count as usize;
        blocks.try_reserve_exact(count).map_err(|_| Errno::NOMEM)?;
        blocks.resize_with(count, || None);
        Ok(Self { blocks })
    }

    fn range(off: u32, len: usize) -> Result<Range<usize>, Errno> {
        let start = off as usize;
        let end = start
            .checked_add(len)
            .filter(|&end| end <= BLOCK_BYTES)
            .ok_or(Errno::IO)?;
        Ok(start..end)
    }
}

impl BlockDevice for ScratchDevice {
    fn read(&mut self, block: u32, off: u32, out: &mut [u8]) -> Result<(), Errno> {
        let range = Self::range(off, out.len())?;
        match self.blocks.get(block as usize).ok_or(Errno::IO)? {
            Some(bytes) => out.copy_from_slice(&bytes[range]),
            None => out.fill(0xff),
        }
        Ok(())
    }

    fn prog(&mut self, block: u32, off: u32, data: &[u8]) -> Result<(), Errno> {
        let range = Self::range(off, data.len())?;
        let slot = self.blocks.get_mut(block as usize).ok_or(Errno::IO)?;
        let bytes = match slot {
            Some(bytes) => bytes,
            None if data.iter().all(|&b| b == 0xff) => return Ok(()),
            None => {
                slot.insert(ExternalBytes::try_filled(BLOCK_BYTES, 0xff).map_err(|_| Errno::NOMEM)?)
            }
        };
        for (dst, src) in bytes[range].iter_mut().zip(data) {
            *dst &= *src;
        }
        Ok(())
    }

    fn erase(&mut self, block: u32) -> Result<(), Errno> {
        *self.blocks.get_mut(block as usize).ok_or(Errno::IO)? = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_programmed_blocks_need_backing_and_erase_releases_it() {
        let mut d = ScratchDevice::new().unwrap();
        let last = GEOMETRY.block_count - 1;
        let off = GEOMETRY.block_size - 2;
        let mut out = [0; 2];
        d.read(last, off, &mut out).unwrap();
        assert_eq!(out, [0xff; 2]);
        d.prog(last, off, &[0xff; 2]).unwrap();
        d.erase(0).unwrap();
        assert!(d.blocks.iter().all(Option::is_none));

        d.prog(last, off, &[0xf3, 0x0f]).unwrap();
        d.prog(last, off, &[0x5f, 0xf3]).unwrap();
        assert_eq!(d.prog(last, off + 1, &[0; 2]), Err(Errno::IO));
        assert_eq!(d.read(last, u32::MAX, &mut out), Err(Errno::IO));
        assert_eq!(d.erase(last + 1), Err(Errno::IO));
        assert_eq!(d.prog(last + 1, 0, &[]), Err(Errno::IO));
        assert_eq!(ScratchDevice::range(1, usize::MAX), Err(Errno::IO));
        d.read(last, off, &mut out).unwrap();
        assert_eq!(out, [0x53, 0x03]);
        d.read(last, 0, &mut out).unwrap();
        assert_eq!(out, [0xff; 2]);
        assert_eq!(d.blocks.iter().flatten().count(), 1);
        d.erase(last).unwrap();
        d.read(last, off, &mut out).unwrap();
        assert_eq!(out, [0xff; 2]);
        assert!(d.blocks.iter().all(Option::is_none));
    }

    #[test]
    fn sparse_and_dense_volumes_report_full_at_the_same_write() {
        fn fill(v: &mut Vfs) -> usize {
            let space = v.space("/data").unwrap();
            assert_eq!((space.blocks, space.block_size), (512, 4096));
            let chunk = alloc::vec![0x5a; 64 * 1024];
            for i in 0..=32 {
                let path = alloc::format!("/data/chunk-{i}");
                match v.write_file(&path, &chunk) {
                    Ok(()) => (),
                    Err(Errno::NOSPC) => {
                        assert_eq!(v.read_file("/data/chunk-0").unwrap(), chunk);
                        v.unlink("/data/chunk-0").unwrap();
                        v.write_file(&path, &chunk).unwrap();
                        assert_eq!(v.read_file(&path).unwrap(), chunk);
                        assert_eq!(v.open_files(), 0);
                        return i;
                    }
                    other => panic!("unexpected write result {other:?}"),
                }
            }
            panic!("a 2 MiB volume accepted more than its capacity");
        }
        let mut dense = Vfs::new();
        let ram = fs::RamDevice::new(GEOMETRY.block_size, GEOMETRY.block_count);
        dense.mount("data", Fs::format(Box::new(ram), GEOMETRY).unwrap());
        assert_eq!(fill(&mut mount().unwrap()), fill(&mut dense));
    }
}
