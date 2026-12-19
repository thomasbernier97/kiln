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
