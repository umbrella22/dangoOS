//! Wire types shared by the native App and dangoOS. Rust-owned types stay on their side.
use core::ffi::c_void;

pub const START: u32 = 0;
pub const POLL: u32 = 1;
pub const STOP: u32 = 2;
pub const PENDING: i32 = 1;
pub const COMPLETE: i32 = 0;
pub const FAILED: i32 = -1;
pub const WAIT_SLEEP: u32 = 0;
pub const WAIT_PRESENT: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Bytes {
    pub ptr: *const u8,
    pub len: usize,
}

impl Bytes {
    pub fn new(bytes: &[u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }

    // The caller supplies a live range for the duration of the borrow.
    pub unsafe fn as_slice<'a>(self) -> &'a [u8] {
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Draw {
    pub operation: i32,
    pub coordinates: [i32; 6],
    pub color: u32,
}

#[repr(C)]
pub struct ScreenInfo {
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
    pub buffers: u32,
}

#[repr(C)]
pub struct JsonReply {
    pub code: i32,
    // Borrowed until the following host request, or until STOP.
    pub bytes: Bytes,
}

#[repr(C)]
pub struct Api {
    pub context: *const c_void,
    pub args: Bytes,
    pub alloc: extern "C" fn(usize, usize) -> *mut u8,
    pub free: unsafe extern "C" fn(*mut u8, usize, usize),
    pub panic: extern "C" fn() -> !,
    pub print: unsafe extern "C" fn(*const c_void, Bytes, bool),
    pub now_ms: unsafe extern "C" fn(*const c_void) -> u64,
    pub open: unsafe extern "C" fn(*const c_void, *mut ScreenInfo) -> i32,
    pub close: unsafe extern "C" fn(*const c_void),
    pub begin: unsafe extern "C" fn(*const c_void, u32) -> i32,
    pub draw: unsafe extern "C" fn(*const c_void, Draw) -> i32,
    pub text: unsafe extern "C" fn(*const c_void, i32, i32, Bytes, i32, u32) -> i32,
    pub wait: unsafe extern "C" fn(*const c_void, u32, u32) -> i32,
    pub reply: unsafe extern "C" fn(*const c_void) -> i32,
    pub request_json: unsafe extern "C" fn(*const c_void, Bytes, Bytes) -> i32,
    pub reply_json: unsafe extern "C" fn(*const c_void, *mut JsonReply),
}

pub type Entry = unsafe extern "C" fn(u32, *const Api, *mut *mut c_void) -> i32;
