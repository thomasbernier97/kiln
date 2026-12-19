//! Fixed-size block pools: the fast path of the heap.
//!
//! Most allocations in the core are small. For those, each CPU core keeps
//! its own pools, one per block size, each a simple list of free blocks.
//! Taking or returning a block is a few instructions and needs no lock,
//! because only the owning core touches its pools.
//!
//! A pool that runs dry is refilled with a chunk of memory from the shared
//! heap. A block freed on a different core from the one that allocated it
//! simply joins that core's pool.

use core::alloc::Layout;
use core::ptr;

/// The block sizes, in bytes. Every block is aligned to its own size.
pub const CLASS_SIZES: [usize; 8] = [16, 32, 64, 128, 256, 512, 1024, 2048];

/// How much memory a pool takes from the shared heap when it runs dry.
pub const REFILL_BYTES: usize = 64 * 1024;

/// The pool that serves `layout`, if it is small enough for one.
pub fn class_for(layout: Layout) -> Option<usize> {
    let needed = layout.size().max(layout.align());
    CLASS_SIZES.iter().position(|size| *size >= needed)
}

struct FreeBlock {
    next: *mut FreeBlock,
}

/// The most free blocks a pool keeps: two refills' worth. Beyond that,
/// blocks go back to the shared heap. Without a limit, a core that mostly
/// frees blocks allocated on other cores would collect memory for ever
/// while those cores kept taking more.
pub const fn limit(class: usize) -> usize {
    2 * REFILL_BYTES / CLASS_SIZES[class]
}

/// One core's pools.
pub struct Pools {
    free: [*mut FreeBlock; CLASS_SIZES.len()],
    count: [usize; CLASS_SIZES.len()],
}

impl Pools {
    pub const fn new() -> Self {
        Self { free: [ptr::null_mut(); CLASS_SIZES.len()], count: [0; CLASS_SIZES.len()] }
    }

    /// Takes a block from pool `class`, or returns null if it is empty.
    pub fn alloc(&mut self, class: usize) -> *mut u8 {
        let block = self.free[class];
        if !block.is_null() {
            // SAFETY: every pointer in a pool's list is to a free block
            // the pool owns, whose first word is the next pointer.
            self.free[class] = unsafe { (*block).next };
            self.count[class] -= 1;
        }
        block.cast()
    }

    /// Returns a block to pool `class`.
    ///
    /// # Safety
    /// `block` must be a block of this class's size, aligned to that size,
    /// valid for writes, and no longer used by anything else.
    pub unsafe fn free(&mut self, class: usize, block: *mut u8) {
        let block = block.cast::<FreeBlock>();
        // SAFETY: the caller hands over a block big enough for a pointer.
        unsafe { block.write(FreeBlock { next: self.free[class] }) };
        self.free[class] = block;
        self.count[class] += 1;
    }

    /// True if pool `class` holds more free blocks than its limit.
    pub fn over_limit(&self, class: usize) -> bool {
        self.count[class] > limit(class)
    }

    /// Cuts `len` bytes at `chunk` into blocks for pool `class`.
    ///
    /// # Safety
    /// The memory must be valid for writes, aligned to the class's block
    /// size, used by nothing else, and never taken back.
    pub unsafe fn refill(&mut self, class: usize, chunk: *mut u8, len: usize) {
        let size = CLASS_SIZES[class];
        // Add from the top down, so blocks are handed out in address order.
        for index in (0..len / size).rev() {
            // SAFETY: each block lies inside the chunk and is aligned.
            unsafe { self.free(class, chunk.add(index * size)) };
        }
    }

    /// The number of free blocks in pool `class`.
    pub fn free_count(&self, class: usize) -> usize {
        self.count[class]
    }
}

impl Default for Pools {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[repr(C, align(4096))]
    struct Page([u8; 4096]);

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    #[test]
    fn layouts_map_to_the_smallest_pool_that_fits() {
        assert_eq!(class_for(layout(1, 1)), Some(0));
        assert_eq!(class_for(layout(16, 8)), Some(0));
        assert_eq!(class_for(layout(17, 8)), Some(1));
        assert_eq!(class_for(layout(100, 8)), Some(3));
        assert_eq!(class_for(layout(2048, 16)), Some(7));
        assert_eq!(class_for(layout(2049, 8)), None);
        // Alignment counts too: a small but strictly aligned request needs
        // a block at least as big as its alignment.
        assert_eq!(class_for(layout(8, 64)), Some(2));
        assert_eq!(class_for(layout(8, 4096)), None);
    }

    #[test]
    fn an_empty_pool_returns_null() {
        let mut pools = Pools::new();
        for class in 0..CLASS_SIZES.len() {
            assert!(pools.alloc(class).is_null());
        }
    }

    #[test]
    fn refill_cuts_a_chunk_into_aligned_blocks_in_address_order() {
        let mut memory = Page([0; 4096]);
        let base = (&raw mut memory).cast::<u8>();
        let mut pools = Pools::new();
        unsafe { pools.refill(3, base, 4096) }; // 128-byte blocks
        assert_eq!(pools.free_count(3), 32);
        for index in 0..32 {
            let block = pools.alloc(3);
            assert_eq!(block, unsafe { base.add(index * 128) });
            assert_eq!(block.addr() % 128, 0);
        }
        assert!(pools.alloc(3).is_null());
        // Other pools were not touched.
        assert_eq!(pools.free_count(2), 0);
    }

    #[test]
    fn a_pool_reports_when_it_holds_too_much() {
        let mut memory: Vec<Page> = (0..40).map(|_| Page([0; 4096])).collect();
        let mut pools = Pools::new();
        let class = 7; // 2048-byte blocks: the limit is 64
        assert_eq!(limit(class), 64);
        unsafe { pools.refill(class, memory.as_mut_ptr().cast(), 32 * 4096) };
        assert_eq!(pools.free_count(class), 64);
        assert!(!pools.over_limit(class));
        unsafe { pools.refill(class, memory.as_mut_ptr().add(32).cast(), 4096) };
        assert!(pools.over_limit(class));
        // Giving blocks back (by taking them out) brings it under again.
        while pools.over_limit(class) {
            assert!(!pools.alloc(class).is_null());
        }
        assert_eq!(pools.free_count(class), 64);
    }

    #[test]
    fn freed_blocks_are_reused_last_freed_first() {
        let mut memory = Page([0; 4096]);
        let mut pools = Pools::new();
        unsafe { pools.refill(1, (&raw mut memory).cast(), 4096) };
        let a = pools.alloc(1);
        let b = pools.alloc(1);
        assert_ne!(a, b);
        unsafe {
            pools.free(1, a);
            pools.free(1, b);
        }
        assert_eq!(pools.alloc(1), b);
        assert_eq!(pools.alloc(1), a);
    }

    #[test]
    fn blocks_do_not_overlap_under_a_mixed_workload() {
        let mut memory: Vec<Page> = (0..8).map(|_| Page([0; 4096])).collect();
        let mut pools = Pools::new();
        unsafe {
            pools.refill(0, memory.as_mut_ptr().cast(), 4096);
            pools.refill(4, memory.as_mut_ptr().add(1).cast(), 4 * 4096);
            pools.refill(7, memory.as_mut_ptr().add(5).cast(), 3 * 4096);
        }
        let mut live: Vec<(usize, *mut u8, u8)> = Vec::new();
        let mut seed = 0x1234_5678_9abc_def1_u64;
        for step in 0..20_000u32 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let class = [0usize, 4, 7][(seed % 3) as usize];
            if seed % 5 < 3 {
                let block = pools.alloc(class);
                if !block.is_null() {
                    let tag = step as u8;
                    unsafe { block.write_bytes(tag, CLASS_SIZES[class]) };
                    live.push((class, block, tag));
                }
            } else if !live.is_empty() {
                let (class, block, tag) = live.swap_remove((seed >> 8) as usize % live.len());
                let bytes = unsafe { core::slice::from_raw_parts(block, CLASS_SIZES[class]) };
                assert!(bytes.iter().all(|b| *b == tag), "a block was overwritten");
                unsafe { pools.free(class, block) };
            }
        }
        for (class, block, tag) in live {
            let bytes = unsafe { core::slice::from_raw_parts(block, CLASS_SIZES[class]) };
            assert!(bytes.iter().all(|b| *b == tag), "a block was overwritten");
            unsafe { pools.free(class, block) };
        }
        assert_eq!(pools.free_count(0), 256);
        assert_eq!(pools.free_count(4), 64);
        assert_eq!(pools.free_count(7), 6);
    }
}
