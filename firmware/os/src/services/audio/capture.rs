//! The audio producer owns the closing fence. The voice consumer only requests
//! finish/abort and drains the reusable queue; neither side owns the other's IO.
use crate::{
    platform::runtime::{buffers::ExternalBytes, executors::services},
    services::voice::capture::Buffer,
};
use core::cell::RefCell;
use embassy_sync::blocking_mutex::{raw::CriticalSectionRawMutex, Mutex};

static BUFFER: Mutex<CriticalSectionRawMutex, RefCell<Option<Buffer>>> =
    Mutex::new(RefCell::new(None));
#[derive(Clone, Copy)]
pub struct Status {
    pub ready: bool,
    pub finish: bool,
    pub closed: bool,
    pub ms: u32,
    pub error: Option<&'static str>,
    pub next_block_bytes: Option<usize>,
}
/// Batch ASR retains the whole recording until the audio owner closes it.
pub async fn initialize() -> Result<(), &'static str> {
    let mut fresh = Some(services::run(Buffer::batch).await?);
    BUFFER.lock(|b| {
        let mut slot = b.borrow_mut();
        if slot.as_ref().is_some_and(|b| !b.closed) {
            return Err("麦克风仍在停止");
        }
        core::mem::swap(&mut *slot, &mut fresh);
        Ok(())
    })
}

/// The voice task prepares one small block in thread mode. Waiting behind a
/// synchronous NAND job on the storage worker could exhaust the audio reserve.
pub fn replenish(id: u32, bytes: usize) -> Result<(), &'static str> {
    let mut block = ExternalBytes::try_zeroed(bytes).ok();
    // A late block remains with this task and drops outside the lock.
    BUFFER.lock(|b| match b.borrow_mut().as_mut() {
        Some(buffer) => buffer.supply_block(id, bytes, &mut block),
        None => Ok(()),
    })
}

pub fn take_recording(id: u32) -> Result<Buffer, &'static str> {
    BUFFER.lock(|b| {
        let mut b = b.borrow_mut();
        let recording = b
            .as_ref()
            .filter(|b| b.accepts(id) && b.closed)
            .ok_or("麦克风录音未结束")?;
        if let Some(error) = recording.error {
            return Err(error);
        }
        Ok(b.take().expect("closed recording"))
    })
}

pub fn release_closed() {
    let recording = BUFFER.lock(|b| {
        let mut b = b.borrow_mut();
        if b.as_ref().is_some_and(|b| b.closed) {
            b.take()
        } else {
            None
        }
    });
    drop(recording);
}
pub fn start(id: u32) -> Result<(), &'static str> {
    BUFFER.lock(|b| b.borrow_mut().as_mut().ok_or("语音缓冲未就绪")?.start(id))
}
pub fn ready(id: u32) {
    BUFFER.lock(|b| {
        if let Some(b) = b.borrow_mut().as_mut() {
            b.mark_ready(id);
        }
    });
}
pub fn finish(id: u32) {
    BUFFER.lock(|b| {
        if let Some(b) = b.borrow_mut().as_mut() {
            b.request_finish(id);
        }
    });
}
pub fn abort(id: u32) {
    BUFFER.lock(|b| {
        if let Some(b) = b.borrow_mut().as_mut() {
            b.abort(id);
        }
    });
}
pub fn close(id: u32, error: Option<&'static str>) {
    let sizes = BUFFER.lock(|b| {
        let mut slot = b.borrow_mut();
        let b = slot.as_mut().filter(|b| b.accepts(id) && !b.closed)?;
        b.close(id, error);
        Some((b.frames * 2, b.reserved_bytes()))
    });
    if let Some((pcm, reserved)) = sizes {
        log::info!("voice: capture session={id} pcm_bytes={pcm} reserved_bytes={reserved}");
    }
}
pub fn push(id: u32, pcm: &[u8]) -> Result<(), &'static str> {
    BUFFER.lock(|b| {
        b.borrow_mut()
            .as_mut()
            .ok_or("语音缓冲未就绪")?
            .push(id, pcm)
    })
}
pub fn status(id: u32) -> Result<Status, &'static str> {
    BUFFER.lock(|b| {
        let guard = b.borrow();
        let b = guard
            .as_ref()
            .filter(|b| b.accepts(id))
            .ok_or("过期的麦克风会话")?;
        Ok(Status {
            ready: b.ready,
            finish: b.finish,
            closed: b.closed,
            ms: b.milliseconds(),
            error: b.error,
            next_block_bytes: b.next_block_bytes(id),
        })
    })
}
