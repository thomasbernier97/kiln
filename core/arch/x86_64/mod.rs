//! Everything specific to x86-64. The rest of the core uses only what this
//! module exports.
//!
//! Parts that are pure logic (decoding a fault, page-table layout) also
//! build on the build machine for unit tests. Parts that touch hardware are
//! only built for the bare-metal target.

pub mod fault;
pub mod paging;

#[cfg(target_os = "none")]
mod apic;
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
mod switch;
#[cfg(target_os = "none")]
mod tables;

#[cfg(target_os = "none")]
pub use hardware::*;

#[cfg(target_os = "none")]
mod hardware {
    use core::arch::asm;

    use super::{apic, cpu, interrupts, port, tables};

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

    /// One core's CPU tables. See [`new_core_tables`].
    pub use super::tables::CpuTables;

    /// Makes the tables another CPU core needs. They live for ever.
    pub fn new_core_tables() -> *mut CpuTables {
        tables::new_for_core()
    }

    /// Sets up a CPU core other than the boot core: the core's page
    /// tables, its own segment tables, the shared interrupt table and
    /// floating point.
    ///
    /// # Safety
    /// Must be called once on each such core, first thing, with interrupts
    /// off. `page_table_root` must be the core's address space and
    /// `tables` must come from [`new_core_tables`] and be this CPU's alone.
    pub unsafe fn init_secondary_cpu(page_table_root: u64, tables: *mut CpuTables) {
        // SAFETY: the core's address space maps the core image and the
        // direct map (which holds this CPU's current stack) exactly as the
        // boot loader's tables do, so the switch is invisible to running
        // code. The rest is as for `init_boot_cpu`.
        unsafe {
            cpu::write_cr3(page_table_root);
            tables::load_for_core(tables);
            interrupts::load_on_this_cpu();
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
    pub use super::switch::{Context, prepare, switch};

    /// Points this CPU at its own per-core data. See
    /// [`cpu::set_core_pointer`].
    ///
    /// # Safety
    /// As for [`cpu::set_core_pointer`].
    pub unsafe fn set_core_pointer(address: usize) {
        // SAFETY: passed on from the caller.
        unsafe { cpu::set_core_pointer(address) };
    }

    /// The address of this CPU's per-core data.
    #[inline]
    pub fn core_pointer() -> usize {
        cpu::core_pointer()
    }

    /// Switches on this core's interrupt controller and returns the core's
    /// hardware identifier.
    pub fn init_interrupt_controller() -> u32 {
        apic::init();
        apic::id()
    }

    /// Starts this core's periodic timer interrupt.
    pub fn start_timer(hz: u64) {
        apic::start_timer(hz, crate::clock::spin_for_ns);
    }

    /// Wakes the core with the given hardware identifier if it is asleep.
    pub fn wake_core(apic_id: u32) {
        apic::send(apic_id, apic::WAKE_VECTOR);
    }

    pub fn enable_interrupts() {
        // SAFETY: the core has a handler for every interrupt, and handlers
        // never switch tasks or take locks.
        unsafe { asm!("sti", options(nomem, nostack)) };
    }

    pub fn disable_interrupts() {
        // SAFETY: only delays interrupts.
        unsafe { asm!("cli", options(nomem, nostack)) };
    }

    pub fn interrupts_enabled() -> bool {
        let flags: u64;
        // SAFETY: reads the flags register by way of the stack.
        unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(nomem, preserves_flags)) };
        flags & (1 << 9) != 0
    }

    /// Runs `f` with interrupts off, restoring the previous setting after.
    pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
        let were_enabled = interrupts_enabled();
        disable_interrupts();
        let result = f();
        if were_enabled {
            enable_interrupts();
        }
        result
    }

    /// Enables interrupts and stops the CPU until the next one arrives.
    /// An interrupt that arrives just before the stop is not missed: the
    /// CPU only starts accepting interrupts after the instruction that
    /// follows `sti`, which is the `hlt`.
    pub fn wait_for_interrupt() {
        // SAFETY: stops the CPU until an interrupt; touches no memory.
        unsafe { asm!("sti", "hlt", options(nomem, nostack)) };
    }

    /// Makes every other core forget its cached page mappings, and waits
    /// until they have. Needed after removing or restricting a mapping
    /// that another core may have used. `others` is the number of other
    /// cores that are running.
    pub fn flush_other_cores(others: usize) {
        interrupts::flush_other_cores(others);
    }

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
