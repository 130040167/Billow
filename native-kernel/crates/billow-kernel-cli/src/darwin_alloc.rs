//! Keep large, geometrically growing parser buffers from leaving dirty
//! pages in Darwin's malloc cache across configuration reloads. In a
//! standalone kernel with 50,000 rules, repeated realloc growth left
//! hundreds of MiB in empty "Malloc Large" regions after the buffers died.
//! Scope this workaround to the macOS executable. Libraries and extensions
//! must continue to use the allocator chosen by the host.

use std::alloc::{GlobalAlloc, Layout, System};

struct KernelAllocator;
struct CopyOnGrow;

// SAFETY: Both allocators forward allocation and deallocation to System,
// so either may free a block allocated by the other. CopyOnGrow uses
// GlobalAlloc's default resize (allocate, copy, then free).
unsafe impl GlobalAlloc for CopyOnGrow {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

// SAFETY: All methods preserve the caller's pointer, layout, and size
// requirements. Both resize paths leave the original block live on failure.
unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Only divert ordinary Vec doubling up to 32 MiB. Preserve the
        // system path for small blocks, exact increments, very large
        // resources and shrinking allocations.
        const MIB: usize = 1024 * 1024;
        if (MIB..=16 * MIB).contains(&layout.size()) && layout.size() * 2 == new_size {
            unsafe { CopyOnGrow.realloc(ptr, layout, new_size) }
        } else {
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }
}

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

#[cfg(test)]
mod tests {
    #[test]
    fn large_byte_buffers_keep_their_prefix_across_repeated_growth() {
        let mib = 1024 * 1024;
        let mut bytes = vec![1u8; mib];
        for n in [2, 4, 8] {
            bytes.resize(n * mib, n as u8);
        }
        for (chunk, value) in bytes.chunks_exact(mib).zip([1, 2, 4, 4, 8, 8, 8, 8]) {
            assert!(chunk.iter().all(|byte| *byte == value));
        }
    }

    #[test]
    fn doubling_preserves_aligned_contents_and_can_shrink_again() {
        #[derive(Clone, Copy)]
        #[repr(align(64))]
        struct Item([u8; 64]);

        let count = 1024 * 1024 / size_of::<Item>();
        let mut items: Vec<_> = (0..count).map(|n| Item([n as u8; 64])).collect();
        assert_eq!(items.capacity(), count);
        items.reserve_exact(count);
        assert_eq!(items.as_ptr().align_offset(64), 0);
        for (n, item) in items.iter().enumerate() {
            assert_eq!(item.0, [n as u8; 64]);
        }
        items.shrink_to_fit();
        assert_eq!(items.last().unwrap().0, [255; 64]);
    }
}
