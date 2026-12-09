//! Native foreground task, with frame and LVGL acknowledgements from the UI task.
use super::{graphics::Publication, native};
use crate::apps::registry::LuaApp;
use alloc::{string::String, vec::Vec};
use app_host::ui::{UiCommand, UiReply};
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};
use critical_section::Mutex;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::Timer;

pub(super) unsafe fn alloc(layout: Layout) -> *mut u8 {
    unsafe { esp_alloc::HEAP.alloc_caps(esp_alloc::MemoryCapability::External.into(), layout) }
}

pub(super) unsafe fn dealloc(ptr: *mut u8, layout: Layout) {
    unsafe { esp_alloc::HEAP.dealloc(ptr, layout) }
}

pub(super) fn clock_us() -> u64 {
    esp_hal::time::Instant::now()
        .duration_since_epoch()
        .as_micros()
}

static START: Signal<CriticalSectionRawMutex, LuaApp> = Signal::new();
static STOP: AtomicBool = AtomicBool::new(false);
static MANAGEMENT: AtomicBool = AtomicBool::new(false);
static STATE: AtomicU8 = AtomicU8::new(0);
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub fn start(app: LuaApp) {
    if !MANAGEMENT.load(Ordering::Acquire) {
        STOP.store(false, Ordering::Release);
        START.signal(app);
        WAKE.signal(());
    }
}
pub fn stop() {
    STOP.store(true, Ordering::Release);
    START.reset();
    critical_section::with(|cs| FRAME.borrow_ref_mut(cs).take());
    LVGL_RELEASE.store(true, Ordering::Release);
    LVGL_READY.signal(());
    WAKE.signal(());
}
pub fn active_or_pending() -> bool {
    STATE.load(Ordering::Acquire) == 1 || START.signaled()
}
pub fn take_ended() -> bool {
    STATE
        .compare_exchange(2, 0, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}
pub async fn quiesce() {
    MANAGEMENT.store(true, Ordering::Release);
    stop();
    while STATE.load(Ordering::Acquire) == 1 {
        Timer::after_millis(1).await;
    }
}
pub fn release_management() {
    MANAGEMENT.store(false, Ordering::Release);
}

// The publication crosses the channel with its immutable pixel allocation;
// the UI borrows blit views without allocating descriptor lists per frame.
pub(super) static FRAME: Mutex<RefCell<Option<(u32, Publication)>>> =
    Mutex::new(RefCell::new(None));
static FRAME_TAKEN: Mutex<RefCell<Option<u32>>> = Mutex::new(RefCell::new(None));
pub(super) static FRAME_DONE: Signal<CriticalSectionRawMutex, u32> = Signal::new();
pub(super) static SCREEN_OPEN: AtomicBool = AtomicBool::new(false);
/// Leave a partial publication queued if only a full overwrite can proceed.
pub fn take_frame(full_screen_only: bool) -> Option<Publication> {
    critical_section::with(|cs| {
        let mut pending = FRAME.borrow_ref_mut(cs);
        if full_screen_only && pending.as_ref()?.1.full_screen_pixels().is_none() {
            return None;
        }
        let (id, frame) = pending.take()?;
        *FRAME_TAKEN.borrow_ref_mut(cs) = Some(id);
        Some(frame)
    })
}
pub fn frame_done() {
    if let Some(id) = critical_section::with(|cs| FRAME_TAKEN.borrow_ref_mut(cs).take()) {
        FRAME_DONE.signal(id);
        WAKE.signal(());
    }
}
pub fn screen_open() -> bool {
    SCREEN_OPEN.load(Ordering::Acquire)
}
// The native ABI handles pointer input through LVGL.
pub fn set_pointer(_: i32, _: i32, _: bool) {}
pub(super) fn publish_frame(id: u32, frame: Publication) {
    FRAME_DONE.reset();
    critical_section::with(|cs| *FRAME.borrow_ref_mut(cs) = Some((id, frame)));
}

static LVGL_REQUEST: Mutex<RefCell<Option<(u32, UiCommand)>>> = Mutex::new(RefCell::new(None));
pub(super) static LVGL_REPLY: Signal<CriticalSectionRawMutex, (u32, Result<UiReply, String>)> =
    Signal::new();
static LVGL_TAKEN: Mutex<RefCell<Option<u32>>> = Mutex::new(RefCell::new(None));
static LVGL_READY: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static LVGL_RELEASE: AtomicBool = AtomicBool::new(false);
pub fn take_lvgl_release() -> bool {
    LVGL_RELEASE.swap(false, Ordering::AcqRel)
}
pub fn lvgl_cleanup_pending() -> bool {
    LVGL_RELEASE.load(Ordering::Acquire) || STOP.load(Ordering::Acquire)
}
pub fn take_lvgl_command() -> Option<UiCommand> {
    critical_section::with(|cs| {
        let request = LVGL_REQUEST.borrow_ref_mut(cs).take();
        if STOP.load(Ordering::Acquire) || START.signaled() || MANAGEMENT.load(Ordering::Acquire) {
            return None;
        }
        request.map(|(id, command)| {
            *LVGL_TAKEN.borrow_ref_mut(cs) = Some(id);
            command
        })
    })
}
pub fn complete_lvgl(reply: Result<UiReply, String>) {
    if let Some(id) = critical_section::with(|cs| LVGL_TAKEN.borrow_ref_mut(cs).take()) {
        LVGL_REPLY.signal((id, reply));
        WAKE.signal(());
    }
}
pub async fn wait_lvgl_ready() {
    LVGL_READY.wait().await;
}
pub(super) fn publish_lvgl(id: u32, command: UiCommand) {
    LVGL_REPLY.reset();
    critical_section::with(|cs| *LVGL_REQUEST.borrow_ref_mut(cs) = Some((id, command)));
    LVGL_READY.signal(());
}
pub(super) fn controls_blocked() -> bool {
    STOP.load(Ordering::Acquire)
        || MANAGEMENT.load(Ordering::Acquire)
        || START.signaled()
        || crate::services::update::boot::device::active()
        || crate::services::update::task::busy()
        || crate::services::power::button_task::shutdown_requested()
}
pub(super) fn release_display() {
    SCREEN_OPEN.store(false, Ordering::Release);
    critical_section::with(|cs| {
        FRAME.borrow_ref_mut(cs).take();
        LVGL_REQUEST.borrow_ref_mut(cs).take();
    });
    LVGL_RELEASE.store(true, Ordering::Release);
    LVGL_READY.signal(());
}

pub(super) async fn wait_for_stop() {
    while !STOP.load(Ordering::Acquire) && !START.signaled() {
        WAKE.wait().await;
    }
}

pub(crate) use native::selftest;

#[embassy_executor::task]
pub async fn app_task() {
    loop {
        let app = START.wait().await;
        if MANAGEMENT.load(Ordering::Acquire) {
            continue;
        }
        STATE.store(1, Ordering::Release);
        let result = native::run(&app).await;
        if let Err(error) = result {
            log::warn!("ts[{}]: {error}", app.id);
        }
        // run returns only after the app state and executable have been released.
        STATE.store(
            if STOP.load(Ordering::Acquire) || START.signaled() {
                0
            } else {
                2
            },
            Ordering::Release,
        );
    }
}

pub(super) async fn read_package(
    app: &LuaApp,
    data_root: String,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let id = app.id.clone();
    let entry = app.entry.clone();
    crate::platform::runtime::executors::services::run(move || {
        ::fs::global::with(|vfs| {
            crate::apps::lifecycle::uninstall::ensure_ready(vfs, &id)
                .map_err(|_| ::fs::Errno::BUSY)?;
            let meta = vfs.stat(&entry)?;
            if meta.kind != ::fs::Kind::File || meta.size as usize > limit {
                return Err(::fs::Errno::INVAL);
            }
            vfs.create_dir_all(&data_root)?;
            vfs.read_file_exact(&entry, meta.size as usize)
        })
    })
    .await
    .map_err(|error| alloc::format!("package read: {error}"))
}
