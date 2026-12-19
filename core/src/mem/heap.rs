//! The heap: memory for the core's own data structures, in any size.
//!
//! This is a simple "free list" allocator. It keeps a list of free blocks,
//! sorted by address. An allocation takes the first block that fits and
//! returns what is left over; a free puts the block back and merges it with
//! free neighbours. It is not fast for large numbers of blocks; per-core
//! pools come with Milestone 3.
//!
//! The allocator is handed regions of memory to manage and knows nothing
//! about where they come from, so it runs in unit tests on the build
//! machine.

use core::alloc::Layout;
use core::ptr;

/// Every block's address and size is a multiple of this.
const UNIT: usize = 16;

/// The header written at the start of each free block.
#[repr(C)]
struct FreeBlock {
    size: usize,
    next: *mut FreeBlock,
}

const _: () = assert!(size_of::<FreeBlock>() == UNIT);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapStats {
    /// Bytes in all regions given to the heap.
    pub total_bytes: usize,
    pub free_bytes: usize,
}

pub struct Heap {
    /// The free block with the lowest address, or null.
    first: *mut FreeBlock,
    stats: HeapStats,
}

// SAFETY: the heap owns the memory its pointers refer to; nothing else
// holds them, so the heap can move between CPUs.
unsafe impl Send for Heap {}

impl Heap {
    pub const fn new() -> Self {
        Self {
            first: ptr::null_mut(),
            stats: HeapStats {
                total_bytes: 0,
                free_bytes: 0,
            },
        }
    }

    pub fn stats(&self) -> HeapStats {
        self.stats
    }

    /// Gives the heap `len` bytes at `start` to manage.
    ///
    /// # Safety
    /// The memory must be valid for reads and writes, used by nothing else,
    /// and stay that way for as long as the heap exists.
    pub unsafe fn add_region(&mut self, start: *mut u8, len: usize) {
        let aligned = start.map_addr(|a| a.next_multiple_of(UNIT));
        let lost = aligned.addr() - start.addr();
        if len < lost + UNIT {
            return;
        }
        let size = (len - lost) / UNIT * UNIT;
        self.stats.total_bytes += size;
        // SAFETY: the caller gives the heap this memory; the block is
        // aligned and at least one unit long.
        unsafe { self.insert(aligned.cast(), size) };
    }

    /// The size actually reserved for a request, and its alignment.
    fn block_layout(layout: Layout) -> Option<(usize, usize)> {
        let size = layout.size().max(1).checked_next_multiple_of(UNIT)?;
        Some((size, layout.align().max(UNIT)))
    }

    /// Returns memory for `layout`, or null if no free block is big enough.
    pub fn alloc(&mut self, layout: Layout) -> *mut u8 {
        let Some((size, align)) = Self::block_layout(layout) else {
            return ptr::null_mut();
        };

        let mut previous: *mut FreeBlock = ptr::null_mut();
        let mut block = self.first;
        while !block.is_null() {
            // SAFETY: every pointer in the list is to a free block header
            // inside memory the heap owns.
            let (block_size, next) = unsafe { ((*block).size, (*block).next) };
            let start = block.addr();
            let end = start + block_size;
            // Addresses and sizes are multiples of UNIT, so any gap before
            // or after the allocation is big enough to be a free block.
            let fits = start
                .checked_next_multiple_of(align)
                .filter(|aligned| aligned.checked_add(size).is_some_and(|e| e <= end));
            let Some(aligned) = fits else {
                previous = block;
                block = next;
                continue;
            };

            let mut link = next;
            let after = end - (aligned + size);
            if after > 0 {
                let tail = block.map_addr(|_| aligned + size);
                // SAFETY: `tail` lies inside the free block being split and
                // is unit-aligned with at least one unit of room.
                unsafe {
                    tail.write(FreeBlock {
                        size: after,
                        next: link,
                    })
                };
                link = tail;
            }
            let before = aligned - start;
            if before > 0 {
                // SAFETY: `block` is a valid free block; it shrinks to the
                // gap in front of the allocation.
                unsafe {
                    block.write(FreeBlock {
                        size: before,
                        next: link,
                    })
                };
                link = block;
            }
            if previous.is_null() {
                self.first = link;
            } else {
                // SAFETY: `previous` is a valid free block in the list.
                unsafe { (*previous).next = link };
            }
            self.stats.free_bytes -= size;
            return block.map_addr(|_| aligned).cast();
        }
        ptr::null_mut()
    }

    /// Returns memory obtained from [`Self::alloc`].
    ///
    /// # Safety
    /// `pointer` must have come from `alloc` on this heap with the same
    /// `layout`, and must not be used afterwards.
    pub unsafe fn dealloc(&mut self, pointer: *mut u8, layout: Layout) {
        let (size, _) = Self::block_layout(layout).expect("layout was accepted by alloc");
        // SAFETY: the caller returns a block of this size that `alloc`
        // carved out of the heap's memory.
        unsafe { self.insert(pointer.cast(), size) };
    }

    /// Puts a block into the free list in address order, merging it with
    /// the free blocks directly before and after it.
    ///
    /// # Safety
    /// The block must be memory the heap owns, unit-aligned, `size` bytes
    /// (a multiple of UNIT), and not already in the list.
    unsafe fn insert(&mut self, block: *mut FreeBlock, size: usize) {
        self.stats.free_bytes += size;
        let mut previous: *mut FreeBlock = ptr::null_mut();
        let mut next = self.first;
        // SAFETY: list pointers are valid free blocks (see `alloc`); the new
        // block is valid for writes per this function's contract.
        unsafe {
            while !next.is_null() && next.addr() < block.addr() {
                previous = next;
                next = (*next).next;
            }
            debug_assert!(
                next.is_null() || block.addr() + size <= next.addr(),
                "double free"
            );
            debug_assert!(
                previous.is_null() || previous.addr() + (*previous).size <= block.addr(),
                "double free"
            );

            let mut merged = block;
            let mut merged_size = size;
            let mut link = next;
            if !next.is_null() && block.addr() + size == next.addr() {
                merged_size += (*next).size;
                link = (*next).next;
            }
            if !previous.is_null() && previous.addr() + (*previous).size == block.addr() {
                merged = previous;
                merged_size += (*previous).size;
            } else if previous.is_null() {
                self.first = block;
            } else {
                (*previous).next = block;
            }
            merged.write(FreeBlock {
                size: merged_size,
                next: link,
            });
        }
    }

    /// The number of free blocks. Used by tests to check merging.
    pub fn free_block_count(&self) -> usize {
        let mut count = 0;
        let mut block = self.first;
        while !block.is_null() {
            count += 1;
            // SAFETY: list pointers are valid free blocks.
            block = unsafe { (*block).next };
        }
        count
    }
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    /// Backing memory for a test heap, aligned to 4096 bytes.
    #[repr(C, align(4096))]
    struct Page([u8; 4096]);

    fn region(pages: usize) -> Vec<Page> {
        (0..pages).map(|_| Page([0; 4096])).collect()
    }

    fn heap_over(region: &mut Vec<Page>) -> Heap {
        let mut heap = Heap::new();
        unsafe { heap.add_region(region.as_mut_ptr().cast(), region.len() * 4096) };
        heap
    }

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).unwrap()
    }

    #[test]
    fn empty_heap_returns_null() {
        let mut heap = Heap::new();
        assert!(heap.alloc(layout(8, 8)).is_null());
    }

    #[test]
    fn allocations_are_distinct_aligned_and_usable() {
        let mut memory = region(4);
        let mut heap = heap_over(&mut memory);
        let mut seen = Vec::new();
        for (size, align) in [
            (1, 1),
            (8, 8),
            (24, 8),
            (100, 16),
            (64, 64),
            (512, 256),
            (10, 4096),
        ] {
            let p = heap.alloc(layout(size, align));
            assert!(!p.is_null());
            assert_eq!(p.addr() % align, 0, "size {size} align {align}");
            unsafe { p.write_bytes(0xab, size) };
            seen.push((p.addr(), size));
        }
        seen.sort();
        for pair in seen.windows(2) {
            assert!(pair[0].0 + pair[0].1 <= pair[1].0, "allocations overlap");
        }
    }

    #[test]
    fn freed_memory_merges_back_into_one_block() {
        let mut memory = region(4);
        let mut heap = heap_over(&mut memory);
        let total = heap.stats().total_bytes;
        assert_eq!(total, 4 * 4096);

        let l = layout(48, 16);
        let blocks: Vec<*mut u8> = (0..100).map(|_| heap.alloc(l)).collect();
        assert!(blocks.iter().all(|p| !p.is_null()));
        assert_eq!(heap.stats().free_bytes, total - 100 * 48);

        // Free every other block, then the rest: forward and backward merges.
        for p in blocks.iter().step_by(2) {
            unsafe { heap.dealloc(*p, l) };
        }
        assert!(heap.free_block_count() > 40);
        for p in blocks.iter().skip(1).step_by(2) {
            unsafe { heap.dealloc(*p, l) };
        }
        assert_eq!(heap.free_block_count(), 1);
        assert_eq!(heap.stats().free_bytes, total);
        // The whole region can be taken as one allocation again.
        assert!(!heap.alloc(layout(total, 4096)).is_null());
    }

    #[test]
    fn exhaustion_returns_null_and_recovers() {
        let mut memory = region(1);
        let mut heap = heap_over(&mut memory);
        let l = layout(1024, 16);
        let blocks: Vec<*mut u8> = (0..4).map(|_| heap.alloc(l)).collect();
        assert!(blocks.iter().all(|p| !p.is_null()));
        assert!(heap.alloc(layout(1, 1)).is_null());
        unsafe { heap.dealloc(blocks[2], l) };
        assert_eq!(heap.alloc(l), blocks[2]);
    }

    #[test]
    fn absurd_requests_fail_cleanly() {
        let mut memory = region(1);
        let mut heap = heap_over(&mut memory);
        assert!(
            heap.alloc(layout(isize::MAX as usize - 4096, 4096))
                .is_null()
        );
        assert!(heap.alloc(layout(8192, 8)).is_null());
        assert_eq!(heap.stats().free_bytes, 4096);
    }

    #[test]
    fn separate_regions_are_both_used() {
        let mut a = region(1);
        let mut b = region(1);
        let mut heap = Heap::new();
        unsafe {
            heap.add_region(a.as_mut_ptr().cast(), 4096);
            // A region that does not start on a unit boundary is trimmed.
            heap.add_region(b.as_mut_ptr().cast::<u8>().add(3), 4096 - 3);
        }
        assert_eq!(heap.stats().total_bytes, 4096 + 4080);
        let l = layout(4000, 16);
        let (p, q) = (heap.alloc(l), heap.alloc(l));
        assert!(!p.is_null() && !q.is_null() && p != q);
        assert!(heap.alloc(l).is_null());
    }

    /// Random allocations and frees. Each live block is filled with its own
    /// byte pattern and checked before it is freed, which catches blocks
    /// that overlap each other or the heap's own bookkeeping.
    #[test]
    fn random_workload_never_corrupts_blocks() {
        let mut memory = region(64);
        let mut heap = heap_over(&mut memory);
        let total = heap.stats().total_bytes;
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        let mut live: Vec<(*mut u8, Layout, u8)> = vec![];
        for step in 0..30_000u32 {
            if random() % 5 < 3 || live.is_empty() {
                let size = 1 + (random() % 700) as usize;
                let align = 1 << (random() % 8);
                let l = layout(size, align);
                let p = heap.alloc(l);
                if !p.is_null() {
                    assert_eq!(p.addr() % align, 0);
                    let tag = step as u8;
                    unsafe { p.write_bytes(tag, size) };
                    live.push((p, l, tag));
                }
            } else {
                let (p, l, tag) = live.swap_remove(random() as usize % live.len());
                let bytes = unsafe { core::slice::from_raw_parts(p, l.size()) };
                assert!(bytes.iter().all(|b| *b == tag), "block was overwritten");
                unsafe { heap.dealloc(p, l) };
            }
        }
        for (p, l, tag) in live {
            let bytes = unsafe { core::slice::from_raw_parts(p, l.size()) };
            assert!(bytes.iter().all(|b| *b == tag), "block was overwritten");
            unsafe { heap.dealloc(p, l) };
        }
        assert_eq!(heap.stats().free_bytes, total);
        assert_eq!(heap.free_block_count(), 1);
    }
}
