//! Little-endian Flash container. Its payload is a contiguous DOUT byte stream.

use crate::ads1299::{CHANNELS, GAIN, SAMPLE_RATE, VREF_UV};

pub const HEADER_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub id: u32,
    pub samples: u32,
    pub start_us: i64,
    pub end_us: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub segment: Segment,
    pub first_frame: u32,
    pub frames: u32,
    pub payload_crc32: u32,
}

impl Header {
    fn validate(&self) -> Result<(), &'static str> {
        if self.segment.end_us <= self.segment.start_us {
            return Err("invalid source segment times");
        }
        if self.frames == 0
            || self
                .first_frame
                .checked_add(self.frames)
                .is_none_or(|n| n > self.segment.samples)
        {
            return Err("frame range outside source segment");
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<[u8; HEADER_BYTES], &'static str> {
        self.validate()?;
        let mut b = [0; HEADER_BYTES];
        b[..4].copy_from_slice(b"EEGR");
        b[4..6].copy_from_slice(&1u16.to_le_bytes());
        b[6..8].copy_from_slice(&(HEADER_BYTES as u16).to_le_bytes());
        b[8..12].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
        b[12..16].copy_from_slice(&VREF_UV.to_le_bytes());
        b[16..20].copy_from_slice(&[GAIN, CHANNELS as u8, 1, 2]);
        b[20..24].copy_from_slice(&self.segment.id.to_le_bytes());
        b[24..28].copy_from_slice(&self.segment.samples.to_le_bytes());
        b[28..32].copy_from_slice(&self.first_frame.to_le_bytes());
        b[32..36].copy_from_slice(&self.frames.to_le_bytes());
        b[36..40].copy_from_slice(&self.payload_crc32.to_le_bytes());
        b[40..48].copy_from_slice(&self.segment.start_us.to_le_bytes());
        b[48..56].copy_from_slice(&self.segment.end_us.to_le_bytes());
        let crc = crc32fast::hash(&b[..60]);
        b[60..].copy_from_slice(&crc.to_le_bytes());
        Ok(b)
    }

    pub fn parse(b: &[u8; HEADER_BYTES]) -> Result<Self, &'static str> {
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let i64_at = |i: usize| i64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        if crc32fast::hash(&b[..60]) != u32_at(60) {
            return Err("header CRC32 mismatch");
        }
        if &b[..4] != b"EEGR" || b[4..8] != [1, 0, HEADER_BYTES as u8, 0] {
            return Err("unsupported recording header");
        }
        if u32_at(8) != SAMPLE_RATE
            || u32_at(12) != VREF_UV
            || b[16..20] != [GAIN, CHANNELS as u8, 1, 2]
            || u32_at(56) != 0
        {
            return Err("unsupported recording profile");
        }
        let header = Self {
            segment: Segment {
                id: u32_at(20),
                samples: u32_at(24),
                start_us: i64_at(40),
                end_us: i64_at(48),
            },
            first_frame: u32_at(28),
            frames: u32_at(32),
            payload_crc32: u32_at(36),
        };
        header.validate()?;
        Ok(header)
    }
}

/// Verify a new recording while the transport is already streaming it to staging.
#[derive(Default)]
pub struct Check {
    header_bytes: alloc::vec::Vec<u8>,
    crc: crc32fast::Hasher,
    bytes: u64,
}
impl Check {
    pub fn feed(&mut self, mut chunk: &[u8]) {
        let n = (HEADER_BYTES - self.header_bytes.len()).min(chunk.len());
        self.header_bytes.extend_from_slice(&chunk[..n]);
        chunk = &chunk[n..];
        self.bytes += chunk.len() as u64;
        self.crc.update(chunk);
    }
    pub fn finish(self) -> Result<Header, &'static str> {
        let header = Header::parse(
            self.header_bytes
                .as_slice()
                .try_into()
                .map_err(|_| "short recording header")?,
        )?;
        if self.bytes != u64::from(header.frames) * crate::ads1299::FRAME_BYTES as u64 {
            return Err("recording length mismatch");
        }
        if self.crc.finalize() != header.payload_crc32 {
            return Err("payload CRC mismatch");
        }
        Ok(header)
    }
}
