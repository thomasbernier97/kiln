//! The segment table (GDT) and task state segment (TSS) each CPU needs.
//!
//! In 64-bit mode these do very little. The part that matters is the TSS's
//! list of emergency stacks: for a few exceptions the CPU switches to a
//! known-good stack before running the handler, so that the handler works
//! even if the fault was caused by a broken stack.

use core::arch::asm;
use core::mem::size_of;

use crate::sync::RacyCell;

pub const CODE_SELECTOR: u16 = 0x08;
const DATA_SELECTOR: u16 = 0x10;
const TSS_SELECTOR: u16 = 0x18;

/// Emergency stack slots (1-based, as the CPU numbers them).
pub const DOUBLE_FAULT_STACK: u8 = 1;
pub const NMI_STACK: u8 = 2;
pub const MACHINE_CHECK_STACK: u8 = 3;

const EMERGENCY_STACKS: usize = 3;
const EMERGENCY_STACK_SIZE: usize = 16 * 1024;

#[repr(C, packed)]
struct Tss {
    reserved0: u32,
    privilege_stacks: [u64; 3],
    reserved1: u64,
    emergency_stacks: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    io_map_base: u16,
}

#[repr(C, align(16))]
struct Stack([u8; EMERGENCY_STACK_SIZE]);

/// One CPU's tables. Each CPU core gets its own.
#[repr(C, align(16))]
pub struct CpuTables {
    gdt: [u64; 5],
    tss: Tss,
    stacks: [Stack; EMERGENCY_STACKS],
}

#[repr(C, packed)]
struct TablePointer {
    limit: u16,
    base: u64,
}

impl CpuTables {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            gdt: [
                0,
                0x0020_9a00_0000_0000, // 64-bit code, supervisor
                0x0000_9200_0000_0000, // data, supervisor
                0,                     // TSS descriptor, low half (filled in by `load`)
                0,                     // TSS descriptor, high half
            ],
            tss: Tss {
                reserved0: 0,
                privilege_stacks: [0; 3],
                reserved1: 0,
                emergency_stacks: [0; 7],
                reserved2: 0,
                reserved3: 0,
                io_map_base: size_of::<Tss>() as u16,
            },
            stacks: [const { Stack([0; EMERGENCY_STACK_SIZE]) }; EMERGENCY_STACKS],
        }
    }

    /// Makes the current CPU use these tables.
    ///
    /// # Safety
    /// `this` must point to tables that stay valid and unmoved for as long
    /// as the CPU runs, and no other CPU may use the same tables.
    unsafe fn load(this: *mut Self) {
        // SAFETY: the caller guarantees `this` is valid and used by this CPU
        // only, so writing its fields is sound. The values written follow
        // the CPU manual's layout for a 64-bit TSS descriptor. Loading the
        // tables is sound because the selectors used below match the
        // entries of `gdt`, and the code selector describes the same 64-bit
        // supervisor code segment the CPU is already running in.
        unsafe {
            for slot in 0..EMERGENCY_STACKS {
                let top = (&raw const (*this).stacks[slot]).add(1) as u64;
                (&raw mut (*this).tss.emergency_stacks[slot]).write_unaligned(top);
            }

            let tss_base = &raw const (*this).tss as u64;
            let tss_limit = (size_of::<Tss>() - 1) as u64;
            (*this).gdt[3] = tss_limit
                | ((tss_base & 0x00ff_ffff) << 16)
                | (0x89 << 40) // present, 64-bit TSS (available)
                | (((tss_base >> 24) & 0xff) << 56);
            (*this).gdt[4] = tss_base >> 32;

            let pointer = TablePointer {
                limit: (size_of::<[u64; 5]>() - 1) as u16,
                base: &raw const (*this).gdt as u64,
            };
            asm!("lgdt [{}]", in(reg) &pointer, options(readonly, nostack, preserves_flags));

            // Reload the code segment with a far return, then the others.
            asm!(
                "push {code}",
                "lea {tmp}, [rip + 2f]",
                "push {tmp}",
                "retfq",
                "2:",
                code = in(reg) u64::from(CODE_SELECTOR),
                tmp = lateout(reg) _,
                options(preserves_flags),
            );
            asm!(
                "mov ds, {data:x}",
                "mov es, {data:x}",
                "mov ss, {data:x}",
                "mov fs, {zero:x}",
                "mov gs, {zero:x}",
                data = in(reg) DATA_SELECTOR,
                zero = in(reg) 0u16,
                options(nomem, nostack, preserves_flags),
            );
            asm!("ltr {:x}", in(reg) TSS_SELECTOR, options(nomem, nostack, preserves_flags));
        }
    }
}

static BOOT_CPU: RacyCell<CpuTables> = RacyCell::new(CpuTables::new());

/// Loads the boot CPU's tables.
///
/// # Safety
/// Must be called once, on the boot CPU, before any other CPU is started.
pub unsafe fn load_boot_cpu() {
    // SAFETY: `BOOT_CPU` is a static, so it never moves or goes away. The
    // caller guarantees this is the only call, so nothing else is using it.
    unsafe { CpuTables::load(BOOT_CPU.get()) };
}

/// Makes a set of tables for another CPU core. They live for ever.
pub fn new_for_core() -> *mut CpuTables {
    // Built in place on the heap: the structure holds the emergency stacks
    // and is too large to pass around by value comfortably.
    let layout = core::alloc::Layout::new::<CpuTables>();
    // SAFETY: the layout has non-zero size. The memory is checked for
    // null and then fully initialised before the pointer is returned.
    unsafe {
        let tables = alloc::alloc::alloc(layout).cast::<CpuTables>();
        assert!(!tables.is_null(), "no memory for a core's tables");
        tables.write(CpuTables::new());
        tables
    }
}

/// Makes the current CPU use `tables`.
///
/// # Safety
/// `tables` must come from [`new_for_core`] and be used by no other CPU.
pub unsafe fn load_for_core(tables: *mut CpuTables) {
    // SAFETY: tables from `new_for_core` are never freed or moved, and the
    // caller guarantees they are this CPU's alone.
    unsafe { CpuTables::load(tables) };
}

const _: () = assert!(size_of::<Tss>() == 104);
