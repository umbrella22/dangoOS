//! The verifier and the playback reader retain the same open NAND descriptor.
//! Atomic replacement of the upload slot cannot switch files mid-pass.
use super::{Source, NAND_PATH};
use crate::platform::runtime::{executors::services, time::now_us};
use alloc::{sync::Arc, vec, vec::Vec};
use eeg_dsp::{
    ads1299::FRAME_BYTES,
    recording::{Header, HEADER_BYTES},
    PayloadCrc,
};

pub(super) const BLOCK: usize = 4096;
pub(super) enum File {
    #[cfg(feature = "eeg-demo")]
    Nor,
    Nand(i32),
}
impl Drop for File {
    fn drop(&mut self) {
        #[allow(irrefutable_let_patterns)]
        if let Self::Nand(fd) = self {
            services::close_later(*fd);
        }
    }
}
impl File {
    fn read(&self, offset: usize, out: &mut [u8]) -> Result<(), &'static str> {
        match self {
            #[cfg(feature = "eeg-demo")]
            Self::Nor => {
                let bytes = super::DEMO
                    .get(offset..offset + out.len())
                    .ok_or("Short NOR read")?;
                out.copy_from_slice(bytes);
                Ok(())
            }
            Self::Nand(fd) => fs::global::with(|vfs| {
                if vfs.seek(*fd, offset as i64, fs::Whence::Set)? != offset as u32 {
                    return Err(fs::Errno::IO);
                }
                let mut at = 0;
                while at < out.len() {
                    let n = vfs.read(*fd, &mut out[at..])?;
                    if n == 0 {
                        return Err(fs::Errno::IO);
                    }
                    at += n;
                }
                Ok(())
            })
            .map_err(|_| "NAND read failed"),
        }
    }
    pub(super) async fn block(
        self: &Arc<Self>,
        offset: usize,
        mut buf: Vec<u8>,
        n: usize,
    ) -> Result<(Vec<u8>, u32), &'static str> {
        let file = Arc::clone(self);
        services::run(move || {
            buf.resize(n, 0);
            let start = now_us();
            file.read(offset, &mut buf)?;
            Ok((buf, now_us().saturating_sub(start) as u32))
        })
        .await
    }
}
pub(super) async fn open(source: Source) -> Result<(Arc<File>, Header, u64), &'static str> {
    let started = now_us();
    let (file, h) = services::run(move || {
        let (file, size) = match source {
            Source::Nor => {
                #[cfg(feature = "eeg-demo")]
                {
                    (File::Nor, super::DEMO.len())
                }
                #[cfg(not(feature = "eeg-demo"))]
                {
                    return Err("NOR sample unavailable");
                }
            }
            Source::Nand => {
                let (fd, size) = fs::global::with(|vfs| {
                    let fd = vfs.open(NAND_PATH, fs::OpenFlags::READ)?;
                    match vfs.fstat(fd) {
                        Ok(meta) => Ok((fd, meta.size)),
                        Err(err) => {
                            let _ = vfs.close(fd);
                            Err(err)
                        }
                    }
                })
                .map_err(|e| {
                    if e == fs::Errno::NOENT {
                        "No NAND recording"
                    } else {
                        "NAND open failed"
                    }
                })?;
                (File::Nand(fd), size as usize)
            }
        };
        let mut bytes = [0; HEADER_BYTES];
        file.read(0, &mut bytes)?;
        let h = Header::parse(&bytes)?;
        if size as u64 != HEADER_BYTES as u64 + u64::from(h.frames) * FRAME_BYTES as u64 {
            return Err("Recording length mismatch");
        }
        Ok((Arc::new(file), h))
    })
    .await?;
    let len = h.frames as usize * FRAME_BYTES;
    let mut crc = PayloadCrc::new();
    let mut buf = vec![0; BLOCK];
    for off in (0..len).step_by(BLOCK) {
        (buf, _) = file
            .block(HEADER_BYTES + off, buf, (len - off).min(BLOCK))
            .await?;
        crc.update(&buf);
    }
    if crc.finalize() != h.payload_crc32 {
        return Err("Payload CRC mismatch");
    }
    Ok((file, h, now_us() - started))
}
