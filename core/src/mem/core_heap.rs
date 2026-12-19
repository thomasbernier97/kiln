//! The running core's heap: what `Box`, `Vec` and friends use.
//!
//! It starts empty and grows on demand by taking blocks of at least 2 MiB
//! from the physical allocator, reached through the direct map. Memory is
//! not yet handed back to the physical allocator.

use core::alloc::{GlobalAlloc, Layout};

use super::frame::{FRAME_SIZE, MAX_ORDER, ORDER_2M};
use super::heap::{Heap, HeapStats};
use super::physical::{alloc_frames, phys_to_virt};
use crate::sync::SpinLock;

static HEAP: SpinLock<Heap> = SpinLock::new(Heap::new());

struct CoreAllocator;

#[global_allocator]
static ALLOCATOR: CoreAllocator = CoreAllocator;

/// The order of the physical block needed to satisfy `layout` for certain.
fn growth_order(layout: Layout) -> Option<usize> {
    let bytes = layout.size().checked_add(layout.align())?.checked_add(64)?;
    let frames = bytes.div_ceil(FRAME_SIZE as usize);
    let order = frames.next_power_of_two().trailing_zeros() as usize;
    (order <= MAX_ORDER).then_some(order.max(ORDER_2M))
}

// SAFETY: `alloc` returns either null or a block from `Heap::alloc`, which
// is unused memory of at least the requested size and alignment; `dealloc`
// passes blocks back to the same heap. The lock makes both safe to call
// from any CPU.
unsafe impl GlobalAlloc for CoreAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut heap = HEAP.lock();
        let pointer = heap.alloc(layout);
        if !pointer.is_null() {
            return pointer;
        }
        let Some(order) = growth_order(layout) else {
            return core::ptr::null_mut();
        };
        let Some(phys) = alloc_frames(order) else {
            return core::ptr::null_mut();
        };
        // SAFETY: the block was just allocated, so nothing else uses it; it
        // is mapped read+write through the direct map and is never freed.
        unsafe { heap.add_region(phys_to_virt(phys), (FRAME_SIZE as usize) << order) };
        heap.alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller guarantees `pointer` came from `alloc` above
        // with this layout, which means from this heap.
        unsafe { HEAP.lock().dealloc(pointer, layout) };
    }
}

pub fn heap_stats() -> HeapStats {
    HEAP.lock().stats()
}

#[cfg(target_os = "none")]
mod tests {
    use alloc::boxed::Box;
    use alloc::format;
    use alloc::vec::Vec;

    use super::*;

    crate::core_test! {
        fn boxes_vectors_and_strings_work() {
            let boxed = Box::new(0x1234_5678_u64);
            assert_eq!(*boxed, 0x1234_5678);

            let mut numbers = Vec::new();
            for i in 0..100_000u64 {
                numbers.push(i);
            }
            assert_eq!(numbers.iter().sum::<u64>(), 100_000 * 99_999 / 2);

            let text = format!("{}-{}", "kiln", numbers.len());
            assert_eq!(text, "kiln-100000");
        }
    }

    crate::core_test! {
        fn freed_heap_memory_is_reused() {
            let size = 64 * 1024;
            let first = Vec::<u8>::with_capacity(size);
            let address = first.as_ptr() as usize;
            let free_while_held = heap_stats().free_bytes;
            drop(first);
            assert_eq!(heap_stats().free_bytes, free_while_held + size);
            let second = Vec::<u8>::with_capacity(size);
            assert_eq!(second.as_ptr() as usize, address);
        }
    }

    crate::core_test! {
        fn large_and_aligned_allocations_work() {
            // Bigger than one 2 MiB growth step.
            let mut big = alloc::vec![0u8; 5 * 1024 * 1024];
            big[0] = 1;
            *big.last_mut().unwrap() = 2;
            assert_eq!(big.iter().map(|b| u64::from(*b)).sum::<u64>(), 3);

            #[repr(align(4096))]
            struct PageAligned([u8; 4096]);
            let page = Box::new(PageAligned([7; 4096]));
            assert!((&raw const *page as usize).is_multiple_of(4096));
            assert_eq!(page.0[4095], 7);
        }
    }

    crate::core_test! {
        fn impossible_allocations_fail_without_crashing() {
            let mut huge = Vec::<u8>::new();
            assert!(huge.try_reserve_exact(1 << 40).is_err());
        }
    }
}
