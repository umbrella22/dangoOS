//! Foreground execution of one independently installed TypeScript AOT app.
use super::{
    abi,
    board::Board,
    device::{
        self, clock_us, controls_blocked, publish_lvgl, read_package, wait_for_stop, LVGL_REPLY,
    },
    host::{self, HostError},
    image, photos,
};
use crate::apps::registry::NativeApp;
use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{
    alloc::Layout,
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};
use embassy_futures::select::{select, Either};
use embedts_ui_rslvgl::wire;
use serde_json::{json, Value};

const JSON_ARGS_MAX: usize = 16 * 1024;
const JSON_REPLY_MAX: usize = 2 * 1024 * 1024;

struct Executable {
    ptr: NonNull<u8>,
    layout: Layout,
    entry: abi::Entry,
}

impl Executable {
    fn load(image: image::Image<'_>) -> Result<Self, String> {
        let layout = Layout::from_size_align(image.memory, 64).map_err(|_| "invalid image size")?;
        // SAFETY: layout is non-empty and bounded by Image::parse.
        let ptr =
            NonNull::new(unsafe { device::alloc(layout) }).ok_or("no PSRAM for native app")?;
        // SAFETY: unique, live allocation. Initialize its bytes before borrowing as a slice.
        unsafe {
            ptr.as_ptr().write_bytes(0, image.memory);
            let output = core::slice::from_raw_parts_mut(ptr.as_ptr(), image.memory);
            image.write(output, ptr.as_ptr() as u32);
        }
        // The image remains owned by this executor through every entry call.
        critical_section::with(|_| {
            // SAFETY: the ROM calls and register update do not allocate or acquire locks.
            unsafe { crate::platform::runtime::cores::with_other_parked(sync_instructions) }
        });
        // SAFETY: Image::parse checked the offset and the package uses the firmware ABI.
        // Machine code runs with the authority of the firmware.
        let entry =
            unsafe { core::mem::transmute::<*const u8, abi::Entry>(ptr.as_ptr().add(image.entry)) };
        Ok(Self { ptr, layout, entry })
    }
}

impl Drop for Executable {
    fn drop(&mut self) {
        // SAFETY: the module was stopped, and the allocation is no longer borrowed.
        unsafe { device::dealloc(self.ptr.as_ptr(), self.layout) };
    }
}

#[esp_hal::ram]
fn sync_instructions() {
    const L1_DCACHE: u32 = 1 << 4;
    const L1_ICACHES: u32 = (1 << 0) | (1 << 1);
    extern "C" {
        fn Cache_WriteBack_All(map: u32);
        fn Cache_Invalidate_All(map: u32);
    }
    // Same S31 ROM cache sequence and PSRAM instruction bus used by Espressif's
    // ELF adapter. The core rendezvous also excludes firmware NOR operations.
    unsafe {
        Cache_WriteBack_All(L1_DCACHE);
        Cache_Invalidate_All(L1_ICACHES);
        esp_hal::peripherals::CACHE::regs()
            .l1_icache_ctrl()
            .modify(|_, w| w.l1_icache_shut_ibus1().clear_bit());
        core::arch::asm!("fence.i", options(nostack));
    }
}

enum Wait {
    Sleep(u32),
    Present,
    Json(JsonRequest),
    View(Vec<u8>),
    Input(bool, u32),
}

struct JsonRequest {
    operation: String,
    args: String,
}

static NEXT_UI: AtomicU32 = AtomicU32::new(0);

fn stopped() -> HostError {
    HostError::new(app_host::esp_err::INVALID_STATE, "application stopped")
}

impl JsonRequest {
    async fn filesystem(self, root: String, assets: Option<String>) -> Result<String, HostError> {
        crate::platform::runtime::executors::services::run(move || {
            if controls_blocked() {
                return Err(stopped());
            }
            ::fs::global::with(|vfs| {
                Ok(match self.operation.as_str() {
                    "photos.list" => {
                        photos::list(vfs, &root, &self.args).map(|value| value.to_string())
                    }
                    "photos.remove" => {
                        photos::remove(vfs, &root, &self.args).map(|value| value.to_string())
                    }
                    operation => host::storage(
                        vfs,
                        &root,
                        assets.as_deref(),
                        operation,
                        &self.args,
                        JSON_REPLY_MAX,
                    ),
                })
            })
            .map_err(|error| HostError::new(error.0, format!("storage unavailable: {error}")))?
        })
        .await
    }
}

struct Session<'a> {
    board: Board<'a>,
    args: &'a str,
    assets: Option<String>,
    wait: Cell<Option<Wait>>,
    reply: Cell<i32>,
    service_reply: RefCell<Option<Result<Vec<u8>, HostError>>>,
    input_reply: RefCell<Option<super::motion::Packet>>,
}

impl Session<'_> {
    fn api(&self, args: &[u8]) -> abi::Api {
        abi::Api {
            context: core::ptr::from_ref(self).cast(),
            args: abi::Bytes::new(args),
            alloc: alloc_bytes,
            free: free_bytes,
            panic: app_panic,
            print,
            now_ms,
            surface: abi::Surface {
                open,
                close,
                begin,
                draw,
                text,
            },
            wait,
            reply,
            request_json,
            request_view,
            request_input,
            reply_service,
        }
    }

    fn result<T>(&self, result: Result<T, HostError>, ok: impl FnOnce(T) -> i32) -> i32 {
        match result {
            Ok(value) => ok(value),
            Err(error) => {
                self.board.print(&error.message, true);
                abi::FAILED
            }
        }
    }

    fn request(&self, request: Wait) -> i32 {
        let previous = self.wait.replace(Some(request));
        if previous.is_some() {
            self.wait.set(previous);
            return abi::FAILED;
        }
        abi::COMPLETE
    }

    async fn view(&self, request: Vec<u8>) -> Result<Vec<u8>, HostError> {
        if controls_blocked() {
            return Err(stopped());
        }
        if self.board.graphics.borrow().screen.is_some() {
            return Err(HostError::new(
                app_host::esp_err::INVALID_STATE,
                "framebuffer already owns screen",
            ));
        }
        let mount = request.first() == Some(&wire::MOUNT);
        let id = NEXT_UI.fetch_add(1, Ordering::Relaxed);
        publish_lvgl(id, request);
        let result = loop {
            let (received, reply) = LVGL_REPLY.wait().await;
            if received == id {
                break reply;
            }
        };
        let reply = result.map_err(|error| HostError::new(app_host::esp_err::FAIL, error))?;
        if mount {
            self.board.graphics.borrow_mut().ui = true;
            log::info!(
                "app first-frame id={} engine=native-ui us={}",
                self.board.id,
                clock_us()
            );
        }
        Ok(reply)
    }

    async fn draw_photo(&self, args: &str, root: &str) -> Result<Value, HostError> {
        let draw = photos::Draw::parse(root, args)?;
        let x = draw.x;
        let y = draw.y;
        let max_width = draw.width;
        let max_height = draw.height;
        let frame = crate::platform::runtime::executors::services::run(move || {
            if controls_blocked() {
                return None;
            }
            let bytes = ::fs::global::with(|vfs| draw.read(vfs)).ok()?;
            draw.decode(bytes).ok()
        })
        .await;
        if controls_blocked() {
            return Err(stopped());
        }
        let Some(frame) = frame else {
            return Ok(Value::Bool(false));
        };
        self.board.graphics.borrow_mut().photo(
            x + i32::from((max_width - frame.width) / 2),
            y + i32::from((max_height - frame.height) / 2),
            &frame,
        )?;
        Ok(Value::Bool(true))
    }

    async fn json(&self, request: JsonRequest, root: &str) -> Result<Vec<u8>, HostError> {
        use crate::apps::host_device as device;
        use app_host::{HapticPreset, HardwareRequest};
        if controls_blocked() {
            return Err(stopped());
        }
        let album = self.board.id == "photo";
        let args = request.args.as_str();
        let value = match request.operation.as_str() {
            "photos.draw" if album => self.draw_photo(args, root).await?,
            "photos.list" | "photos.remove" if album => {
                let reply = request.filesystem(root.into(), None).await?;
                if reply.len() > JSON_REPLY_MAX {
                    return Err(host::invalid("album reply exceeds maximum size"));
                }
                return Ok(reply.into_bytes());
            }
            op if op.starts_with("storage.") => {
                return request
                    .filesystem(root.into(), self.assets.clone())
                    .await
                    .map(String::into_bytes);
            }
            "system.supports" => {
                let args = host::arguments(args)?;
                host::count(&args, 2)?;
                let name = host::text(&args[0])?;
                let version = host::unsigned_integer(&args[1])
                    .ok_or_else(|| host::invalid("invalid service version"))?;
                json!(super::capabilities::supports(self.board.id, name, version))
            }
            "app.string_arg" => {
                let args = host::arguments(args)?;
                host::count(&args, 1)?;
                let app_args: Value = serde_json::from_str(self.args).unwrap_or(Value::Null);
                json!(app_args[host::text(&args[0])?].as_str().unwrap_or(""))
            }
            "app.rgb_arg" => {
                let args = host::arguments(args)?;
                host::count(&args, 2)?;
                let app_args: Value = serde_json::from_str(self.args).unwrap_or(Value::Null);
                let fallback = host::unsigned_integer(&args[1])
                    .filter(|&rgb| rgb <= 0xffffff)
                    .ok_or_else(|| host::invalid("invalid RGB fallback"))?;
                json!(host::rgb_argument(&app_args[host::text(&args[0])?]).unwrap_or(fallback))
            }
            "hardware.button" => {
                let args = host::arguments(args)?;
                host::count(&args, 1)?;
                let pin = host::unsigned_integer(&args[0])
                    .filter(|&gpio| gpio <= 63)
                    .ok_or_else(|| host::invalid("invalid button GPIO"))?;
                json!(host::button_pressed(&device::hardware_snapshot(), pin))
            }
            "hardware.snapshot" => {
                host::count(&host::arguments(args)?, 0)?;
                json!(device::hardware_snapshot())
            }
            "hardware.feedback" => {
                host::count(&host::arguments(args)?, 0)?;
                let lights = device::hardware_request(HardwareRequest::LedFrame([[24, 12, 0]; 6]));
                let haptic =
                    device::hardware_request(HardwareRequest::Haptic(HapticPreset::Satisfied));
                json!(lights.is_ok() || haptic.is_ok())
            }
            "audio.tone" => {
                let args = host::arguments(args)?;
                host::count(&args, 2)?;
                let accepted = host::unsigned_integer(&args[0])
                    .zip(host::unsigned_integer(&args[1]))
                    .is_some_and(|(hz, ms)| crate::services::audio::task::play_tone(hz, ms));
                json!(accepted)
            }
            _ => return Err(host::invalid("unsupported native host operation")),
        };
        Ok(value.to_string().into_bytes())
    }

    async fn service(&self, pending: Wait, root: &str) -> bool {
        let wait = match pending {
            Wait::Json(request) => {
                // Finish any accepted file operation before starting a new instance.
                let result = self.json(request, root).await;
                self.service_reply.replace(Some(result));
                return !controls_blocked();
            }
            Wait::Input(motion, timeout) => {
                let read = super::motion::read(
                    motion,
                    timeout,
                    LIVE.load(Ordering::Relaxed),
                    PEAK.load(Ordering::Relaxed),
                );
                let result = match select(wait_for_stop(), read).await {
                    Either::First(()) => return false,
                    Either::Second(bytes) => bytes,
                };
                self.input_reply.replace(Some(result));
                return !controls_blocked();
            }
            Wait::View(request) => {
                let result = match select(wait_for_stop(), self.view(request)).await {
                    Either::First(()) => return false,
                    Either::Second(result) => result,
                };
                self.service_reply.replace(Some(result));
                return !controls_blocked();
            }
            Wait::Sleep(ms) => {
                select(wait_for_stop(), async {
                    Board::sleep(ms).await;
                    abi::COMPLETE
                })
                .await
            }
            Wait::Present => {
                select(wait_for_stop(), async {
                    self.result(self.board.present().await, i32::from)
                })
                .await
            }
        };
        match wait {
            Either::First(()) => false,
            Either::Second(reply) => {
                self.reply.set(reply);
                !controls_blocked()
            }
        }
    }
}

// ABI callbacks borrow the live Session only while the module is executing.
unsafe fn session<'a>(context: *const c_void) -> &'a Session<'a> {
    unsafe { &*context.cast::<Session<'a>>() }
}

// Only the foreground task calls the app allocator; host allocations are excluded.
static LIVE: AtomicU32 = AtomicU32::new(0);
static PEAK: AtomicU32 = AtomicU32::new(0);
static ALLOCS: AtomicU32 = AtomicU32::new(0);
extern "C" fn alloc_bytes(size: usize, align: usize) -> *mut u8 {
    if size == 0 {
        return core::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(size, align) else {
        return core::ptr::null_mut();
    };
    // SAFETY: layout is valid and non-zero.
    let ptr = unsafe { device::alloc(layout) };
    if !ptr.is_null() {
        let live = LIVE.fetch_add(size as u32, Ordering::Relaxed) + size as u32;
        PEAK.fetch_max(live, Ordering::Relaxed);
        ALLOCS.fetch_add(1, Ordering::Relaxed);
    }
    ptr
}

unsafe extern "C" fn free_bytes(ptr: *mut u8, size: usize, align: usize) {
    if size == 0 || ptr.is_null() {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(size, align) {
        // SAFETY: the app must return the original allocation and layout.
        unsafe { device::dealloc(ptr, layout) };
        LIVE.fetch_sub(size as u32, Ordering::Relaxed);
    }
}

extern "C" fn app_panic() -> ! {
    panic!("native TS module panicked");
}

unsafe extern "C" fn print(context: *const c_void, bytes: abi::Bytes, warning: bool) {
    let session = unsafe { session(context) };
    let message = core::str::from_utf8(unsafe { bytes.as_slice() }).unwrap_or("invalid app text");
    session.board.print(message, warning);
}

unsafe extern "C" fn now_ms(_context: *const c_void) -> u64 {
    clock_us() / 1000
}

unsafe extern "C" fn open(context: *const c_void, info: *mut abi::ScreenInfo) -> i32 {
    let session = unsafe { session(context) };
    session.result(session.board.open(), |output| {
        // SAFETY: the module supplied an exclusive, writable ABI record.
        unsafe {
            info.write(output);
        };
        abi::COMPLETE
    })
}

unsafe extern "C" fn close(context: *const c_void) {
    unsafe { session(context) }.board.close();
}

unsafe extern "C" fn begin(context: *const c_void, color: u32) -> i32 {
    let session = unsafe { session(context) };
    session.result(
        session.board.graphics.borrow_mut().begin_frame(Some(color)),
        |()| abi::COMPLETE,
    )
}

unsafe extern "C" fn draw(context: *const c_void, operation: abi::Draw) -> i32 {
    let session = unsafe { session(context) };
    session.result(session.board.graphics.borrow_mut().draw(operation), |()| {
        abi::COMPLETE
    })
}

unsafe extern "C" fn text(
    context: *const c_void,
    x: i32,
    y: i32,
    bytes: abi::Bytes,
    size: i32,
    color: u32,
) -> i32 {
    let Ok(text) = core::str::from_utf8(unsafe { bytes.as_slice() }) else {
        return abi::FAILED;
    };
    let session = unsafe { session(context) };
    session.result(
        session
            .board
            .graphics
            .borrow_mut()
            .text_default_font(x, y, text, size, color),
        |()| abi::COMPLETE,
    )
}

unsafe extern "C" fn wait(context: *const c_void, kind: u32, value: u32) -> i32 {
    let session = unsafe { session(context) };
    let wait = match kind {
        abi::WAIT_SLEEP => Wait::Sleep(value),
        abi::WAIT_PRESENT => Wait::Present,
        _ => return abi::FAILED,
    };
    session.request(wait)
}

unsafe extern "C" fn reply(context: *const c_void) -> i32 {
    unsafe { session(context) }.reply.replace(abi::FAILED)
}

unsafe extern "C" fn request_json(
    context: *const c_void,
    operation: abi::Bytes,
    args: abi::Bytes,
) -> i32 {
    let session = unsafe { session(context) };
    if args.len > JSON_ARGS_MAX || operation.len > 64 {
        return abi::FAILED;
    }
    let Ok(operation) = core::str::from_utf8(unsafe { operation.as_slice() }) else {
        return abi::FAILED;
    };
    let Ok(args) = core::str::from_utf8(unsafe { args.as_slice() }) else {
        return abi::FAILED;
    };
    request_service(
        session,
        Wait::Json(JsonRequest {
            operation: operation.into(),
            args: args.into(),
        }),
    )
}

unsafe extern "C" fn request_view(context: *const c_void, bytes: abi::Bytes) -> i32 {
    if bytes.len == 0 || bytes.len > wire::REQUEST_BYTES_MAX {
        return abi::FAILED;
    }
    request_service(
        unsafe { session(context) },
        Wait::View(unsafe { bytes.as_slice() }.to_vec()),
    )
}

unsafe extern "C" fn request_input(context: *const c_void, kind: u32, timeout_ms: u32) -> i32 {
    if kind > 1 {
        return abi::FAILED;
    }
    request_service(
        unsafe { session(context) },
        Wait::Input(kind == 1, timeout_ms),
    )
}

fn request_service(session: &Session<'_>, request: Wait) -> i32 {
    let status = session.request(request);
    if status == abi::COMPLETE {
        session.service_reply.replace(None);
        session.input_reply.replace(None);
    }
    status
}

unsafe extern "C" fn reply_service(context: *const c_void, output: *mut abi::ServiceReply) {
    let session = unsafe { session(context) };
    let reply = session.service_reply.borrow();
    let input = session.input_reply.borrow();
    let (code, bytes) = match reply.as_ref() {
        Some(Ok(value)) => (abi::COMPLETE, value.as_slice()),
        Some(Err(error)) => (error.code, error.message.as_bytes()),
        None => match input.as_ref() {
            Some(packet) => (abi::COMPLETE, packet.as_slice()),
            None => (abi::FAILED, b"missing native host reply".as_slice()),
        },
    };
    // The module reads this borrowed span before its next request.
    unsafe {
        output.write(abi::ServiceReply {
            code,
            bytes: abi::Bytes::new(bytes),
        })
    };
}

pub(super) async fn run(app: &NativeApp) -> Result<(), String> {
    let root = format!("/data/appdata/{}", app.id);
    let bytes = read_package(app, root.clone()).await?;
    if controls_blocked() {
        return Ok(());
    }
    let program = Executable::load(image::Image::parse(&bytes)?)?;
    drop(bytes);
    let session = Session {
        board: Board::new(&app.id),
        args: &app.args_json,
        assets: ["/data/apps", "/system/apps"]
            .into_iter()
            .map(|dir| format!("{dir}/{}", app.id))
            .find(|dir| {
                app.entry
                    .strip_prefix(dir.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            }),
        wait: Cell::new(None),
        reply: Cell::new(abi::FAILED),
        service_reply: RefCell::new(None),
        input_reply: RefCell::new(None),
    };
    let api = session.api(app.args_json.as_bytes());
    let mut state = core::ptr::null_mut();

    super::motion::reset();
    for counter in [&LIVE, &PEAK, &ALLOCS] {
        counter.store(0, Ordering::Relaxed);
    }
    log::info!("native app start id={}", app.id);
    let started = clock_us();
    // SAFETY: the loaded code, Api and state are live for the whole run. This
    // task polls the module serially. No Rust future crosses the ABI.
    let initial = unsafe { (program.entry)(abi::START, &api, &mut state) };
    let mut longest = clock_us().saturating_sub(started);
    let run = async {
        let mut status = initial;
        loop {
            match status {
                abi::COMPLETE => return Ok(()),
                abi::PENDING => {}
                _ => return Err("native app returned an error".into()),
            }
            let wait = session
                .wait
                .take()
                .ok_or("native app suspended without a host request")?;
            if !session.service(wait, &root).await {
                return Ok(());
            }
            let started = clock_us();
            // SAFETY: same live module and state, after completing its pending request.
            status = unsafe { (program.entry)(abi::POLL, &api, &mut state) };
            longest = longest.max(clock_us().saturating_sub(started));
        }
    };
    let result = run.await;
    // SAFETY: the host request has finished or released its waiter. Drop module
    // state while its code and allocator callbacks are still live.
    let stopped = unsafe { (program.entry)(abi::STOP, &api, &mut state) };
    super::motion::reset();
    log::info!(
        "native stats id={} live={} peak={} allocs={} max_poll_us={}",
        app.id,
        LIVE.load(Ordering::Relaxed),
        PEAK.load(Ordering::Relaxed),
        ALLOCS.load(Ordering::Relaxed),
        longest
    );
    session.board.close();
    crate::services::feedback::lights::app_release();
    log::info!(
        "native app stop id={} ok={}",
        app.id,
        stopped == abi::COMPLETE && state.is_null()
    );
    if stopped != abi::COMPLETE || !state.is_null() {
        return Err("native app did not release its state".into());
    }
    result
}

/// Exercise the same validation, PSRAM mapping and instruction-cache path used
/// by installed apps before marking this firmware ready.
pub(crate) fn selftest() -> bool {
    const RESULT: u32 = 42;
    let mut bytes = [0; 44];
    bytes[..8].copy_from_slice(b"DGTSAOT\0");
    for (slot, word) in bytes[8..].chunks_exact_mut(4).zip([
        image::ABI_VERSION,
        0,
        8,
        8,
        0,
        8,
        0,
        (RESULT << 20) | 0x513, // addi a0, zero, 42
        0x8067,                 // ret
    ]) {
        slot.copy_from_slice(&word.to_le_bytes());
    }
    let Ok(program) = image::Image::parse(&bytes).and_then(Executable::load) else {
        return false;
    };
    // The self-test code only sets the return register and ignores its arguments.
    unsafe {
        (program.entry)(abi::START, core::ptr::null(), core::ptr::null_mut()) == RESULT as i32
    }
}
