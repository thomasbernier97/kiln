//! The running core's heap: what `Box`, `Vec` and friends use.
//!
//! Small allocations (up to 2048 bytes) come from the calling core's own
//! pools, with no lock. Larger ones, and refills of the pools, come from
//! one shared heap behind a lock. The shared heap starts empty and grows
//! on demand by taking blocks of at least 2 MiB from the physical
//! allocator. A pool that collects more free blocks than it needs hands a
//! batch to lists all cores share, and a pool that runs dry looks there
//! first. The shared heap does not yet hand memory back to the physical
//! allocator.

use core::alloc::{GlobalAlloc, Layout};

use super::frame::{FRAME_SIZE, MAX_ORDER, ORDER_2M};
use super::heap::{Heap, HeapStats};
use super::physical::{alloc_frames, phys_to_virt};
use super::pool;
use crate::percore;
use crate::sync::SpinLock;

static HEAP: SpinLock<Heap> = SpinLock::new(Heap::new());
/// Batches of pool blocks that any core may take. Never held together with
/// the heap's lock.
static SPARE_BLOCKS: SpinLock<pool::Shared> = SpinLock::new(pool::Shared::new());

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

/// Takes memory from the shared heap, growing it if need be.
fn shared_alloc(layout: Layout) -> *mut u8 {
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
    // SAFETY: the block was just allocated, so nothing else uses it; it is
    // mapped read+write through the direct map and is never freed.
    unsafe { heap.add_region(phys_to_virt(phys), (FRAME_SIZE as usize) << order) };
    heap.alloc(layout)
}

// SAFETY: every path returns either null or memory of at least the
// requested size and alignment that nothing else is using: a block from
// the calling core's pool for that size (blocks are aligned to their size,
// which `class_for` makes at least the requested alignment), or a block
// from the shared heap. `dealloc` sends each block back the way it came,
// decided by the same `class_for`.
unsafe impl GlobalAlloc for CoreAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let Some(class) = pool::class_for(layout) else {
            return shared_alloc(layout);
        };
        // SAFETY: only the owning core uses its pools, from task context
        // (interrupt handlers never allocate), and this reference does not
        // outlive the function or span a call that could allocate.
        let pools = unsafe { &mut *percore::current().heap_pools.get() };
        let block = pools.alloc(class);
        if !block.is_null() {
            return block;
        }
        // The pool is empty. Take a batch another core had too many of, if
        // there is one.
        let batch = SPARE_BLOCKS.lock().take(class);
        if let Some(batch) = batch {
            pools.add_batch(class, batch);
            return pools.alloc(class);
        }
        // Otherwise cut a new chunk from the shared heap.
        let chunk =
            Layout::from_size_align(pool::REFILL_BYTES, FRAME_SIZE as usize).expect("valid");
        let memory = shared_alloc(chunk);
        if memory.is_null() {
            return memory;
        }
        // SAFETY: the chunk was just allocated for this pool, is aligned
        // to 4096 (a multiple of every block size) and is never returned
        // to the shared heap.
        unsafe { pools.refill(class, memory, pool::REFILL_BYTES) };
        pools.alloc(class)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        let Some(class) = pool::class_for(layout) else {
            // SAFETY: the caller guarantees `pointer` came from `alloc`
            // with this layout, which for this size means the shared heap.
            unsafe { HEAP.lock().dealloc(pointer, layout) };
            return;
        };
        // SAFETY: as in `alloc` for the reference; the caller guarantees
        // `pointer` came from `alloc` with this layout, so it is a block
        // of this class that is no longer in use.
        let pools = unsafe { &mut *percore::current().heap_pools.get() };
        unsafe { pools.free(class, pointer) };
        if pools.over_limit(class) {
            // This core frees more blocks of this size than it allocates
            // (they come from other cores). Hand a batch to the shared
            // lists so the memory can be used again elsewhere.
            let batch = pools.take_batch(class);
            SPARE_BLOCKS.lock().put(class, batch);
        }
    }
}

/// The bytes of pool blocks waiting in the shared lists.
pub fn spare_block_bytes() -> usize {
    SPARE_BLOCKS.lock().bytes()
}

pub fn heap_stats() -> HeapStats {
    HEAP.lock().stats()
}

/// The number of free blocks in the shared heap and the largest of them.
pub fn heap_shape() -> (usize, usize) {
    HEAP.lock().free_block_shape()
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
        fn small_allocations_come_from_this_cores_pools() {
            // A freed small block is handed straight back by the next
            // allocation of the same size on this core.
            let first = Box::new([0u8; 100]);
            let address = &raw const *first as usize;
            drop(first);
            let second = Box::new([1u8; 100]);
            assert_eq!(&raw const *second as usize, address);
            assert!(address.is_multiple_of(128), "blocks are aligned to their pool's size");

            // Many small objects of mixed sizes stay intact.
            let boxes: Vec<Box<[u64; 3]>> = (0..10_000u64).map(|i| Box::new([i, i * 2, i * 3])).collect();
            let strings: Vec<alloc::string::String> = (0..1000).map(|i| format!("string number {i}")).collect();
            assert!(boxes.iter().enumerate().all(|(i, b)| **b == [i as u64, i as u64 * 2, i as u64 * 3]));
            assert_eq!(strings[999], "string number 999");
        }
    }

    crate::core_test! {
        fn memory_freed_on_another_core_is_safe_to_reuse() {
            use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
            if crate::percore::online_count() < 2 {
                return;
            }
            static FREED: AtomicUsize = AtomicUsize::new(0);
            static DONE: AtomicBool = AtomicBool::new(false);
            fn free_there(_from: usize, pointer: u64, _b: u64) {
                // SAFETY: the sender made this box and gave it up.
                drop(unsafe { Box::from_raw(pointer as *mut [u64; 8]) });
                if FREED.fetch_add(1, Ordering::SeqCst) + 1 == 2000 {
                    DONE.store(true, Ordering::SeqCst);
                }
            }
            FREED.store(0, Ordering::SeqCst);
            DONE.store(false, Ordering::SeqCst);
            for i in 0..2000u64 {
                let pointer = Box::into_raw(Box::new([i; 8])) as u64;
                let message = crate::mail::Message { handler: free_there, a: pointer, b: 0 };
                while crate::mail::post(1, message).is_err() {
                    core::hint::spin_loop();
                }
            }
            let deadline = crate::clock::now_ns() + 2_000_000_000;
            while !DONE.load(Ordering::SeqCst) {
                assert!(crate::clock::now_ns() < deadline, "core 1 did not free the blocks");
                crate::task::idle_once();
            }
            // This core can still allocate normally afterwards.
            let again: Vec<Box<[u64; 8]>> = (0..2000u64).map(|i| Box::new([i; 8])).collect();
            assert!(again.iter().enumerate().all(|(i, b)| b[7] == i as u64));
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
