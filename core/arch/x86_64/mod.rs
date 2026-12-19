//! Everything specific to x86-64. The rest of the core uses only what this
//! module exports.
//!
//! Parts that are pure logic (decoding a fault, page-table layout) also
//! build on the build machine for unit tests. Parts that touch hardware are
//! only built for the bare-metal target.

pub mod fault;
pub mod paging;

#[cfg(target_os = "none")]
mod cpu;
#[cfg(target_os = "none")]
mod interrupts;
#[cfg(target_os = "none")]
mod pit;
#[cfg(target_os = "none")]
mod port;
#[cfg(target_os = "none")]
pub mod serial;
#[cfg(target_os = "none")]
mod tables;

#[cfg(target_os = "none")]
pub use hardware::*;

#[cfg(target_os = "none")]
mod hardware {
    use core::arch::asm;

    use super::{cpu, interrupts, port, tables};

    /// How a run inside the emulator ended.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ExitStatus {
        Pass,
        Fail,
    }

    /// I/O port of QEMU's `isa-debug-exit` device, as set by the launcher.
    const DEBUG_EXIT_PORT: u16 = 0xf4;

    /// Stops the emulator and reports `status` through its exit code. On a
    /// machine without the debug-exit device this just stops the CPU.
    ///
    /// QEMU exits with `(value << 1) | 1`: Pass is exit code 33, Fail is 35.
    pub fn exit_emulator(status: ExitStatus) -> ! {
        let value: u32 = match status {
            ExitStatus::Pass => 0x10,
            ExitStatus::Fail => 0x11,
        };
        // SAFETY: writing to this port either reaches the debug-exit device
        // or, if the device is absent, is ignored by the machine.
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

    /// Runs a loop of exactly `2 * turns` instructions (`turns` must not be
    /// zero) and returns the time-stamp counter readings before and after.
    /// Used to check that instruction counting counts instructions.
    pub fn counted_loop(turns: u64) -> (u64, u64) {
        let start = timestamp();
        // SAFETY: a two-instruction loop that only decrements the register
        // it is given until it reaches zero.
        unsafe {
            asm!("2:", "dec {n}", "jnz 2b", n = inout(reg) turns => _, options(nomem, nostack));
        }
        (start, timestamp())
    }

    /// Sets up the boot CPU: its own segment and interrupt tables, a handler
    /// for every exception, and floating point.
    ///
    /// # Safety
    /// Must be called exactly once, on the boot CPU, with interrupts off,
    /// before anything relies on exceptions being handled.
    pub unsafe fn init_boot_cpu() {
        // SAFETY: the caller guarantees this is the single early call on the
        // boot CPU, which is what both functions require.
        unsafe {
            tables::load_boot_cpu();
            interrupts::load();
        }
        cpu::enable_floating_point();
        cpu::require_no_execute();
    }

    /// Makes this CPU use `space`.
    ///
    /// # Safety
    /// `space` must map everything the running code needs at the addresses
    /// it is using (code, data, stack), and must stay alive while active.
    pub unsafe fn activate(space: &super::paging::AddressSpace) {
        // SAFETY: passed on from the caller.
        unsafe { cpu::write_cr3(space.root()) };
    }

    /// Moves this CPU onto a new stack and calls `entry` there. The old
    /// stack is abandoned.
    ///
    /// # Safety
    /// `stack_top` must be the 16-byte-aligned upper end of mapped, writable
    /// memory that nothing else uses and that is large enough for `entry`.
    pub unsafe fn run_on_stack(stack_top: u64, entry: extern "C" fn() -> !) -> ! {
        // SAFETY: the caller provides a valid stack. `call` pushes a return
        // address (never used, since `entry` does not return), leaving the
        // stack aligned as a called function expects.
        unsafe {
            asm!(
                "mov rsp, {top}",
                "xor ebp, ebp",
                "call {entry}",
                "ud2",
                top = in(reg) stack_top,
                entry = in(reg) entry,
                options(noreturn),
            )
        }
    }

    /// The current stack pointer.
    pub fn stack_pointer() -> u64 {
        let value: u64;
        // SAFETY: copies a register; no side effects.
        unsafe { asm!("mov {}, rsp", out(reg) value, options(nomem, nostack, preserves_flags)) };
        value
    }

    /// The top-level page table this CPU is using now.
    pub fn active_root() -> u64 {
        cpu::read_cr3() & 0x000f_ffff_ffff_f000
    }

    /// Makes this CPU forget its cached mapping for the page at `virt`.
    /// Needed after unmapping or changing a page in the active address
    /// space.
    pub fn flush_page(virt: u64) {
        cpu::flush_page(virt);
    }

    /// Returns how many time-stamp counter ticks pass while the PC timer
    /// chip counts `pit_ticks` ticks. Used to calibrate the clock.
    pub fn timestamp_ticks_during(pit_ticks: u16) -> u64 {
        super::pit::timestamp_ticks_during(pit_ticks)
    }

    pub use super::interrupts::{FaultHook, set_fault_hook};

    /// How many breakpoint exceptions have been handled.
    pub fn breakpoints_seen() -> u64 {
        interrupts::breakpoints_seen()
    }

    /// Raises a breakpoint exception, which the core handles and returns
    /// from. Used to check that exception handling works.
    pub fn breakpoint() {
        // SAFETY: `int3` raises exception 3, whose handler returns to the
        // next instruction with all registers restored.
        unsafe { asm!("int3", options(nomem, nostack)) };
    }
}
