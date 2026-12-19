//! The local interrupt controller each CPU core has (the "local APIC"), in
//! its register-based mode ("x2APIC").
//!
//! Kiln uses it for three things: a periodic timer on each core, sending an
//! interrupt from one core to another, and telling the CPU when an
//! interrupt has been dealt with.

use core::sync::atomic::{AtomicU64, Ordering};

use super::cpu::{read_msr, write_msr};

/// Interrupt numbers Kiln assigns.
pub const TIMER_VECTOR: u8 = 0x20;
/// Sent to a sleeping core to wake it; the handler does nothing else.
pub const WAKE_VECTOR: u8 = 0x21;
/// Tells a core to forget its cached page mappings.
pub const FLUSH_VECTOR: u8 = 0x22;
pub const SPURIOUS_VECTOR: u8 = 0xff;

const APIC_BASE: u32 = 0x1b;
const ID: u32 = 0x802;
const END_OF_INTERRUPT: u32 = 0x80b;
const SPURIOUS: u32 = 0x80f;
const INTERRUPT_COMMAND: u32 = 0x830;
const TIMER: u32 = 0x832;
const TIMER_INITIAL_COUNT: u32 = 0x838;
const TIMER_CURRENT_COUNT: u32 = 0x839;
const TIMER_DIVIDE: u32 = 0x83e;

const TIMER_PERIODIC: u64 = 1 << 17;
const TIMER_MASKED: u64 = 1 << 16;

/// Switches this core's interrupt controller on, in x2APIC mode.
///
/// Kiln requires x2APIC, which every x86-64 CPU made since about 2011 has,
/// and which QEMU provides. It avoids mapping the controller's registers
/// into memory.
pub fn init() {
    let features = core::arch::x86_64::__cpuid(1);
    assert!(
        features.ecx & (1 << 21) != 0,
        "this CPU has no x2APIC, which Kiln requires"
    );
    // SAFETY: the CPU supports x2APIC (checked above). These writes enable
    // the controller in that mode and set the "spurious interrupt" number;
    // the core has a handler for every interrupt number.
    unsafe {
        write_msr(APIC_BASE, read_msr(APIC_BASE) | (1 << 11) | (1 << 10));
        write_msr(SPURIOUS, 0x100 | u64::from(SPURIOUS_VECTOR));
        write_msr(TIMER, TIMER_MASKED);
    }
}

/// This core's hardware identifier.
pub fn id() -> u32 {
    read_msr(ID) as u32
}

/// Tells the controller the current interrupt has been handled.
pub fn end_of_interrupt() {
    // SAFETY: writing zero to this register is the documented way to
    // acknowledge an interrupt and has no other effect.
    unsafe { write_msr(END_OF_INTERRUPT, 0) };
}

/// Sends interrupt `vector` to the core with hardware identifier `apic_id`.
pub fn send(apic_id: u32, vector: u8) {
    // SAFETY: a fixed-delivery interrupt to one core; every core has a
    // handler for every vector.
    unsafe {
        write_msr(
            INTERRUPT_COMMAND,
            (u64::from(apic_id) << 32) | u64::from(vector),
        )
    };
}

/// Sends interrupt `vector` to every core except this one.
pub fn send_to_all_others(vector: u8) {
    const ALL_EXCLUDING_SELF: u64 = 0b11 << 18;
    // SAFETY: as for `send`.
    unsafe { write_msr(INTERRUPT_COMMAND, ALL_EXCLUDING_SELF | u64::from(vector)) };
}

/// The timer's count for one period, measured once and reused by every core
/// (all cores' timers run at the same rate).
static TIMER_PERIOD_COUNT: AtomicU64 = AtomicU64::new(0);

/// Starts this core's timer, interrupting `hz` times a second.
/// `wait_ns` must wait for the given number of nanoseconds.
pub fn start_timer(hz: u64, wait_ns: impl Fn(u64)) {
    let mut count = TIMER_PERIOD_COUNT.load(Ordering::Relaxed);
    // SAFETY: programs this core's own timer. The divide setting, the
    // masked one-shot used for measuring and the final periodic mode are
    // all standard uses; the core has a handler for `TIMER_VECTOR`.
    unsafe {
        write_msr(TIMER_DIVIDE, 0b0011); // count at 1/16 of the bus rate
        if count == 0 {
            // Measure how far the timer counts in 2 ms.
            const SAMPLE_NS: u64 = 2_000_000;
            write_msr(TIMER, TIMER_MASKED);
            write_msr(TIMER_INITIAL_COUNT, 0xffff_ffff);
            wait_ns(SAMPLE_NS);
            let elapsed = 0xffff_ffff - read_msr(TIMER_CURRENT_COUNT);
            write_msr(TIMER_INITIAL_COUNT, 0);
            count = (elapsed * (1_000_000_000 / SAMPLE_NS) / hz).max(1);
            TIMER_PERIOD_COUNT.store(count, Ordering::Relaxed);
        }
        write_msr(TIMER, TIMER_PERIODIC | u64::from(TIMER_VECTOR));
        write_msr(TIMER_INITIAL_COUNT, count);
    }
}
