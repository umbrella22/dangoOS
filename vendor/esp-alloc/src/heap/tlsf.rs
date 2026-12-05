use core::{alloc::Layout, ptr::NonNull};

use rlsf::Tlsf;

// TODO: make this configurable
type Heap = Tlsf<'static, usize, usize, { usize::BITS as usize }, { usize::BITS as usize }>;

pub(crate) struct TlsfHeap {
    heap: Heap,
    pool_start: usize,
    pool_end: usize,
    block_bytes: usize,
    occupied_blocks: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BlockStats {
    pub used: usize,
    pub free: usize,
    pub largest: usize,
    pub occupied_blocks: usize,
    pub free_blocks: usize,
}

impl TlsfHeap {
    #[cfg(test)]
    fn blocks(&self) -> impl Iterator<Item = rlsf::BlockInfo<'_>> {
        let start = NonNull::new(self.pool_start as *mut u8).expect("non-null TLSF pool");
        let pool = NonNull::slice_from_raw_parts(start, self.size());
        // The pool may contain live writable allocations and uninitialized bytes.
        // Pass the original raw range; TLSF only borrows its own block headers.
        unsafe { self.heap.iter_blocks(pool) }
    }

    pub fn block_stats(&self) -> BlockStats {
        BlockStats {
            used: self.used(),
            free: self.free(),
            largest: self.heap.largest_free_payload(),
            occupied_blocks: self.occupied_blocks,
            free_blocks: self.heap.free_list_totals().1,
        }
    }

    /// Independent oracle for host regression tests.
    #[cfg(test)]
    pub(crate) fn walked_stats(&self) -> BlockStats {
        let mut stats = BlockStats {
            used: 0,
            free: 0,
            largest: 0,
            occupied_blocks: 0,
            free_blocks: 0,
        };
        for block in self.blocks() {
            if block.is_occupied() {
                stats.used += block.size();
                stats.occupied_blocks += 1;
            } else {
                stats.free += block.max_payload_size();
                stats.free_blocks += 1;
                stats.largest = stats.largest.max(block.max_payload_size());
            }
        }
        stats
    }

    pub unsafe fn new(heap_bottom: *mut u8, size: usize) -> Self {
        let mut heap = Heap::new();

        let start = NonNull::new(heap_bottom).expect("non-null TLSF pool");
        let block = NonNull::slice_from_raw_parts(start, size);
        let actual_size = unsafe { heap.insert_free_block_ptr(block).unwrap() };

        Self {
            block_bytes: heap.free_list_totals().0,
            occupied_blocks: 0,
            heap,
            pool_start: heap_bottom as usize,
            pool_end: heap_bottom as usize + actual_size.get(),
        }
    }

    pub fn size(&self) -> usize {
        self.pool_end - self.pool_start
    }

    pub fn used(&self) -> usize {
        self.block_bytes - self.heap.free_list_totals().0
    }

    pub fn free(&self) -> usize {
        let (bytes, blocks) = self.heap.free_list_totals();
        bytes - blocks * (rlsf::GRANULARITY / 2)
    }

    pub fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let ptr = self.heap.allocate(layout)?;
        self.occupied_blocks += 1;
        Some(ptr)
    }

    pub(crate) fn contains(&self, ptr: NonNull<u8>) -> bool {
        let address = ptr.addr().get();
        self.pool_start <= address && address < self.pool_end
    }

    /// Resizing retains this pool and the original alignment. Failure leaves
    /// the allocation untouched; TLSF attempts in-place resize before moving.
    pub(crate) unsafe fn reallocate(
        &mut self,
        ptr: NonNull<u8>,
        layout: Layout,
    ) -> Option<NonNull<u8>> {
        unsafe { self.heap.reallocate(ptr, layout) }
    }

    pub(crate) unsafe fn try_deallocate(&mut self, ptr: NonNull<u8>, layout: Layout) -> bool {
        let addr = ptr.addr().get();
        if self.pool_start <= addr && self.pool_end > addr {
            unsafe { self.heap.deallocate(ptr, layout.align()) };
            self.occupied_blocks -= 1;
            true
        } else {
            false
        }
    }
}
