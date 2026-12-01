//! PCM FIFO for a single turn. Realtime ASR drains while recording, while
//! batch ASR retains all samples until the audio owner closes the end fence.
use crate::platform::runtime::buffers::ExternalBytes;
use alloc::vec::Vec;

pub const RATE: usize = 24_000;
pub const QUEUE_BYTES: usize = RATE * 2 * 3;
pub const PACKET_BYTES: usize = RATE * 2 * 80 / 1000;
pub const MAX_PCM_BYTES: usize = super::MAX_RECORDING_MS as usize * RATE * 2 / 1000;
// Two blocks at startup. Request another while one block (~680 ms) remains.
const BLOCK_BYTES: usize = 32 * 1024;
const NO_BLOCK: &str = "语音分块缓冲内存不足";

enum Storage {
    Fifo(ExternalBytes),
    Batch(Vec<ExternalBytes>),
}

pub struct Buffer {
    storage: Storage,
    session: u32,
    read: usize,
    len: usize,
    pub frames: u32,
    pub ready: bool,
    pub finish: bool,
    pub closed: bool,
    pub error: Option<&'static str>,
}
impl Buffer {
    pub fn new() -> Result<Self, &'static str> {
        let bytes = ExternalBytes::try_zeroed(QUEUE_BYTES).map_err(|_| "语音缓冲需要连续 PSRAM")?;
        Ok(Self::with_storage(Storage::Fifo(bytes)))
    }
    pub fn batch() -> Result<Self, &'static str> {
        // Reserve all descriptors once, so attaching a prepared PCM block
        // cannot allocate while the producer's critical section is held.
        let mut blocks = Vec::new();
        blocks
            .try_reserve_exact(MAX_PCM_BYTES.div_ceil(BLOCK_BYTES))
            .map_err(|_| NO_BLOCK)?;
        for _ in 0..2 {
            blocks.push(ExternalBytes::try_zeroed(BLOCK_BYTES).map_err(|_| NO_BLOCK)?);
        }
        Ok(Self::with_storage(Storage::Batch(blocks)))
    }
    fn with_storage(storage: Storage) -> Self {
        Self {
            storage,
            session: 0,
            read: 0,
            len: 0,
            frames: 0,
            ready: false,
            finish: false,
            closed: true,
            error: None,
        }
    }
    pub(crate) fn reserved_bytes(&self) -> usize {
        match &self.storage {
            Storage::Fifo(bytes) => bytes.len(),
            Storage::Batch(blocks) => (blocks.len() * BLOCK_BYTES).min(MAX_PCM_BYTES),
        }
    }
    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn next_block_bytes(&self, session: u32) -> Option<usize> {
        if !self.accepts(session)
            || self.closed
            || self.finish
            || !matches!(self.storage, Storage::Batch(_))
        {
            return None;
        }
        let reserved = self.reserved_bytes();
        (reserved < MAX_PCM_BYTES && reserved - self.frames as usize * 2 <= BLOCK_BYTES)
            .then(|| BLOCK_BYTES.min(MAX_PCM_BYTES - reserved))
    }
    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn supply_block(
        &mut self,
        session: u32,
        requested: usize,
        block: &mut Option<ExternalBytes>,
    ) -> Result<(), &'static str> {
        if self.next_block_bytes(session) == Some(requested) {
            let Storage::Batch(blocks) = &mut self.storage else {
                unreachable!()
            };
            let Some(prepared) = block.take() else {
                self.error = Some(NO_BLOCK);
                self.finish = true;
                return Err(NO_BLOCK);
            };
            debug_assert_eq!(prepared.len(), requested);
            blocks.push(prepared);
        }
        Ok(())
    }
    pub fn start(&mut self, session: u32) -> Result<(), &'static str> {
        if !self.closed {
            return Err("麦克风仍在停止");
        }
        self.session = session;
        self.read = 0;
        self.len = 0;
        self.frames = 0;
        self.ready = false;
        self.finish = false;
        self.closed = false;
        self.error = None;
        Ok(())
    }
    pub fn accepts(&self, session: u32) -> bool {
        self.session == session
    }
    pub fn mark_ready(&mut self, session: u32) {
        if self.accepts(session) && !self.closed {
            self.ready = true;
        }
    }
    pub fn request_finish(&mut self, session: u32) {
        if self.accepts(session) {
            self.finish = true;
        }
    }
    pub fn abort(&mut self, session: u32) {
        if self.accepts(session) && !self.closed {
            self.finish = true;
            self.error = Some("语音会话已取消");
        }
    }
    pub fn close(&mut self, session: u32, error: Option<&'static str>) {
        if self.accepts(session) {
            self.closed = true;
            if self.error.is_none() {
                self.error = error;
            }
            if self.error.is_some() {
                self.len = 0;
            }
        }
    }
    pub fn push(&mut self, session: u32, bytes: &[u8]) -> Result<(), &'static str> {
        if !self.accepts(session) || self.closed {
            return Err("过期的麦克风会话");
        }
        if bytes.len() % 2 != 0 {
            return Err("不完整的麦克风采样");
        }
        let maximum = MAX_PCM_BYTES / 2;
        let bytes = &bytes[..bytes.len().min((maximum - self.frames as usize) * 2)];
        let mut offset = self.frames as usize * 2;
        let used = match self.storage {
            Storage::Fifo(_) => self.len,
            Storage::Batch(_) => offset,
        };
        if bytes.len() > self.reserved_bytes() - used {
            // The producer still owns the hardware. Leave the fence open until
            // it acknowledges the failure; a new turn cannot reuse it early.
            let error = match self.storage {
                Storage::Fifo(_) => "语音连接过慢，录音缓冲已满",
                Storage::Batch(_) => "语音录音缓冲补充不及时",
            };
            self.error = Some(error);
            self.finish = true;
            return Err(error);
        }
        let mut source = bytes;
        while !source.is_empty() {
            let tail = match &mut self.storage {
                Storage::Fifo(queue) => {
                    let at = offset % queue.len();
                    &mut queue[at..]
                }
                Storage::Batch(blocks) => &mut blocks[offset / BLOCK_BYTES][offset % BLOCK_BYTES..],
            };
            let n = source.len().min(tail.len());
            tail[..n].copy_from_slice(&source[..n]);
            source = &source[n..];
            offset += n;
        }
        self.len += bytes.len();
        self.frames += (bytes.len() / 2) as u32;
        if self.frames as usize == maximum {
            self.finish = true;
        }
        Ok(())
    }
    pub fn pop(&mut self, session: u32, out: &mut [u8]) -> Result<usize, &'static str> {
        if !self.accepts(session) {
            return Err("过期的麦克风会话");
        }
        if let Some(error) = self.error {
            return Err(error);
        }
        let n = self.len.min(out.len() & !1);
        let mut copied = 0;
        for chunk in self.chunks(n) {
            out[copied..copied + chunk.len()].copy_from_slice(chunk);
            copied += chunk.len();
        }
        self.read += n;
        self.len -= n;
        Ok(n)
    }
    pub fn drained(&self, session: u32) -> bool {
        self.accepts(session) && self.closed && self.len == 0 && self.error.is_none()
    }
    pub fn milliseconds(&self) -> u32 {
        self.frames / (RATE as u32 / 1000)
    }
    pub fn queued(&self) -> usize {
        self.len
    }

    pub(crate) fn chunks(&self, limit: usize) -> impl Iterator<Item = &[u8]> {
        let mut offset = self.read;
        let end = offset + self.len.min(limit);
        core::iter::from_fn(move || {
            if offset == end {
                return None;
            }
            let tail = match &self.storage {
                Storage::Fifo(bytes) => &bytes[offset % bytes.len()..],
                Storage::Batch(blocks) => &blocks[offset / BLOCK_BYTES][offset % BLOCK_BYTES..],
            };
            let n = tail.len().min(end - offset);
            offset += n;
            Some(&tail[..n])
        })
    }
}

/// 48 kHz hardware capture -> 24 kHz PCM16 mono. A 15-tap half-band FIR
/// attenuates frequencies that would alias; the codec clock is unchanged.
/// Coefficients sum to 32768, with signed 64-bit accumulation for headroom.
pub struct Downsample {
    history: [i16; 15],
    at: usize,
    odd: bool,
}
impl Default for Downsample {
    fn default() -> Self {
        Self {
            history: [0; 15],
            at: 0,
            odd: false,
        }
    }
}
impl Downsample {
    pub fn convert_in_place(&mut self, stereo: &mut [u8]) -> usize {
        const FIR: [i32; 15] = [
            -119, 0, 529, 0, -2255, 0, 10037, 16384, 10037, 0, -2255, 0, 529, 0, -119,
        ];
        let mut written = 0;
        for frame in 0..stereo.len() / 4 {
            self.history[self.at] = i16::from_le_bytes([stereo[frame * 4], stereo[frame * 4 + 1]]);
            self.at = (self.at + 1) % 15;
            self.odd = !self.odd;
            if self.odd {
                continue;
            }
            let mut sum = 0i64;
            for (i, coefficient) in FIR.iter().enumerate() {
                sum += i64::from(self.history[(self.at + i) % 15]) * i64::from(*coefficient);
            }
            let sample = (sum / 32768).clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
            stereo[written..written + 2].copy_from_slice(&sample.to_le_bytes());
            written += 2;
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_preserves_every_sample_across_blocks_and_caps_the_last_write() {
        for (size, reserved) in [
            (RATE * 2 * 5, 9 * BLOCK_BYTES),
            (MAX_PCM_BYTES, MAX_PCM_BYTES),
        ] {
            let mut q = Buffer::batch().unwrap();
            assert_eq!(q.reserved_bytes(), 2 * BLOCK_BYTES);
            q.start(51).unwrap();
            let samples: Vec<_> = (0..size / 2)
                .flat_map(|n| (n as u16).wrapping_mul(4973).to_le_bytes())
                .collect();
            for packet in samples[..size - 2].chunks(PACKET_BYTES + 2) {
                if let Some(bytes) = q.next_block_bytes(51) {
                    let mut block = Some(ExternalBytes::try_zeroed(bytes).unwrap());
                    q.supply_block(51, bytes, &mut block).unwrap();
                    assert!(block.is_none());
                }
                q.push(51, packet).unwrap();
            }
            if size == MAX_PCM_BYTES {
                let tail = &samples[size - 2..];
                q.push(51, &[tail[0], tail[1], 0xff, 0xff]).unwrap();
            } else {
                q.request_finish(51);
                q.push(51, &samples[size - 2..]).unwrap();
            }
            assert!(q.finish && !q.closed);
            assert_eq!(q.reserved_bytes(), reserved);
            assert_eq!(q.frames as usize * 2, size);
            q.close(51, None);
            assert_eq!(q.queued(), size);
            let uploaded = q.chunks(q.queued()).flat_map(|b| b.chunks(16 * 1024));
            assert!(uploaded.flatten().eq(&samples));
        }
    }
    #[test]
    fn batch_refill_failure_and_producer_starvation_close_without_partial_success() {
        let mut q = Buffer::batch().unwrap();
        q.start(51).unwrap();
        q.push(51, &alloc::vec![1; BLOCK_BYTES]).unwrap();
        assert_eq!(q.supply_block(51, BLOCK_BYTES, &mut None), Err(NO_BLOCK));
        assert!(q.finish && !q.closed);
        assert!(q.start(52).is_err());
        q.close(51, None);
        assert_eq!(q.error, Some(NO_BLOCK));
        assert_eq!(q.queued(), 0);
        q.start(52).unwrap();
        let too_large = alloc::vec![3; 2 * BLOCK_BYTES + 2];
        assert!(q.push(52, &too_large).is_err());
        assert_eq!(q.frames, 0);
        assert!(q.finish && !q.closed);
    }
    #[test]
    fn delayed_refill_cannot_modify_a_cancelled_finished_or_new_session() {
        let mut q = Buffer::batch().unwrap();
        let packet = alloc::vec![4; BLOCK_BYTES];
        let mut spare = Some(ExternalBytes::try_zeroed(BLOCK_BYTES).unwrap());
        q.start(1).unwrap();
        q.push(1, &packet).unwrap();
        assert_eq!(q.next_block_bytes(1), Some(BLOCK_BYTES));
        q.abort(1);
        q.supply_block(1, BLOCK_BYTES, &mut spare).unwrap();
        q.close(1, None);
        q.start(2).unwrap();
        q.push(2, &packet).unwrap();
        q.supply_block(1, BLOCK_BYTES, &mut spare).unwrap();
        assert!(spare.is_some());
        assert_eq!(q.reserved_bytes(), 2 * BLOCK_BYTES);
        q.supply_block(2, BLOCK_BYTES, &mut spare).unwrap();
        assert!(spare.is_none());
        q.push(2, &packet).unwrap();
        q.request_finish(2);
        q.supply_block(2, BLOCK_BYTES, &mut None).unwrap();
        q.close(2, None);
        assert_eq!(q.error, None);
        assert!(q
            .chunks(q.queued())
            .flatten()
            .eq(packet.iter().cycle().take(2 * BLOCK_BYTES)));
    }
    #[test]
    fn end_fence_drains_tail_and_old_sessions_cannot_change_a_new_turn() {
        let mut q = Buffer::new().unwrap();
        q.start(1).unwrap();
        q.push(1, &[1, 2]).unwrap();
        q.request_finish(1);
        q.push(1, &[3, 4]).unwrap(); // final RX service after finish request
        assert!(!q.drained(1));
        assert!(q.start(2).is_err());
        q.close(1, None);
        let mut out = [0; 8];
        assert_eq!(q.pop(1, &mut out), Ok(4));
        assert_eq!(&out[..4], &[1, 2, 3, 4]);
        assert!(q.drained(1));
        q.start(2).unwrap();
        q.close(1, Some("old failure"));
        assert!(!q.closed);
        assert!(q.push(1, &[0; 2]).is_err());
        q.push(2, &[5, 6]).unwrap();
        assert_eq!(q.pop(2, &mut out), Ok(2));
        assert_eq!(&out[..2], &[5, 6]);
    }
    #[test]
    fn wrap_and_overflow_never_silently_drop_audio() {
        let mut q = Buffer::new().unwrap();
        q.start(1).unwrap();
        q.push(1, &alloc::vec![7; QUEUE_BYTES - 2]).unwrap();
        let mut out = alloc::vec![0; QUEUE_BYTES - 4];
        q.pop(1, &mut out).unwrap();
        q.push(1, &[8; 8]).unwrap();
        let mut last = [0; 10];
        assert_eq!(q.pop(1, &mut last), Ok(10));
        assert_eq!(last, [7, 7, 8, 8, 8, 8, 8, 8, 8, 8]);
        q.push(1, &alloc::vec![0; QUEUE_BYTES]).unwrap();
        assert!(q.push(1, &[1; 2]).is_err());
        assert!(q.finish && !q.closed);
        assert!(q.pop(1, &mut last).is_err());
        q.close(1, None);
        assert!(!q.drained(1));
    }
    #[test]
    fn downsampling_is_chunk_independent_and_preserves_dc_without_overflow() {
        let source: Vec<u8> = (0..2048)
            .flat_map(|i| {
                let n = if i < 1024 { i16::MAX } else { i16::MIN };
                [n.to_le_bytes(), [0, 0]].concat()
            })
            .collect();
        let mut whole = source.clone();
        let n = Downsample::default().convert_in_place(&mut whole);
        let mut filter = Downsample::default();
        let mut parts = Vec::new();
        for c in source.chunks(28) {
            let mut c = c.to_vec();
            let n = filter.convert_in_place(&mut c);
            parts.extend_from_slice(&c[..n]);
        }
        assert_eq!(&whole[..n], parts);
        assert_eq!(n, 2048);
        assert_eq!(i16::from_le_bytes([whole[100], whole[101]]), i16::MAX);
        assert_eq!(i16::from_le_bytes([whole[1800], whole[1801]]), i16::MIN);
    }
}
