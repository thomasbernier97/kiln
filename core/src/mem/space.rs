//! The core's own address space.
//!
//! At start-up the core stops using the boot loader's page tables and
//! builds its own: the direct map of physical memory, and the core image
//! with code read+execute, constants read-only and data read+write.

use super::frame::FRAME_SIZE;
use super::physical::{alloc_frames, direct_map_offset, free_frames, phys_to_virt};
use crate::arch;
use crate::arch::paging::{Access, AddressSpace, PAGE_4K, Table, TableMemory};
use crate::limine::{ExecutableAddressResponse, MemoryMapEntry, MemoryMapResponse};
use crate::sync::SpinLock;

/// Page-table memory for the running core: frames from the physical
/// allocator, reached through the direct map.
pub struct CoreTableMemory;

// SAFETY: `alloc_table` returns a frame nothing else owns and zeroes it;
// `table` returns the frame's address in the direct map, which maps all
// usable memory read+write for as long as the core runs.
unsafe impl TableMemory for CoreTableMemory {
    fn alloc_table(&mut self) -> Option<u64> {
        let phys = alloc_frames(0)?;
        // SAFETY: the frame was just allocated, so nothing else uses it, and
        // it is 4096 bytes mapped through the direct map.
        unsafe { phys_to_virt(phys).write_bytes(0, FRAME_SIZE as usize) };
        Some(phys)
    }

    fn free_table(&mut self, phys: u64) {
        // SAFETY: the page-table code frees a table only when nothing refers
        // to it any more.
        unsafe { free_frames(phys, 0) };
    }

    fn table(&self, phys: u64) -> *mut Table {
        phys_to_virt(phys).cast()
    }
}

static CORE_SPACE: SpinLock<Option<AddressSpace>> = SpinLock::new(None);

/// Start of the region where the core places mappings it creates while
/// running. It is far above the direct map and far below the core image.
pub const DYNAMIC_BASE: u64 = 0xffff_c000_0000_0000;

/// The core's own stack lives here: first a guard zone that is never
/// mapped, then the stack itself. The stack grows downwards, so running off
/// its end lands in the guard zone and faults instead of silently
/// overwriting other memory.
const CORE_STACK_REGION: u64 = 0xffff_d000_0000_0000;
const CORE_STACK_GUARD_SIZE: u64 = 1024 * 1024;
const CORE_STACK_ORDER: usize = 8; // 2^8 frames = 1 MiB
pub const CORE_STACK_SIZE: u64 = FRAME_SIZE << CORE_STACK_ORDER;

/// The lowest address of the core's stack; the guard zone is just below.
pub const CORE_STACK_BOTTOM: u64 = CORE_STACK_REGION + CORE_STACK_GUARD_SIZE;
/// One past the highest address of the core's stack.
pub const CORE_STACK_TOP: u64 = CORE_STACK_BOTTOM + CORE_STACK_SIZE;

/// True if `address` is in the guard zone below the core's stack, which
/// means the stack overflowed.
pub fn in_core_stack_guard(address: u64) -> bool {
    (CORE_STACK_REGION..CORE_STACK_BOTTOM).contains(&address)
}

/// Creates the core's stack and returns its top, ready to switch to.
///
/// # Safety
/// Must be called once, after [`init_core_space`].
pub unsafe fn create_core_stack() -> u64 {
    let phys = alloc_frames(CORE_STACK_ORDER).expect("no memory for the core's stack");
    // SAFETY: the frames were just allocated and the address range is
    // reserved for this stack, so the mapping aliases nothing in use.
    unsafe {
        with_core_space(|space, mem| {
            space.map(
                mem,
                CORE_STACK_BOTTOM,
                phys,
                CORE_STACK_SIZE,
                Access::READ_WRITE,
            )
        })
        .expect("mapping the core's stack");
    }
    CORE_STACK_TOP
}

unsafe extern "C" {
    static __kiln_text_start: u8;
    static __kiln_text_end: u8;
    static __kiln_rodata_start: u8;
    static __kiln_rodata_end: u8;
    static __kiln_data_start: u8;
    static __kiln_data_end: u8;
}

/// Builds the core's address space and switches to it.
///
/// # Safety
/// Must be called once, on the boot CPU, after the physical allocator is
/// set up and while still running on the boot loader's page tables.
/// `memory_map` and `image` must be the boot loader's answers.
pub unsafe fn init_core_space(memory_map: &MemoryMapResponse, image: &ExecutableAddressResponse) {
    let mem = &mut CoreTableMemory;
    let mut space = AddressSpace::new_core(mem).expect("no memory for page tables");

    // The direct map: every region of physical memory the boot loader
    // listed, except reserved and bad memory, at the same offset the boot
    // loader used. The boot stack and the boot loader's answers live in
    // such regions, so they stay valid after the switch.
    let offset = direct_map_offset();
    let mut mapped_up_to = 0;
    for entry in memory_map.entries() {
        let skip = [
            MemoryMapEntry::RESERVED,
            MemoryMapEntry::BAD_MEMORY,
            MemoryMapEntry::FRAMEBUFFER,
        ];
        if skip.contains(&entry.kind) {
            continue;
        }
        // Regions other than usable memory need not be page-aligned, so
        // round outwards, without mapping any page twice.
        let start = (entry.base & !(PAGE_4K - 1)).max(mapped_up_to);
        let end = entry.end().next_multiple_of(PAGE_4K);
        if start >= end {
            continue;
        }
        // SAFETY: this reproduces the boot loader's direct map, which the
        // core already relies on; the space is not active yet.
        unsafe { space.map(mem, offset + start, start, end - start, Access::READ_WRITE) }
            .expect("mapping physical memory");
        mapped_up_to = end;
    }

    // The core image, part by part.
    let parts = [
        (
            &raw const __kiln_text_start,
            &raw const __kiln_text_end,
            Access::READ_EXECUTE,
        ),
        (
            &raw const __kiln_rodata_start,
            &raw const __kiln_rodata_end,
            Access::READ,
        ),
        (
            &raw const __kiln_data_start,
            &raw const __kiln_data_end,
            Access::READ_WRITE,
        ),
    ];
    for (start, end, access) in parts {
        let (start, end) = (start as u64, end as u64);
        let phys = image.physical_base + (start - image.virtual_base);
        // SAFETY: maps the core's own image where it already is, with the
        // access each part needs; the linker script keeps the parts apart
        // and page-aligned.
        unsafe { space.map(mem, start, phys, end - start, access) }.expect("mapping the core");
    }

    // SAFETY: the new tables map the core image at its current addresses,
    // and the direct map (which holds the stack in use) at the same offset
    // as before. The space is stored in a static below, so it stays alive.
    unsafe { arch::activate(&space) };
    *CORE_SPACE.lock() = Some(space);
}

/// Runs `f` with the core's address space and its page-table memory.
pub fn with_core_space<R>(f: impl FnOnce(&mut AddressSpace, &mut CoreTableMemory) -> R) -> R {
    let mut guard = CORE_SPACE.lock();
    f(
        guard
            .as_mut()
            .expect("the core's address space is not set up"),
        &mut CoreTableMemory,
    )
}

#[cfg(target_os = "none")]
mod tests {
    use super::super::frame::ORDER_2M;
    use super::super::physical::frame_stats;
    use super::*;
    use crate::arch::paging::{MapError, PAGE_2M};

    crate::core_test! {
        fn the_core_runs_on_its_own_page_tables() {
            let root = with_core_space(|space, _| space.root());
            assert_eq!(arch::active_root(), root);
        }
    }

    crate::core_test! {
        fn the_core_runs_on_its_own_guarded_stack() {
            let sp = arch::stack_pointer();
            assert!((CORE_STACK_BOTTOM..CORE_STACK_TOP).contains(&sp), "stack pointer {sp:#x}");
            let lookup = |address| with_core_space(|space, mem| space.translate(mem, address));
            assert_eq!(lookup(CORE_STACK_BOTTOM).map(|t| t.access), Some(Access::READ_WRITE));
            assert_eq!(lookup(CORE_STACK_TOP - 8).map(|t| t.access), Some(Access::READ_WRITE));
            // Nothing is mapped just below the stack, or anywhere in the guard.
            assert!(lookup(CORE_STACK_BOTTOM - 8).is_none());
            assert!(lookup(CORE_STACK_REGION).is_none());
            assert!(in_core_stack_guard(CORE_STACK_BOTTOM - 1));
            assert!(!in_core_stack_guard(CORE_STACK_BOTTOM));
        }
    }

    crate::core_test! {
        fn core_image_is_mapped_with_least_access() {
            static CONSTANT: u64 = 7;
            static VARIABLE: SpinLock<u64> = SpinLock::new(7);
            let access = |address: u64| {
                with_core_space(|space, mem| space.translate(mem, address)).expect("mapped").access
            };
            let code = core_image_is_mapped_with_least_access as fn() as usize as u64;
            assert_eq!(access(code), Access::READ_EXECUTE);
            assert_eq!(access(&raw const CONSTANT as u64), Access::READ);
            assert_eq!(access(&raw const VARIABLE as u64), Access::READ_WRITE);
        }
    }

    crate::core_test! {
        fn direct_map_uses_2m_pages() {
            let block = alloc_frames(ORDER_2M).expect("a free 2 MiB block");
            let found = with_core_space(|space, mem| space.translate(mem, phys_to_virt(block) as u64));
            let found = found.expect("usable memory is in the direct map");
            assert_eq!(found.phys, block);
            assert_eq!(found.page_size, PAGE_2M);
            assert_eq!(found.access, Access::READ_WRITE);
            // SAFETY: just allocated, never used.
            unsafe { free_frames(block, ORDER_2M) };
        }
    }

    crate::core_test! {
        fn a_new_mapping_reaches_the_right_memory() {
            let frame = alloc_frames(0).unwrap();
            let virt = DYNAMIC_BASE;
            // SAFETY: the frame is freshly allocated and owned by this test;
            // the address is unused. The test only touches the page through
            // `virt` and the direct map, then removes the mapping and
            // flushes the cached translation before freeing the frame.
            unsafe {
                with_core_space(|space, mem| space.map(mem, virt, frame, PAGE_4K, Access::READ_WRITE))
                    .unwrap();
                (virt as *mut u64).write_volatile(0x6b69_6c6e);
                assert_eq!(phys_to_virt(frame).cast::<u64>().read_volatile(), 0x6b69_6c6e);

                let again = with_core_space(|space, mem| space.map(mem, virt, frame, PAGE_4K, Access::READ));
                assert_eq!(again, Err(MapError::AlreadyMapped));

                with_core_space(|space, mem| space.unmap(mem, virt, PAGE_4K)).unwrap();
                arch::flush_page(virt);
                assert!(with_core_space(|space, mem| space.translate(mem, virt)).is_none());
                free_frames(frame, 0);
            }
        }
    }

    crate::core_test! {
        /// Kiln uses one address space today, but the page-table code must
        /// be able to hold several. This creates a second one, switches the
        /// CPU to it and back, and checks each sees only its own lower half.
        fn a_second_address_space_works() {
            let before = frame_stats();
            let frame = alloc_frames(0).unwrap();
            let low = 0x4000_0000_u64;

            let mut second = with_core_space(|core, mem| AddressSpace::new_sharing_core(core, mem)).unwrap();
            // SAFETY: the frame is owned by this test and the mapping is
            // private to the new address space.
            unsafe { second.map(&mut CoreTableMemory, low, frame, PAGE_4K, Access::READ_WRITE).unwrap() };
            assert!(with_core_space(|core, mem| core.translate(mem, low)).is_none());

            // SAFETY: `second` shares the core's upper half, where all of
            // the running code, data and stack live, so the core keeps
            // running after the switch. The core space is switched back
            // before `second` is destroyed.
            unsafe {
                arch::activate(&second);
                assert_eq!(arch::active_root(), second.root());
                (low as *mut u64).write_volatile(0x1234_5678);
                assert_eq!((low as *const u64).read_volatile(), 0x1234_5678);
                with_core_space(|core, _| arch::activate(core));
                assert_eq!(phys_to_virt(frame).cast::<u64>().read_volatile(), 0x1234_5678);

                second.destroy(&mut CoreTableMemory);
                free_frames(frame, 0);
            }
            assert_eq!(frame_stats(), before);
        }
    }
}
