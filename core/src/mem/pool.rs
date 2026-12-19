//! Fixed-size block pools: the fast path of the heap.
//!
//! Most allocations in the core are small. For those, each CPU core keeps
//! its own pools, one per block size, each a simple list of free blocks.
//! Taking or returning a block is a few instructions and needs no lock,
//! because only the owning core touches its pools.
//!
//! A block freed on a different core from the one that allocated it simply
//! joins that core's pool. A pool that collects more blocks than it needs
//! hands a batch of them to the [`Shared`] lists, which all cores use; a
//! pool that runs dry takes a batch from there, and only if there is none
//! is it given a fresh chunk of memory from the shared heap.
//!
//! Blocks never go back to the shared heap one by one. An earlier version
//! did that, and it shredded the heap: each returned block was a small hole
//! in a 64 KiB chunk whose other blocks were still in use, so the holes
//! could not merge, new chunks could not use them, and the heap kept
//! growing while most of it was free (decision 0009).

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

/// The header of a free block. The smallest block (16 bytes) holds it.
struct FreeBlock {
    next: *mut FreeBlock,
    /// Only meaningful in the first block of a batch on a [`Shared`] list:
    /// the first block of the next batch.
    next_batch: *mut FreeBlock,
}

const _: () = assert!(size_of::<FreeBlock>() <= CLASS_SIZES[0]);

/// The most free blocks a pool keeps: two refills' worth. Beyond that, a
/// batch goes to the shared lists. Without a limit, a core that mostly
/// frees blocks allocated on other cores would collect memory for ever
/// while those cores kept taking more.
pub const fn limit(class: usize) -> usize {
    2 * REFILL_BYTES / CLASS_SIZES[class]
}

/// How many blocks move between a pool and the shared lists at a time:
/// half the pool's limit, which is one refill's worth.
pub const fn batch_size(class: usize) -> usize {
    limit(class) / 2
}

/// A chain of exactly [`batch_size`] free blocks of one class.
pub struct Batch {
    head: *mut FreeBlock,
}

/// Batches of free blocks that any core may take: one list per class.
/// The caller provides the locking.
pub struct Shared {
    batches: [*mut FreeBlock; CLASS_SIZES.len()],
    count: [usize; CLASS_SIZES.len()],
}

// SAFETY: the lists own the blocks their pointers refer to; nothing else
// holds them, so the lists can be used from any CPU core (one at a time).
unsafe impl Send for Shared {}

impl Shared {
    pub const fn new() -> Self {
        Self { batches: [ptr::null_mut(); CLASS_SIZES.len()], count: [0; CLASS_SIZES.len()] }
    }

    /// Adds a batch to the list for `class`.
    pub fn put(&mut self, class: usize, batch: Batch) {
        // SAFETY: a batch's head is a free block the batch owns.
        unsafe { (*batch.head).next_batch = self.batches[class] };
        self.batches[class] = batch.head;
        self.count[class] += 1;
    }

    /// Takes a batch from the list for `class`, if there is one.
    pub fn take(&mut self, class: usize) -> Option<Batch> {
        let head = self.batches[class];
        if head.is_null() {
            return None;
        }
        // SAFETY: every pointer in the list is the head of a batch it owns.
        self.batches[class] = unsafe { (*head).next_batch };
        self.count[class] -= 1;
        Some(Batch { head })
    }

    /// The number of batches waiting for `class`.
    pub fn batch_count(&self, class: usize) -> usize {
        self.count[class]
    }

    /// The bytes held in all the lists.
    pub fn bytes(&self) -> usize {
        (0..CLASS_SIZES.len()).map(|c| self.count[c] * batch_size(c) * CLASS_SIZES[c]).sum()
    }
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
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
        unsafe { block.write(FreeBlock { next: self.free[class], next_batch: ptr::null_mut() }) };
        self.free[class] = block;
        self.count[class] += 1;
    }

    /// True if pool `class` holds more free blocks than its limit.
    pub fn over_limit(&self, class: usize) -> bool {
        self.count[class] > limit(class)
    }

    /// Removes one batch of blocks from pool `class`, which must hold at
    /// least [`batch_size`] blocks.
    pub fn take_batch(&mut self, class: usize) -> Batch {
        let size = batch_size(class);
        assert!(self.count[class] >= size);
        let head = self.free[class];
        let mut last = head;
        // SAFETY: the pool holds at least `size` blocks, so the first
        // `size` links of its list are valid free blocks.
        unsafe {
            for _ in 1..size {
                last = (*last).next;
            }
            self.free[class] = (*last).next;
            (*last).next = ptr::null_mut();
        }
        self.count[class] -= size;
        Batch { head }
    }

    /// Gives a batch to pool `class`, which must be empty.
    pub fn add_batch(&mut self, class: usize, batch: Batch) {
        assert!(self.free[class].is_null());
        self.free[class] = batch.head;
        self.count[class] = batch_size(class);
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
    fn batches_move_between_pools_through_the_shared_lists() {
        let class = 7; // 2048-byte blocks: a batch is 32
        assert_eq!(batch_size(class), 32);
        let mut memory: Vec<Page> = (0..48).map(|_| Page([0; 4096])).collect();
        let base = memory.as_mut_ptr().cast::<u8>();
        let (mut a, mut b) = (Pools::new(), Pools::new());
        let mut shared = Shared::new();
        assert!(shared.take(class).is_none());

        // Pool `a` holds 96 blocks and hands over two batches.
        unsafe { a.refill(class, base, 48 * 4096) };
        assert!(a.over_limit(class));
        shared.put(class, a.take_batch(class));
        shared.put(class, a.take_batch(class));
        assert_eq!((a.free_count(class), shared.batch_count(class)), (32, 2));
        assert_eq!(shared.bytes(), 2 * 32 * 2048);
        // Another class's list is separate.
        assert!(shared.take(0).is_none());

        // Pool `b` takes them one at a time, as it runs dry.
        let mut seen = Vec::new();
        for _ in 0..2 {
            b.add_batch(class, shared.take(class).unwrap());
            assert_eq!(b.free_count(class), 32);
            for _ in 0..32 {
                let block = b.alloc(class);
                assert!(!block.is_null());
                unsafe { block.write_bytes(0xee, 2048) };
                seen.push(block.addr());
            }
            assert!(b.alloc(class).is_null());
        }
        assert!(shared.take(class).is_none());
        while let block = a.alloc(class)
            && !block.is_null()
        {
            seen.push(block.addr());
        }
        // Every one of the 96 blocks came out exactly once.
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 96);
        assert!(seen.iter().all(|address| (address - base.addr()).is_multiple_of(2048)));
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
