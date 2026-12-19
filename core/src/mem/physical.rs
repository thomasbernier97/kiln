//! The core's one physical memory allocator, set up from the boot loader's
//! memory map.

use core::sync::atomic::{AtomicU64, Ordering};

use super::frame::{FRAME_SIZE, FrameAllocator, FrameInfo, Stats};
use crate::limine::{MemoryMapEntry, MemoryMapResponse};
use crate::percore::{self, FRAME_CACHE_SIZE};
use crate::sync::SpinLock;

static DIRECT_MAP_OFFSET: AtomicU64 = AtomicU64::new(0);
static FRAMES: SpinLock<Option<FrameAllocator<'static>>> = SpinLock::new(None);

/// The virtual address at which physical address `phys` can be accessed.
///
/// All of physical memory that the memory map lists (other than reserved
/// and bad memory) is mapped at a fixed offset, the "direct map".
pub fn phys_to_virt(phys: u64) -> *mut u8 {
    (DIRECT_MAP_OFFSET.load(Ordering::Relaxed) + phys) as *mut u8
}

pub fn direct_map_offset() -> u64 {
    DIRECT_MAP_OFFSET.load(Ordering::Relaxed)
}

/// Sets up the physical memory allocator.
///
/// # Safety
/// Must be called once, before any other function in this module. The
/// memory map must be the boot loader's, and `direct_map_offset` the offset
/// at which it mapped physical memory.
pub unsafe fn init(memory_map: &MemoryMapResponse, direct_map_offset: u64) {
    DIRECT_MAP_OFFSET.store(direct_map_offset, Ordering::Relaxed);

    // Frame 0 is left out so that physical address 0 is never handed out.
    let usable = memory_map
        .entries()
        .filter(|e| e.kind == MemoryMapEntry::USABLE)
        .map(|e| (e.base.max(FRAME_SIZE) / FRAME_SIZE, e.end() / FRAME_SIZE))
        .filter(|(start, end)| start < end);

    let first = usable.clone().map(|(start, _)| start).min().expect("no usable memory");
    let last = usable.clone().map(|(_, end)| end).max().expect("no usable memory");
    let frame_count = (last - first) as usize;

    // The bookkeeping itself needs memory: take it from the start of the
    // first usable region that is big enough.
    let info_frames = (frame_count * size_of::<FrameInfo>()).div_ceil(FRAME_SIZE as usize) as u64;
    let (info_start, _) = usable
        .clone()
        .find(|(start, end)| end - start >= info_frames)
        .expect("no region large enough for the frame table");

    // SAFETY: the frames `info_start..info_start + info_frames` are usable
    // memory according to the boot loader, so nothing else is using them,
    // and they are kept out of the allocator below, so nothing else will.
    // They are mapped through the direct map, page-aligned (which satisfies
    // `FrameInfo`'s alignment) and large enough for `frame_count` entries.
    // `FrameAllocator::new` initialises every entry before reading any.
    let info = unsafe {
        let pointer = phys_to_virt(info_start * FRAME_SIZE).cast::<FrameInfo>();
        pointer.write_bytes(0, frame_count);
        core::slice::from_raw_parts_mut(pointer, frame_count)
    };

    let mut frames = FrameAllocator::new(first, info);
    for (start, end) in usable {
        if start == info_start {
            frames.add_region(start + info_frames, end);
        } else {
            frames.add_region(start, end);
        }
    }
    *FRAMES.lock() = Some(frames);
}

/// How many frames move between a core's stock and the shared allocator
/// at a time.
const CACHE_BATCH: usize = FRAME_CACHE_SIZE / 2;

/// Takes 2^order frames of physical memory and returns the physical address
/// of the first. The block is aligned to its own size. Its contents are
/// whatever was there before.
///
/// Single frames come from the calling core's own stock, with no lock. The
/// stock is refilled from the shared allocator half a stock at a time.
pub fn alloc_frames(order: usize) -> Option<u64> {
    if order != 0 {
        let frame = FRAMES.lock().as_mut().expect("memory is not set up").alloc(order)?;
        return Some(frame * FRAME_SIZE);
    }
    let core = percore::current();
    // SAFETY: only the owning core uses its stock, from task context, and
    // this reference does not outlive the function.
    let cache = unsafe { &mut *core.frame_cache.get() };
    let mut count = core.frames_cached.load(Ordering::Relaxed);
    if count == 0 {
        let mut frames = FRAMES.lock();
        let frames = frames.as_mut().expect("memory is not set up");
        while count < CACHE_BATCH {
            let Some(frame) = frames.alloc(0) else { break };
            cache[count] = frame * FRAME_SIZE;
            count += 1;
        }
        if count == 0 {
            return None;
        }
    }
    count -= 1;
    core.frames_cached.store(count, Ordering::Relaxed);
    Some(cache[count])
}

/// Returns a block obtained from [`alloc_frames`] with the same order.
///
/// # Safety
/// Nothing may use the block afterwards: no pointer into it may be used and
/// no page table on any core may still map it or have a mapping cached.
pub unsafe fn free_frames(phys: u64, order: usize) {
    assert!(phys.is_multiple_of(FRAME_SIZE));
    if order != 0 {
        FRAMES.lock().as_mut().expect("memory is not set up").free(phys / FRAME_SIZE, order);
        return;
    }
    let core = percore::current();
    // SAFETY: as in `alloc_frames`.
    let cache = unsafe { &mut *core.frame_cache.get() };
    let mut count = core.frames_cached.load(Ordering::Relaxed);
    if count == FRAME_CACHE_SIZE {
        // The stock is full: give half back.
        let mut frames = FRAMES.lock();
        let frames = frames.as_mut().expect("memory is not set up");
        while count > FRAME_CACHE_SIZE - CACHE_BATCH {
            count -= 1;
            frames.free(cache[count] / FRAME_SIZE, 0);
        }
    }
    cache[count] = phys;
    core.frames_cached.store(count + 1, Ordering::Relaxed);
}

/// How much physical memory is managed and how much is free, counting the
/// frames each core holds in its own stock as free.
pub fn frame_stats() -> Stats {
    let mut stats = FRAMES.lock().as_ref().expect("memory is not set up").stats();
    stats.free_frames += (0..percore::online_count().max(1))
        .filter_map(percore::get)
        .map(|core| core.frames_cached.load(Ordering::Relaxed))
        .sum::<usize>();
    stats
}

crate::core_test! {
    fn frames_can_be_allocated_written_and_freed() {
        let before = frame_stats();
        assert!(before.free_frames > 0 && before.free_frames <= before.managed_frames);

        let a = alloc_frames(0).unwrap();
        let b = alloc_frames(0).unwrap();
        assert_ne!(a, b);
        assert_ne!(a, 0);
        // SAFETY: both frames were just allocated, so this code owns them;
        // they are mapped through the direct map and 4096 bytes long.
        unsafe {
            phys_to_virt(a).write_bytes(0xaa, FRAME_SIZE as usize);
            phys_to_virt(b).write_bytes(0xbb, FRAME_SIZE as usize);
            assert_eq!(phys_to_virt(a).add(4095).read(), 0xaa);
            assert_eq!(phys_to_virt(b).read(), 0xbb);
            free_frames(a, 0);
            free_frames(b, 0);
        }
        assert_eq!(frame_stats(), before);
    }
}

crate::core_test! {
    fn each_core_keeps_its_own_stock_of_frames() {
        let core = percore::current();
        let before = frame_stats();
        // Far more than one stock holds, so the stock is refilled and
        // drained several times.
        let frames: alloc::vec::Vec<u64> = (0..1000).map(|_| alloc_frames(0).unwrap()).collect();
        let mut sorted = frames.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 1000, "a frame was handed out twice");
        assert_eq!(frame_stats().free_frames, before.free_frames - 1000);
        for frame in frames {
            // SAFETY: just allocated, never used.
            unsafe { free_frames(frame, 0) };
        }
        assert_eq!(frame_stats(), before);
        assert!(core.frames_cached.load(Ordering::Relaxed) <= FRAME_CACHE_SIZE);
    }
}

crate::core_test! {
    fn two_mebibyte_blocks_are_aligned() {
        use super::frame::ORDER_2M;
        let before = frame_stats();
        let block = alloc_frames(ORDER_2M).expect("a free 2 MiB block");
        assert!(block.is_multiple_of(2 * 1024 * 1024));
        // SAFETY: the block was just allocated and is not used.
        unsafe { free_frames(block, ORDER_2M) };
        assert_eq!(frame_stats(), before);
    }
}
