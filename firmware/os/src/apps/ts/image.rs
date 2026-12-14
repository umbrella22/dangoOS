//! Position-independent EmbedTS Application image for the S31.
//! Native packages have the authority of the firmware when called. The dev
//! build takes code from the same trusted source as its firmware.
use alloc::string::String;

const MAGIC: &[u8; 8] = b"DGTSAOT\0";
const HEADER: usize = 36;
pub(crate) const ABI_VERSION: u32 = embedts_device::abi::VERSION;

#[cfg(target_os = "none")]
#[used]
static EMBEDTS_IMAGE_ABI: &[u8] = b"DANGO_S31_EMBEDTS_ABI4\0";
const _: () = assert!(ABI_VERSION == 4);
pub const MAX_BYTES: usize = 256 * 1024;

#[cfg(test)]
pub(crate) const TEST_IMAGE: &[u8; 40] =
    b"DGTSAOT\0\x04\0\0\0\0\0\0\0\x04\0\0\0\x04\0\0\0\0\0\0\0\x04\0\0\0\0\0\0\0\x67\x80\0\0";

pub fn is_entry(path: &str) -> bool {
    path.ends_with(".etapp")
}

/// Check structure and ABI before an application can be published.
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    Image::parse(bytes).map(|_| ())
}

#[cfg_attr(not(any(test, target_os = "none")), allow(dead_code))]
pub(super) struct Image<'a> {
    bytes: &'a [u8],
    relocations: &'a [u8],
    pub(crate) memory: usize,
    pub(crate) entry: usize,
}

fn word(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes.try_into().expect("four bytes")) as usize
}

impl<'a> Image<'a> {
    pub(crate) fn parse(file: &'a [u8]) -> Result<Self, String> {
        if file.len() < HEADER || file.len() > MAX_BYTES || &file[..8] != MAGIC {
            return Err("invalid S31 App image".into());
        }
        if word(&file[8..12]) != ABI_VERSION as usize {
            return Err("incompatible S31 App ABI".into());
        }
        let entry = word(&file[12..16]);
        let initialized = word(&file[16..20]);
        let memory = word(&file[20..24]);
        let text_start = word(&file[24..28]);
        let text_end = word(&file[28..32]);
        let reloc_count = word(&file[32..36]);
        if memory > MAX_BYTES
            || initialized > memory
            || initialized > file.len() - HEADER
            || text_end > initialized
            || text_start > entry
            || entry % 2 != 0
            || entry.checked_add(2).is_none_or(|end| end > text_end)
        {
            return Err("invalid S31 App image layout".into());
        }
        let (bytes, relocations) = file[HEADER..].split_at(initialized);
        if reloc_count.checked_mul(4) != Some(relocations.len()) {
            return Err("invalid S31 App relocation table".into());
        }
        let mut previous = None;
        for record in relocations.chunks_exact(4) {
            let offset = word(record);
            if offset % 4 != 0
                || offset.checked_add(4).is_none_or(|end| end > initialized)
                || (offset < text_end && offset + 4 > text_start)
                || previous.is_some_and(|last| offset <= last)
                || word(&bytes[offset..offset + 4]) > memory
            {
                return Err("invalid S31 App relocation".into());
            }
            previous = Some(offset);
        }
        Ok(Self {
            bytes,
            relocations,
            memory,
            entry,
        })
    }

    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn write(&self, output: &mut [u8], base: u32) {
        assert_eq!(output.len(), self.memory);
        let (initialized, bss) = output.split_at_mut(self.bytes.len());
        initialized.copy_from_slice(self.bytes);
        bss.fill(0);
        for record in self.relocations.chunks_exact(4) {
            let offset = word(record);
            let field = &mut initialized[offset..offset + 4];
            let address = base + word(field) as u32;
            field.copy_from_slice(&address.to_le_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn sample() -> Vec<u8> {
        let mut file = MAGIC.to_vec();
        for value in [ABI_VERSION, 0, 8, 12, 0, 4, 1, 0x8067, 8, 4] {
            file.extend(value.to_le_bytes());
        }
        file
    }

    #[test]
    fn applies_relative_pointer_and_clears_bss() {
        let file = sample();
        let image = Image::parse(&file).unwrap();
        let mut output = [0xff; 12];
        image.write(&mut output, 0x5000_0000);
        assert_eq!(image.entry, 0);
        assert_eq!(output, [0x67, 0x80, 0, 0, 8, 0, 0, 0x50, 0, 0, 0, 0]);
    }

    #[test]
    fn rejects_incompatible_or_truncated_images_and_bad_relocations() {
        let file = sample();
        for cut in 0..file.len() {
            assert!(Image::parse(&file[..cut]).is_err());
        }
        for (at, value) in [
            (8, 2),
            (8, ABI_VERSION + 1),
            (12, 4),
            (16, u32::MAX),
            (20, u32::MAX),
            (40, 13),
            (44, 0),
            (44, u32::MAX),
        ] {
            let mut broken = file.clone();
            broken[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(Image::parse(&broken).is_err(), "offset {at}");
        }
    }
}
