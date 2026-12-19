//! Everything specific to x86-64. The rest of the core uses only what this
//! module exports.

use core::arch::asm;

mod port;
pub mod serial;

/// How a run inside the emulator ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStatus {
    Pass,
    Fail,
}

/// I/O port of QEMU's `isa-debug-exit` device, as configured by the launcher.
const DEBUG_EXIT_PORT: u16 = 0xf4;

/// Stops the emulator and reports `status` through its exit code. On a
/// machine without the debug-exit device this just stops the CPU.
///
/// QEMU exits with `(value << 1) | 1`, so Pass is exit code 33 and Fail 35.
pub fn exit_emulator(status: ExitStatus) -> ! {
    let value: u32 = match status {
        ExitStatus::Pass => 0x10,
        ExitStatus::Fail => 0x11,
    };
    // SAFETY: writing to this port either reaches the debug-exit device or,
    // if the device is absent, is ignored by the machine.
    unsafe { port::write_u32(DEBUG_EXIT_PORT, value) };
    halt_forever()
}

/// Stops this CPU for good.
pub fn halt_forever() -> ! {
    loop {
        // SAFETY: disabling interrupts and halting touches no memory and
        // leaves the CPU idle, which is the intent.
        unsafe { asm!("cli", "hlt", options(nomem, nostack)) };
    }
}

/// The CPU's time-stamp counter: a count of ticks since reset.
pub fn timestamp() -> u64 {
    let low: u32;
    let high: u32;
    // SAFETY: `lfence` and `rdtsc` only read CPU state and write the two
    // named registers. `rdtsc` is permitted in supervisor mode.
    unsafe {
        asm!("lfence", "rdtsc", out("eax") low, out("edx") high, options(nomem, nostack));
    }
    (u64::from(high) << 32) | u64::from(low)
}
