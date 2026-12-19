//! The core's one physical memory allocator, set up from the boot loader's
//! memory map.

use core::sync::atomic::{AtomicU64, Ordering};

use super::frame::{FRAME_SIZE, FrameAllocator, FrameInfo, Stats};
use crate::limine::{MemoryMapEntry, MemoryMapResponse};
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

    let first = usable
        .clone()
        .map(|(start, _)| start)
        .min()
        .expect("no usable memory");
    let last = usable
        .clone()
        .map(|(_, end)| end)
        .max()
        .expect("no usable memory");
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

/// Takes 2^order frames of physical memory and returns the physical address
/// of the first. The block is aligned to its own size. Its contents are
/// whatever was there before.
pub fn alloc_frames(order: usize) -> Option<u64> {
    let frame = FRAMES
        .lock()
        .as_mut()
        .expect("memory is not set up")
        .alloc(order)?;
    Some(frame * FRAME_SIZE)
}

/// Returns a block obtained from [`alloc_frames`] with the same order.
///
/// # Safety
/// Nothing may use the block afterwards: no pointer into it may be used and
/// no page table may still map it.
pub unsafe fn free_frames(phys: u64, order: usize) {
    assert!(phys.is_multiple_of(FRAME_SIZE));
    FRAMES
        .lock()
        .as_mut()
        .expect("memory is not set up")
        .free(phys / FRAME_SIZE, order);
}

pub fn frame_stats() -> Stats {
    FRAMES
        .lock()
        .as_ref()
        .expect("memory is not set up")
        .stats()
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
