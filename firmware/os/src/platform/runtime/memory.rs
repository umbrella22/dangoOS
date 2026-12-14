//! Heap allocations with stable addresses; no large temporary pixel arrays.

use alloc::alloc::handle_alloc_error;
use core::{alloc::Layout, ptr::NonNull};

pub struct PixelMemory {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl PixelMemory {
    pub fn new(bytes: usize, external: bool) -> Self {
        Self::try_new(bytes, external).unwrap_or_else(|| {
            handle_alloc_error(
                Layout::from_size_align(bytes, 128).expect("pixel allocation layout"),
            )
        })
    }

    pub fn try_new(bytes: usize, external: bool) -> Option<Self> {
        let memory = Self::allocate(bytes, external)?;
        // Clear row padding too, before LVGL callbacks can expose it as a slice.
        unsafe { memory.as_ptr().write_bytes(0, bytes) };
        Some(memory)
    }

    pub fn try_from_slice(source: &[u8], external: bool) -> Option<Self> {
        let memory = Self::allocate(source.len(), external)?;
        unsafe {
            memory
                .as_ptr()
                .copy_from_nonoverlapping(source.as_ptr(), source.len())
        };
        Some(memory)
    }

    fn allocate(bytes: usize, external: bool) -> Option<Self> {
        if bytes == 0 {
            return None;
        }
        let layout = Layout::from_size_align(bytes, 128).ok()?;
        #[cfg(target_os = "none")]
        let ptr = unsafe {
            let capability = if external {
                esp_alloc::MemoryCapability::External
            } else {
                esp_alloc::MemoryCapability::Internal
            };
            esp_alloc::HEAP.alloc_caps(capability.into(), layout)
        };
        #[cfg(not(target_os = "none"))]
        let ptr = {
            let _ = external;
            unsafe { alloc::alloc::alloc(layout) }
        };
        let ptr = NonNull::new(ptr)?;
        Some(Self { ptr, layout })
    }

    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }
    pub(crate) fn as_bytes(&self) -> &[u8] {
        // Both constructors initialize the entire allocation. The slice cannot
        // outlive its owner; callers of as_ptr must respect this shared borrow.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len()) }
    }
    pub fn len(&self) -> usize {
        self.layout.size()
    }
}

impl Drop for PixelMemory {
    fn drop(&mut self) {
        #[cfg(target_os = "none")]
        unsafe {
            core::alloc::GlobalAlloc::dealloc(&esp_alloc::HEAP, self.ptr.as_ptr(), self.layout);
        }
        #[cfg(not(target_os = "none"))]
        unsafe {
            alloc::alloc::dealloc(self.ptr.as_ptr(), self.layout)
        };
    }
}
