//! Native host callbacks. Rust-owned types stay on their side of this boundary.
pub const VERSION: u32 = 4;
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

    /// # Safety
    /// The caller supplies a non-null readable range for the duration of the borrow.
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

// display.waveform v1: keep ABI 4's by-value Draw and never send a pointer.
// Word 0 = signed (x, step), remaining words = pairs of signed ordinates.
// Adjacent batches repeat one endpoint, not a segment.
const WAVE_BASE: i32 = 0x100;
pub const WAVE_POINTS: usize = 10;
impl Draw {
    pub fn waveform(x: i16, step: i16, ys: &[i16], color: u32) -> Option<Self> {
        if !(2..=WAVE_POINTS).contains(&ys.len()) {
            return None;
        }
        let mut coordinates = [0; 6];
        coordinates[0] = i32::from(x as u16) | (i32::from(step) << 16);
        for (i, &y) in ys.iter().enumerate() {
            coordinates[1 + i / 2] |= i32::from(y as u16) << (16 * (i % 2));
        }
        Some(Self {
            operation: WAVE_BASE + ys.len() as i32,
            coordinates,
            color,
        })
    }

    pub fn waveform_lines(&self) -> Option<impl Iterator<Item = [i32; 6]> + '_> {
        let n = usize::try_from(self.operation.checked_sub(WAVE_BASE)?).ok()?;
        if !(2..=WAVE_POINTS).contains(&n) {
            return None;
        }
        let start = i32::from(self.coordinates[0] as i16);
        let step = self.coordinates[0] >> 16;
        let y = move |i: usize| i32::from((self.coordinates[1 + i / 2] >> (16 * (i % 2))) as i16);
        Some((1..n).map(move |i| {
            let x = start + i as i32 * step;
            [x - step, y(i - 1), x, y(i), 0, 0]
        }))
    }
}

#[repr(C)]
pub struct ScreenInfo {
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
    pub buffers: u32,
}

#[repr(C)]
pub struct ServiceReply {
    pub code: i32,
    // Borrowed until the following host request, or until STOP.
    pub bytes: Bytes,
}

#[repr(C)]
pub struct Surface {
    // A host without a pixel surface rejects open.
    pub open: unsafe extern "C" fn(*const c_void, *mut ScreenInfo) -> i32,
    pub close: unsafe extern "C" fn(*const c_void),
    pub begin: unsafe extern "C" fn(*const c_void, u32) -> i32,
    pub draw: unsafe extern "C" fn(*const c_void, Draw) -> i32,
    pub text: unsafe extern "C" fn(*const c_void, i32, i32, Bytes, i32, u32) -> i32,
}

#[repr(C)]
pub struct Api {
    // Instance, allocation, diagnostics and clock.
    pub context: *const c_void,
    pub args: Bytes,
    pub alloc: extern "C" fn(usize, usize) -> *mut u8,
    pub free: unsafe extern "C" fn(*mut u8, usize, usize),
    pub panic: extern "C" fn() -> !,
    pub print: unsafe extern "C" fn(*const c_void, Bytes, bool),
    pub now_ms: unsafe extern "C" fn(*const c_void) -> u64,
    pub surface: Surface,
    // Sleep and surface present share the one-in-flight wait slot.
    pub wait: unsafe extern "C" fn(*const c_void, u32, u32) -> i32,
    pub reply: unsafe extern "C" fn(*const c_void) -> i32,
    // Async storage, input and View services share a reply slot.
    pub request_json: unsafe extern "C" fn(*const c_void, Bytes, Bytes) -> i32,
    pub request_view: unsafe extern "C" fn(*const c_void, Bytes) -> i32,
    // Two device words (opcode, argument); see embedts-device::wire.
    pub request_device: unsafe extern "C" fn(*const c_void, u32, u32) -> i32,
    pub reply_service: unsafe extern "C" fn(*const c_void, *mut ServiceReply),
}

#[cfg(target_pointer_width = "32")]
const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(size_of::<Api>() == 76);
    assert!(offset_of!(Api, surface) == 32);
    assert!(size_of::<Surface>() == 20);
    assert!(offset_of!(Api, wait) == 52);
    assert!(offset_of!(Api, request_json) == 60);
    assert!(offset_of!(Api, request_view) == 64);
    assert!(offset_of!(Api, request_device) == 68);
    assert!(offset_of!(Api, reply_service) == 72);
};

pub type Entry = unsafe extern "C" fn(u32, *const Api, *mut *mut c_void) -> i32;
