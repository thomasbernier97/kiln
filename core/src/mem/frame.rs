//! The physical memory allocator.
//!
//! Physical memory is handed out in *frames* of 4 KiB, in blocks of
//! 2^order frames. This is a classic "buddy" allocator: a free block of one
//! size can be split into two halves ("buddies"), and when both halves are
//! free again they merge back. That keeps large blocks available, which the
//! core needs for 2 MiB pages (order 9).
//!
//! The allocator only does bookkeeping. It never reads or writes the memory
//! it manages, so it runs unchanged in unit tests on the build machine.

/// Bytes in one frame.
pub const FRAME_SIZE: u64 = 4096;

/// The largest block is 2^MAX_ORDER frames (16 MiB).
pub const MAX_ORDER: usize = 12;

/// The order of a 2 MiB block.
pub const ORDER_2M: usize = 9;

const NONE: u32 = u32::MAX;
const USED: u8 = 0xff;

/// Bookkeeping for one frame.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct FrameInfo {
    /// `USED`, or the order of the free block this frame is the first of.
    /// Frames inside a free block, other than its first, are also `USED`.
    state: u8,
    next: u32,
    prev: u32,
}

impl FrameInfo {
    pub const UNUSED: FrameInfo = FrameInfo {
        state: USED,
        next: NONE,
        prev: NONE,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Frames ever given to the allocator.
    pub managed_frames: usize,
    pub free_frames: usize,
}

pub struct FrameAllocator<'a> {
    /// The frame number that `info[0]` describes.
    base: u64,
    info: &'a mut [FrameInfo],
    /// For each order, the first free block of that size.
    free_lists: [u32; MAX_ORDER + 1],
    stats: Stats,
}

impl<'a> FrameAllocator<'a> {
    /// Creates an allocator for the frames `base_frame..base_frame +
    /// info.len()`. It starts with no memory; see [`Self::add_region`].
    pub fn new(base_frame: u64, info: &'a mut [FrameInfo]) -> Self {
        assert!(info.len() < NONE as usize, "too many frames");
        info.fill(FrameInfo::UNUSED);
        Self {
            base: base_frame,
            info,
            free_lists: [NONE; MAX_ORDER + 1],
            stats: Stats {
                managed_frames: 0,
                free_frames: 0,
            },
        }
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Gives the frames `start..end` to the allocator. They must lie in the
    /// range the allocator was created for and must not have been added
    /// before.
    pub fn add_region(&mut self, start: u64, end: u64) {
        assert!(start <= end && start >= self.base && end <= self.base + self.info.len() as u64);
        let mut frame = start;
        while frame < end {
            // The largest block that starts here: limited by how the frame
            // number is aligned and by how much is left.
            let by_alignment = if frame == 0 {
                MAX_ORDER
            } else {
                frame.trailing_zeros() as usize
            };
            let by_length = (end - frame).ilog2() as usize;
            let order = by_alignment.min(by_length).min(MAX_ORDER);
            self.stats.managed_frames += 1 << order;
            self.release(frame, order);
            frame += 1 << order;
        }
    }

    /// Takes a block of 2^order frames and returns its first frame number.
    /// The block is aligned to its own size.
    pub fn alloc(&mut self, order: usize) -> Option<u64> {
        if order > MAX_ORDER {
            return None;
        }
        let found = (order..=MAX_ORDER).find(|o| self.free_lists[*o] != NONE)?;
        let index = self.free_lists[found];
        self.unlink(index, found);
        // Split down to the wanted size, returning the upper halves.
        for split in (order..found).rev() {
            self.link(index + (1 << split), split);
        }
        self.stats.free_frames -= 1 << order;
        Some(self.base + u64::from(index))
    }

    /// Returns a block obtained from [`Self::alloc`] with the same order.
    ///
    /// Panics if the block is plainly not allocated (a double free).
    pub fn free(&mut self, frame: u64, order: usize) {
        assert!(order <= MAX_ORDER, "free: bad order {order}");
        assert!(
            frame.is_multiple_of(1 << order),
            "free: frame {frame:#x} is not aligned to order {order}"
        );
        assert!(
            frame >= self.base && frame + (1 << order) <= self.base + self.info.len() as u64,
            "free: frame {frame:#x} is not managed"
        );
        assert!(
            self.info[(frame - self.base) as usize].state == USED,
            "free: frame {frame:#x} is already free"
        );
        self.release(frame, order);
    }

    /// Puts a block on the free lists, merging it with its buddy while the
    /// buddy is free too.
    fn release(&mut self, mut frame: u64, mut order: usize) {
        self.stats.free_frames += 1 << order;
        while order < MAX_ORDER {
            // Buddies are paired by absolute frame number, so a merged block
            // is always aligned to its size in physical memory.
            let buddy = frame ^ (1 << order);
            let Some(buddy_index) = self.index_of(buddy) else {
                break;
            };
            if self.info[buddy_index as usize].state != order as u8 {
                break;
            }
            if frame.min(buddy) < self.base {
                break;
            }
            self.unlink(buddy_index, order);
            frame = frame.min(buddy);
            order += 1;
        }
        let index = (frame - self.base) as u32;
        self.link(index, order);
    }

    fn index_of(&self, frame: u64) -> Option<u32> {
        let index = frame.checked_sub(self.base)?;
        (index < self.info.len() as u64).then_some(index as u32)
    }

    fn link(&mut self, index: u32, order: usize) {
        let head = self.free_lists[order];
        self.info[index as usize] = FrameInfo {
            state: order as u8,
            next: head,
            prev: NONE,
        };
        if head != NONE {
            self.info[head as usize].prev = index;
        }
        self.free_lists[order] = index;
    }

    fn unlink(&mut self, index: u32, order: usize) {
        let FrameInfo { next, prev, .. } = self.info[index as usize];
        if prev == NONE {
            self.free_lists[order] = next;
        } else {
            self.info[prev as usize].next = next;
        }
        if next != NONE {
            self.info[next as usize].prev = prev;
        }
        self.info[index as usize] = FrameInfo::UNUSED;
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec;
    use std::vec::Vec;

    fn info(frames: usize) -> Vec<FrameInfo> {
        vec![FrameInfo::UNUSED; frames]
    }

    #[test]
    fn starts_empty() {
        let mut info = info(64);
        let mut frames = FrameAllocator::new(0, &mut info);
        assert_eq!(frames.alloc(0), None);
        assert_eq!(
            frames.stats(),
            Stats {
                managed_frames: 0,
                free_frames: 0
            }
        );
    }

    #[test]
    fn hands_out_every_frame_exactly_once() {
        let mut info = info(1024);
        let mut frames = FrameAllocator::new(0x100, &mut info);
        frames.add_region(0x100, 0x100 + 1024);
        assert_eq!(frames.stats().free_frames, 1024);

        let mut seen = vec![false; 1024];
        while let Some(frame) = frames.alloc(0) {
            let i = (frame - 0x100) as usize;
            assert!(!seen[i], "frame handed out twice");
            seen[i] = true;
        }
        assert!(seen.iter().all(|s| *s));
        assert_eq!(frames.stats().free_frames, 0);
    }

    #[test]
    fn blocks_are_aligned_to_their_size() {
        let mut info = info(4096);
        let mut frames = FrameAllocator::new(3, &mut info);
        frames.add_region(3, 4096);
        for order in [0, 1, 3, ORDER_2M, 10] {
            let frame = frames.alloc(order).unwrap();
            assert_eq!(frame % (1 << order), 0, "order {order}");
        }
    }

    #[test]
    fn freed_buddies_merge_back_into_large_blocks() {
        let mut info = info(1 << MAX_ORDER);
        let mut frames = FrameAllocator::new(0, &mut info);
        frames.add_region(0, 1 << MAX_ORDER);

        let small: Vec<u64> = (0..1 << MAX_ORDER)
            .map(|_| frames.alloc(0).unwrap())
            .collect();
        assert_eq!(frames.alloc(0), None);
        assert_eq!(frames.alloc(MAX_ORDER), None);
        for frame in small {
            frames.free(frame, 0);
        }
        // Everything merged: the one largest block is available again.
        assert_eq!(frames.alloc(MAX_ORDER), Some(0));
    }

    #[test]
    fn too_large_or_unavailable_requests_fail_cleanly() {
        let mut info = info(256);
        let mut frames = FrameAllocator::new(0, &mut info);
        frames.add_region(0, 256);
        assert_eq!(frames.alloc(MAX_ORDER + 1), None);
        assert_eq!(frames.alloc(9), None);
        assert!(frames.alloc(8).is_some());
        assert_eq!(frames.alloc(0), None);
    }

    #[test]
    fn blocks_do_not_merge_across_a_gap() {
        let mut info = info(32);
        let mut frames = FrameAllocator::new(0, &mut info);
        // Frames 8..16 are a hole (for example a reserved region).
        frames.add_region(0, 8);
        frames.add_region(16, 32);
        assert_eq!(frames.stats().managed_frames, 24);
        assert_eq!(frames.alloc(5), None);
        assert_eq!(frames.alloc(4), Some(16));
        assert_eq!(frames.alloc(3), Some(0));
        assert_eq!(frames.alloc(0), None);
    }

    #[test]
    fn odd_shaped_regions_are_fully_used() {
        let mut info = info(1000);
        let mut frames = FrameAllocator::new(0, &mut info);
        frames.add_region(5, 999);
        assert_eq!(frames.stats().free_frames, 994);
        let mut count = 0;
        while let Some(frame) = frames.alloc(0) {
            assert!((5..999).contains(&frame));
            count += 1;
        }
        assert_eq!(count, 994);
    }

    #[test]
    #[should_panic(expected = "already free")]
    fn double_free_is_caught() {
        let mut info = info(16);
        let mut frames = FrameAllocator::new(0, &mut info);
        frames.add_region(0, 16);
        let frame = frames.alloc(0).unwrap();
        let _keep = frames.alloc(0).unwrap(); // stops the freed frame merging away
        frames.free(frame, 0);
        frames.free(frame, 0);
    }

    #[test]
    #[should_panic(expected = "not aligned")]
    fn misaligned_free_is_caught() {
        let mut info = info(16);
        let mut frames = FrameAllocator::new(0, &mut info);
        frames.add_region(0, 16);
        frames.alloc(2).unwrap();
        frames.free(1, 1);
    }

    /// Random allocations and frees, checked against a simple model: no two
    /// live blocks overlap, the free count is always right, and at the end
    /// everything merges back.
    #[test]
    fn random_workload_matches_model() {
        const FRAMES: usize = 1 << 13;
        let mut info = info(FRAMES);
        let mut frames = FrameAllocator::new(0, &mut info);
        frames.add_region(0, FRAMES as u64);

        let mut owner = vec![false; FRAMES];
        let mut live: Vec<(u64, usize)> = Vec::new();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for _ in 0..20_000 {
            if random() % 3 != 0 || live.is_empty() {
                let order = (random() % 7) as usize;
                if let Some(frame) = frames.alloc(order) {
                    assert_eq!(frame % (1 << order), 0);
                    for f in frame..frame + (1 << order) {
                        assert!(!owner[f as usize], "frame {f} handed out twice");
                        owner[f as usize] = true;
                    }
                    live.push((frame, order));
                }
            } else {
                let (frame, order) = live.swap_remove(random() as usize % live.len());
                for f in frame..frame + (1 << order) {
                    owner[f as usize] = false;
                }
                frames.free(frame, order);
            }
            let used = owner.iter().filter(|o| **o).count();
            assert_eq!(frames.stats().free_frames, FRAMES - used);
        }

        for (frame, order) in live {
            frames.free(frame, order);
        }
        assert_eq!(frames.stats().free_frames, FRAMES);
        // Both largest blocks are whole again, in whichever order they come.
        let mut largest = [
            frames.alloc(MAX_ORDER).unwrap(),
            frames.alloc(MAX_ORDER).unwrap(),
        ];
        largest.sort();
        assert_eq!(largest, [0, 1 << MAX_ORDER]);
        assert_eq!(frames.alloc(0), None);
    }
}
