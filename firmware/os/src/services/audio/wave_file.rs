//! Local WAV prefetch. Only the file producer enters VFS. The I2S consumer
//! moves whole buffers between queues and keeps its current block across IRQs.
use super::{wav, Format};
use alloc::{sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use fs::{deferred::File, OpenFlags, Vfs, Whence};

// Three 16 KiB blocks starved on S31 NAND at 48 kHz stereo while Home animated.
// With one block in flight the consumer still has up to 512 ms of PCM.
const BLOCK_BYTES: usize = 32 * 1024;
const BLOCKS: usize = 4;
const READ_ERROR: &str = "WAV read failed";

struct Pipe {
    full: Channel<CriticalSectionRawMutex, Vec<u8>, BLOCKS>,
    free: Channel<CriticalSectionRawMutex, Vec<u8>, BLOCKS>,
    failed: AtomicBool,
}
pub(super) struct Audio {
    pipe: Arc<Pipe>,
    current: Vec<u8>,
    offset: usize,
    remaining: usize,
    format: Format,
}
impl Audio {
    pub fn fill(&mut self, out: &mut [u8]) -> (usize, bool) {
        if self.failed() {
            return (0, true);
        }
        let frame = self.format.frame_bytes();
        let mut written = 0;
        while written + 4 <= out.len() && self.remaining != 0 {
            if self.offset == self.current.len() {
                self.offset = 0;
                if self.current.capacity() != 0 {
                    let block = core::mem::take(&mut self.current);
                    assert!(self.pipe.free.try_send(block).is_ok());
                }
                let Ok(block) = self.pipe.full.try_receive() else {
                    break;
                };
                self.current = block;
            }
            let frames =
                ((out.len() - written) / 4).min((self.current.len() - self.offset) / frame);
            let end = self.offset + frames * frame;
            let output = &mut out[written..written + frames * 4];
            for (sample, slot) in self.current[self.offset..end]
                .chunks_exact(frame)
                .zip(output.chunks_exact_mut(4))
            {
                let left = i16::from_le_bytes([sample[0], sample[1]]);
                let mono = if frame == 4 {
                    let right = i16::from_le_bytes([sample[2], sample[3]]);
                    ((i32::from(left) + i32::from(right)) / 2) as i16
                } else {
                    left
                };
                slot[..2].copy_from_slice(&mono.to_le_bytes());
                slot[2..].copy_from_slice(&mono.to_le_bytes());
            }
            self.remaining -= end - self.offset;
            self.offset = end;
            written += output.len();
        }
        (written, self.remaining == 0)
    }
    fn failed(&self) -> bool {
        self.pipe.failed.load(Ordering::Acquire)
    }
    pub fn result(&self) -> Result<(), &'static str> {
        if self.failed() {
            Err(READ_ERROR)
        } else {
            Ok(())
        }
    }
}
pub(super) struct Reader {
    pipe: Arc<Pipe>,
    file: File,
    remaining: usize,
}
fn read_exact(vfs: &mut Vfs, fd: i32, mut out: &mut [u8]) -> Result<(), &'static str> {
    while !out.is_empty() {
        let n = vfs.read(fd, out).map_err(|_| READ_ERROR)?;
        if n == 0 {
            return Err(READ_ERROR);
        }
        out = &mut out[n..];
    }
    Ok(())
}
pub(super) fn open(
    vfs: &mut Vfs,
    path: &str,
    close: fn(i32),
) -> Result<(Format, Audio, Reader), &'static str> {
    let fd = vfs.open(path, OpenFlags::READ).map_err(|_| READ_ERROR)?;
    let file = File::new(fd, close);
    let size = vfs.seek(fd, 0, Whence::End).map_err(|_| READ_ERROR)? as usize;
    if size > 8 * 1024 * 1024 {
        return Err("WAV larger than 8 MiB");
    }
    let wave = wav::parse_at(size, |at, dst| {
        vfs.seek(fd, at as i64, Whence::Set)
            .map_err(|_| READ_ERROR)?;
        read_exact(vfs, fd, dst)
    })?;
    vfs.seek(fd, wave.offset as i64, Whence::Set)
        .map_err(|_| READ_ERROR)?;
    let pipe = Arc::new(Pipe {
        full: Channel::new(),
        free: Channel::new(),
        failed: AtomicBool::new(false),
    });
    let mut reader = Reader {
        pipe: Arc::clone(&pipe),
        file,
        remaining: wave.bytes,
    };
    for _ in 0..BLOCKS {
        if reader.remaining == 0 {
            break;
        }
        let size = reader.remaining.min(BLOCK_BYTES);
        let mut block = Vec::new();
        block
            .try_reserve_exact(size)
            .map_err(|_| "WAV prefetch allocation failed")?;
        block.resize(size, 0);
        read_exact(vfs, fd, &mut block)?;
        reader.publish(block);
    }
    let audio = Audio {
        pipe,
        current: Vec::new(),
        offset: 0,
        remaining: wave.bytes,
        format: wave.format,
    };
    Ok((wave.format, audio, reader))
}
impl Reader {
    fn publish(&mut self, block: Vec<u8>) {
        self.remaining -= block.len();
        assert!(self.pipe.full.try_send(block).is_ok());
    }
    #[cfg(target_os = "none")]
    pub async fn prefetch(&mut self) {
        while self.remaining != 0 {
            let mut block = self.pipe.free.receive().await;
            block.truncate(self.remaining);
            let file = self.file.clone();
            let result = crate::platform::runtime::executors::services::run(move || {
                fs::global::with(|v| Ok(read_exact(v, file.fd(), &mut block).map(|_| block)))
            })
            .await;
            match result {
                Ok(Ok(block)) => self.publish(block),
                _ => {
                    self.pipe.failed.store(true, Ordering::Release);
                    break;
                }
            }
        }
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        // A cancelled producer may still have a VFS job queued. That job owns
        // its buffer and descriptor. End playback instead of waiting for it.
        if self.remaining != 0 {
            self.pipe.failed.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{boxed::Box, vec};
    use fs::{Fs, Geometry, RamDevice};

    #[test]
    fn prefetch_recycles_blocks_and_keeps_samples_across_boundaries() {
        for channels in [1, 2] {
            let format = Format::new(48_000, channels).unwrap();
            let geometry = Geometry::flash(96);
            let mut v = Vfs::new();
            v.mount(
                "data",
                Fs::format(
                    Box::new(RamDevice::new(geometry.block_size, geometry.block_count)),
                    geometry,
                )
                .unwrap(),
            );
            let frames = BLOCK_BYTES * 5 / format.frame_bytes() + 13;
            let mut bytes = wav::header(format, (frames * format.frame_bytes()) as u32)
                .unwrap()
                .to_vec();
            let mut expected = Vec::new();
            for i in 0..frames {
                let left = (i * 37) as i16;
                let right = (i * 11) as i16;
                bytes.extend_from_slice(&left.to_le_bytes());
                let mono = if channels == 2 {
                    bytes.extend_from_slice(&right.to_le_bytes());
                    ((i32::from(left) + i32::from(right)) / 2) as i16
                } else {
                    left
                };
                expected.extend_from_slice(&mono.to_le_bytes());
                expected.extend_from_slice(&mono.to_le_bytes());
            }
            v.write_file("/data/audio.wav", &bytes).unwrap();
            let (_, mut audio, mut reader) = open(&mut v, "/data/audio.wav", |_| {}).unwrap();
            assert_eq!(
                reader.remaining,
                frames * format.frame_bytes() - BLOCKS * BLOCK_BYTES
            );
            let mut actual = Vec::new();
            let mut output = vec![0xab; 1020];
            loop {
                let (n, done) = audio.fill(&mut output);
                actual.extend_from_slice(&output[..n]);
                if done {
                    break;
                }
                // Allow the queue to empty. Missing input must never appear as EOF.
                if n == 0 {
                    let mut block = reader.pipe.free.try_receive().unwrap();
                    assert_eq!(block.capacity(), BLOCK_BYTES);
                    block.truncate(reader.remaining);
                    read_exact(&mut v, reader.file.fd(), &mut block).unwrap();
                    reader.publish(block);
                }
            }
            assert_eq!(actual, expected);
            assert_eq!(audio.result(), Ok(()));
            v.close(reader.file.fd()).unwrap();
        }
    }

    #[test]
    fn cancelled_reader_ends_consumer_with_a_read_error() {
        let pipe = Arc::new(Pipe {
            full: Channel::new(),
            free: Channel::new(),
            failed: AtomicBool::new(false),
        });
        let mut audio = Audio {
            pipe: pipe.clone(),
            current: Vec::new(),
            offset: 0,
            remaining: 8,
            format: Format::SPEECH,
        };
        let reader = Reader {
            pipe,
            file: File::new(1, |_| {}),
            remaining: 8,
        };
        drop(reader);
        assert_eq!(audio.fill(&mut [0; 8]), (0, true));
        assert_eq!(audio.result(), Err(READ_ERROR));
    }
}
