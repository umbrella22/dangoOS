//! Eight-channel ADS1299 RDATAC data. TI SBAS499C, §§9.4.4.2 and 9.5.1.

pub const CHANNELS: usize = 8;
pub const FRAME_BYTES: usize = 3 + 3 * CHANNELS;
pub const SAMPLE_RATE: u32 = 500;
pub const VREF_UV: u32 = 4_500_000;
pub const GAIN: u8 = 24;
pub const LSB_UV: f64 = VREF_UV as f64 / (GAIN as f64 * 8_388_608.0);
const MIN_CODE: i32 = -(1 << 23);
const MAX_CODE: i32 = (1 << 23) - 1;

#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub lead_off_p: u8,
    pub lead_off_n: u8,
    pub gpio: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub status: Status,
    pub counts: [i32; CHANNELS],
}

impl Frame {
    /// CH1 = Fp1, CH2 = Fp2, both calibrated with the recording v1 profile.
    pub fn eeg_uv(&self) -> [f32; 2] {
        [self.counts[0], self.counts[1]].map(|code| (f64::from(code) * LSB_UV) as f32)
    }
}

pub fn decode(bytes: &[u8]) -> Result<Frame, &'static str> {
    if bytes.len() != FRAME_BYTES {
        return Err("expected one 27-byte ADS1299 frame");
    }
    if bytes[0] >> 4 != 0xC {
        return Err("invalid ADS1299 status prefix");
    }
    let status = Status {
        lead_off_p: (bytes[0] << 4) | (bytes[1] >> 4),
        lead_off_n: (bytes[1] << 4) | (bytes[2] >> 4),
        gpio: bytes[2] & 0x0F,
    };
    let mut counts = [0; CHANNELS];
    for (count, word) in counts.iter_mut().zip(bytes[3..].as_chunks::<3>().0) {
        *count = i32::from_be_bytes([word[0], word[1], word[2], 0]) >> 8;
    }
    Ok(Frame { status, counts })
}

pub fn quantize(uv: f64) -> Result<(i32, bool), &'static str> {
    if !uv.is_finite() {
        return Err("non-finite source voltage");
    }
    let rounded = libm::round(uv / LSB_UV);
    let clipped = rounded.clamp(f64::from(MIN_CODE), f64::from(MAX_CODE));
    Ok((clipped as i32, clipped != rounded))
}

/// Recording fixture with both lead-off masks and GPIO clear and CH3–8 powered down.
pub fn encode_eeg(uv: [f64; 2]) -> Result<([u8; FRAME_BYTES], usize), &'static str> {
    let mut bytes = [0; FRAME_BYTES];
    bytes[0] = 0xC0;
    let mut clipped = 0;
    for (input, word) in uv.into_iter().zip(bytes[3..].as_chunks_mut::<3>().0) {
        let (code, at_limit) = quantize(input)?;
        word.copy_from_slice(&code.to_be_bytes()[1..]);
        clipped += usize::from(at_limit);
    }
    Ok((bytes, clipped))
}

/// Storage reads may split a frame anywhere. A new recording starts at a known boundary.
#[derive(Default)]
pub struct FrameAssembler {
    pending: [u8; FRAME_BYTES],
    used: usize,
}

impl FrameAssembler {
    pub fn feed<E>(
        &mut self,
        mut block: &[u8],
        mut on_frame: impl FnMut(&[u8; FRAME_BYTES]) -> Result<(), E>,
    ) -> Result<(), E> {
        while let Some(frame) = self.take_frame(&mut block) {
            on_frame(&frame)?;
        }
        Ok(())
    }

    pub fn take_frame(&mut self, block: &mut &[u8]) -> Option<[u8; FRAME_BYTES]> {
        let n = (FRAME_BYTES - self.used).min(block.len());
        self.pending[self.used..self.used + n].copy_from_slice(&block[..n]);
        self.used += n;
        *block = &block[n..];
        if self.used == FRAME_BYTES {
            self.used = 0;
            Some(self.pending)
        } else {
            None
        }
    }

    pub fn finish(self) -> Result<(), &'static str> {
        if self.used == 0 {
            Ok(())
        } else {
            Err("truncated final ADS1299 frame")
        }
    }
}
