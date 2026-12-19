//! Hands out ranges of addresses.
//!
//! Programs need stretches of address space for their memory and code. This
//! keeps track of which parts of one large region are free. It deals only
//! in numbers; mapping memory at the addresses is someone else's job.

use alloc::vec::Vec;

pub struct RangeAllocator {
    /// Free ranges as (start, end), sorted by start, never touching.
    free: Vec<(u64, u64)>,
}

impl RangeAllocator {
    /// Manages the addresses `start..end`.
    pub fn new(start: u64, end: u64) -> Self {
        assert!(start < end);
        Self { free: alloc::vec![(start, end)] }
    }

    /// Takes `size` addresses starting at a multiple of `align` (a power of
    /// two) and returns the first.
    pub fn alloc(&mut self, size: u64, align: u64) -> Option<u64> {
        assert!(align.is_power_of_two());
        if size == 0 {
            return None;
        }
        for index in 0..self.free.len() {
            let (start, end) = self.free[index];
            let Some(base) = start.checked_next_multiple_of(align) else {
                continue;
            };
            let Some(limit) = base.checked_add(size) else {
                continue;
            };
            if limit > end {
                continue;
            }
            // Keep what is left before and after the allocation.
            match (base > start, limit < end) {
                (false, false) => {
                    self.free.remove(index);
                }
                (true, false) => self.free[index] = (start, base),
                (false, true) => self.free[index] = (limit, end),
                (true, true) => {
                    self.free[index] = (start, base);
                    self.free.insert(index + 1, (limit, end));
                }
            }
            return Some(base);
        }
        None
    }

    /// Returns `size` addresses starting at `base`. They must be allocated.
    pub fn free(&mut self, base: u64, size: u64) {
        let end = base + size;
        let index = self.free.partition_point(|(start, _)| *start < base);
        assert!(index == 0 || self.free[index - 1].1 <= base, "range freed twice");
        assert!(index == self.free.len() || end <= self.free[index].0, "range freed twice");

        let joins_before = index > 0 && self.free[index - 1].1 == base;
        let joins_after = index < self.free.len() && self.free[index].0 == end;
        match (joins_before, joins_after) {
            (true, true) => {
                self.free[index - 1].1 = self.free[index].1;
                self.free.remove(index);
            }
            (true, false) => self.free[index - 1].1 = end,
            (false, true) => self.free[index].0 = base,
            (false, false) => self.free.insert(index, (base, end)),
        }
    }

    /// The start of the last free range: with first-fit allocation, how far
    /// into the region addresses have ever been needed at once.
    pub fn last_free_start(&self) -> u64 {
        self.free.last().map_or(0, |(start, _)| *start)
    }

    /// The number of separate free ranges. Used by tests.
    pub fn free_range_count(&self) -> usize {
        self.free.len()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn allocations_do_not_overlap_and_respect_alignment() {
        let mut ranges = RangeAllocator::new(0x1000, 0x100_0000);
        let a = ranges.alloc(0x3000, 0x1000).unwrap();
        let b = ranges.alloc(0x20_0000, 0x20_0000).unwrap();
        let c = ranges.alloc(0x1000, 0x1000).unwrap();
        assert_eq!(a, 0x1000);
        assert_eq!(b % 0x20_0000, 0);
        let mut all = [(a, 0x3000), (b, 0x20_0000), (c, 0x1000)];
        all.sort();
        assert!(all.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0));
    }

    #[test]
    fn exhaustion_and_zero_size_fail_cleanly() {
        let mut ranges = RangeAllocator::new(0, 0x4000);
        assert_eq!(ranges.alloc(0, 0x1000), None);
        assert_eq!(ranges.alloc(0x5000, 0x1000), None);
        assert_eq!(ranges.alloc(0x4000, 0x1000), Some(0));
        assert_eq!(ranges.alloc(0x1000, 0x1000), None);
        assert_eq!(ranges.alloc(u64::MAX, 0x1000), None);
    }

    #[test]
    fn freed_ranges_merge_and_are_reused() {
        let mut ranges = RangeAllocator::new(0, 0x10000);
        let blocks: Vec<u64> = (0..16).map(|_| ranges.alloc(0x1000, 0x1000).unwrap()).collect();
        assert_eq!(ranges.alloc(0x1000, 0x1000), None);
        for block in blocks.iter().step_by(2) {
            ranges.free(*block, 0x1000);
        }
        assert_eq!(ranges.free_range_count(), 8);
        assert_eq!(ranges.alloc(0x2000, 0x1000), None);
        for block in blocks.iter().skip(1).step_by(2) {
            ranges.free(*block, 0x1000);
        }
        assert_eq!(ranges.free_range_count(), 1);
        assert_eq!(ranges.alloc(0x10000, 0x1000), Some(0));
    }

    #[test]
    fn part_of_an_allocation_can_be_freed() {
        let mut ranges = RangeAllocator::new(0, 0x10000);
        let base = ranges.alloc(0x8000, 0x1000).unwrap();
        ranges.free(base + 0x2000, 0x1000);
        assert_eq!(ranges.alloc(0x1000, 0x1000), Some(base + 0x2000));
    }

    #[test]
    #[should_panic(expected = "freed twice")]
    fn double_free_is_caught() {
        let mut ranges = RangeAllocator::new(0, 0x10000);
        let base = ranges.alloc(0x2000, 0x1000).unwrap();
        ranges.free(base, 0x2000);
        ranges.free(base + 0x1000, 0x1000);
    }
}
