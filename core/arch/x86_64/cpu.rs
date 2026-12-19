//! Control registers and CPU features.

use core::arch::asm;

pub fn read_cr2() -> u64 {
    let value: u64;
    // SAFETY: reading a control register has no side effects and is allowed
    // in supervisor mode.
    unsafe { asm!("mov {}, cr2", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

pub fn read_cr3() -> u64 {
    let value: u64;
    // SAFETY: as for `read_cr2`.
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

fn read_cr0() -> u64 {
    let value: u64;
    // SAFETY: as for `read_cr2`.
    unsafe { asm!("mov {}, cr0", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

fn read_cr4() -> u64 {
    let value: u64;
    // SAFETY: as for `read_cr2`.
    unsafe { asm!("mov {}, cr4", out(reg) value, options(nomem, nostack, preserves_flags)) };
    value
}

const CR0_MONITOR_COPROCESSOR: u64 = 1 << 1;
const CR0_EMULATE_COPROCESSOR: u64 = 1 << 2;
const CR0_NATIVE_FP_ERRORS: u64 = 1 << 5;
const CR4_FXSAVE: u64 = 1 << 9;
const CR4_SIMD_EXCEPTIONS: u64 = 1 << 10;

/// Switches on x87 and SSE floating point, which the boot loader leaves off.
///
/// The core itself is compiled without floating point, but compiled
/// WebAssembly programs use it. Every x86-64 CPU has SSE2, so no feature
/// check is needed.
pub fn enable_floating_point() {
    let cr0 =
        (read_cr0() & !CR0_EMULATE_COPROCESSOR) | CR0_MONITOR_COPROCESSOR | CR0_NATIVE_FP_ERRORS;
    let cr4 = read_cr4() | CR4_FXSAVE | CR4_SIMD_EXCEPTIONS;
    let default_mxcsr: u32 = 0x1f80; // all SIMD exceptions masked, round to nearest
    // SAFETY: these writes only change floating-point behaviour: they turn
    // the FPU on and tell the CPU the core will handle SSE state and errors
    // (it has handlers for both exceptions). `fninit` and `ldmxcsr` reset
    // floating-point state, which nothing is using yet.
    unsafe {
        asm!("mov cr0, {}", in(reg) cr0, options(nomem, nostack, preserves_flags));
        asm!("mov cr4, {}", in(reg) cr4, options(nomem, nostack, preserves_flags));
        asm!("fninit", "ldmxcsr [{}]", in(reg) &default_mxcsr, options(nostack, preserves_flags));
    }
}

const EFER: u32 = 0xc000_0080;
const EFER_NO_EXECUTE_ENABLE: u64 = 1 << 11;

pub fn read_msr(register: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: reading a model-specific register that exists on every x86-64
    // CPU (callers pass only such registers) has no side effects.
    unsafe {
        asm!("rdmsr", in("ecx") register, out("eax") low, out("edx") high, options(nomem, nostack, preserves_flags));
    }
    (u64::from(high) << 32) | u64::from(low)
}

/// # Safety
/// The caller must know that writing `value` to `register` is sound.
pub unsafe fn write_msr(register: u32, value: u64) {
    // SAFETY: the caller vouches for the effect of the write.
    unsafe {
        asm!("wrmsr", in("ecx") register, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nomem, nostack, preserves_flags));
    }
}

/// Makes sure the CPU honours "no execute" in page tables, which the core's
/// memory protection relies on. Every x86-64 CPU made since about 2004
/// supports it; the core refuses to run on one that does not.
pub fn require_no_execute() {
    let extended = core::arch::x86_64::__cpuid(0x8000_0001);
    assert!(
        extended.edx & (1 << 20) != 0,
        "this CPU does not support no-execute pages"
    );
    let efer = read_msr(EFER);
    if efer & EFER_NO_EXECUTE_ENABLE == 0 {
        // SAFETY: the CPU supports the feature (checked above); enabling it
        // only makes the no-execute bit in page tables take effect.
        unsafe { write_msr(EFER, efer | EFER_NO_EXECUTE_ENABLE) };
    }
}

const GS_BASE: u32 = 0xc000_0101;

/// Makes `address` what this CPU finds through its GS register. Kiln points
/// each core's GS at that core's own data.
///
/// # Safety
/// `address` must be the address of this core's data, which must begin with
/// a word holding that same address and must live for ever.
pub unsafe fn set_core_pointer(address: usize) {
    // SAFETY: writing the GS base only changes what GS-relative reads see;
    // the caller guarantees the target is valid.
    unsafe { write_msr(GS_BASE, address as u64) };
}

/// The address set by [`set_core_pointer`] on this CPU.
pub fn core_pointer() -> usize {
    let address: usize;
    // SAFETY: reads the first word of this core's data through GS, which
    // `set_core_pointer` promised holds the data's own address.
    unsafe {
        asm!("mov {}, gs:[0]", out(reg) address, options(nostack, preserves_flags, readonly))
    };
    address
}

/// Makes the CPU use the page tables whose top-level table is at `root`.
///
/// # Safety
/// The tables must map everything the running code needs at the addresses
/// it is using: its code, data and stack.
pub unsafe fn write_cr3(root: u64) {
    // SAFETY: the caller guarantees the new tables keep the running code
    // mapped.
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

/// Makes the CPU forget its cached mapping for the page containing `virt`.
pub fn flush_page(virt: u64) {
    // SAFETY: `invlpg` only drops a cache entry; the next access re-reads
    // the page tables.
    unsafe { asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags)) };
}

crate::core_test! {
    fn sse_instructions_run() {
        let input: [u64; 2] = [0x1111_2222_3333_4444, 0x5555_6666_7777_8888];
        let mut output: [u64; 2] = [0; 2];
        // SAFETY: copies 16 bytes from `input` to `output` through an SSE
        // register; both pointers are valid for 16 bytes. `xmm0` is declared
        // as overwritten.
        unsafe {
            asm!(
                "movdqu xmm0, [{src}]",
                "movdqu [{dst}], xmm0",
                src = in(reg) &input,
                dst = in(reg) &mut output,
                out("xmm0") _,
                options(nostack, preserves_flags),
            );
        }
        assert_eq!(input, output);
    }
}
