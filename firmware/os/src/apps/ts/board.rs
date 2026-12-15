//! Device display services reached through the native application ABI.
use super::{
    abi,
    device::{self, clock_us, controls_blocked, publish_frame, FRAME, FRAME_DONE, SCREEN_OPEN},
    graphics::Graphics,
    host::HostError,
};
use app_host::esp_err;
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicU32, Ordering},
};
use embassy_time::Timer;

static NEXT_FRAME: AtomicU32 = AtomicU32::new(0);

pub(super) struct Board<'a> {
    pub(super) id: &'a str,
    pub(super) graphics: RefCell<Graphics>,
    first_frame: Cell<bool>,
}

impl<'a> Board<'a> {
    pub(super) fn new(id: &'a str) -> Self {
        Self {
            id,
            graphics: RefCell::new(Graphics::default()),
            first_frame: Cell::new(true),
        }
    }

    pub(super) fn print(&self, text: &str, warning: bool) {
        if warning {
            log::warn!("ts[{}]: {text}", self.id);
        } else {
            log::info!("ts[{}]> {text}", self.id);
        }
    }

    pub(super) fn open(&self) -> Result<abi::ScreenInfo, HostError> {
        use crate::services::display::geometry::{HEIGHT, WIDTH};
        if controls_blocked() {
            return Err(HostError::new(
                esp_err::INVALID_STATE,
                "application stopping",
            ));
        }
        self.graphics
            .borrow_mut()
            .open_screen(WIDTH as u16, HEIGHT as u16)?;
        SCREEN_OPEN.store(true, Ordering::Release);
        Ok(abi::ScreenInfo {
            width: WIDTH as u32,
            height: HEIGHT as u32,
            bpp: 16,
            buffers: 1,
        })
    }

    pub(super) fn close(&self) {
        self.graphics.borrow_mut().close_screen();
        SCREEN_OPEN.store(false, Ordering::Release);
        critical_section::with(|cs| FRAME.borrow_ref_mut(cs).take());
    }

    pub(super) async fn present(&self) -> Result<bool, HostError> {
        #[cfg(feature = "display-metrics")]
        let started = clock_us();
        let frame = self.graphics.borrow_mut().present_frame()?;
        let changed = frame.is_some();
        if let Some(frame) = frame {
            #[cfg(any(feature = "display-metrics", feature = "canvas-trace"))]
            let queued = clock_us();
            let id = NEXT_FRAME.fetch_add(1, Ordering::Relaxed);
            publish_frame(id, frame);
            loop {
                let ack = FRAME_DONE.wait().await;
                if ack.id == id {
                    #[cfg(feature = "canvas-trace")]
                    log::info!(
                        "display.ack id={} q={} take={} copy={} end={}",
                        id,
                        queued,
                        ack.taken,
                        ack.copied,
                        clock_us()
                    );
                    break;
                }
            }
            #[cfg(feature = "display-metrics")]
            {
                let end = clock_us();
                log::info!(
                    "display.present end={} prepare={} wait={}",
                    end,
                    queued.saturating_sub(started),
                    end.saturating_sub(queued)
                );
            }
        }
        self.graphics.borrow_mut().presented()?;
        if changed && self.first_frame.replace(false) {
            log::info!(
                "app first-frame id={} engine=native us={}",
                self.id,
                clock_us()
            );
        }
        Ok(changed)
    }

    pub(super) async fn sleep(millis: u32) {
        if millis == 0 {
            embassy_futures::yield_now().await;
        } else {
            Timer::after_millis(u64::from(millis)).await;
        }
    }
}

impl Drop for Board<'_> {
    fn drop(&mut self) {
        device::release_display();
    }
}
