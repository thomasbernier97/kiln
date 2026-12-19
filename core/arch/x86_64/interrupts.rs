//! The interrupt table and the handler for processor exceptions.
//!
//! Every one of the 256 interrupt vectors has a small entry stub. The stubs
//! save the registers into a [`TrapFrame`] and call [`dispatch`]. An
//! exception in the core is a bug, so the handler prints a crash report and
//! stops; the one exception that returns is the breakpoint.

use core::arch::{asm, global_asm};
use core::fmt;
use core::mem::size_of;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::fault::{self, PageFault};
use super::tables::{CODE_SELECTOR, DOUBLE_FAULT_STACK, MACHINE_CHECK_STACK, NMI_STACK};
use super::{ExitStatus, apic, cpu, exit_emulator};
use crate::println;
use crate::sync::RacyCell;

/// The registers at the moment of an interrupt, in the order the entry code
/// pushes them (lowest address first).
#[repr(C)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    // Pushed by the CPU:
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

const _: () = assert!(size_of::<TrapFrame>() == 22 * 8);

// One 16-byte stub per vector. Where the CPU does not push an error code the
// stub pushes a zero, so every frame has the same shape. The condition must
// match `fault::has_error_code`.
global_asm!(
    r#"
    .section .text.kiln_interrupts, "ax"
    .balign 16
    .global kiln_interrupt_stubs
kiln_interrupt_stubs:
    .set vector, 0
    .rept 256
    .balign 16
    .if (vector == 8) || ((vector >= 10) && (vector <= 14)) || (vector == 17) || (vector == 21) || (vector == 29) || (vector == 30)
    .else
    push 0
    .endif
    push vector
    jmp kiln_interrupt_common
    .set vector, vector + 1
    .endr

    .balign 16
kiln_interrupt_common:
    push rax
    push rcx
    push rdx
    push rbx
    push rbp
    push rsi
    push rdi
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    call {dispatch}
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rdi
    pop rsi
    pop rbp
    pop rbx
    pop rdx
    pop rcx
    pop rax
    add rsp, 16
    iretq
    "#,
    dispatch = sym dispatch,
);

const STUB_SIZE: usize = 16;

unsafe extern "C" {
    /// The first of the 256 entry stubs.
    static kiln_interrupt_stubs: u8;
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Gate {
    offset_low: u16,
    selector: u16,
    emergency_stack: u8,
    kind: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl Gate {
    const EMPTY: Gate = Gate {
        offset_low: 0,
        selector: 0,
        emergency_stack: 0,
        kind: 0,
        offset_mid: 0,
        offset_high: 0,
        reserved: 0,
    };

    fn new(handler: u64, emergency_stack: u8) -> Self {
        Gate {
            offset_low: handler as u16,
            selector: CODE_SELECTOR,
            emergency_stack,
            kind: 0x8e, // present, supervisor only, interrupts off on entry
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

#[repr(C, align(16))]
struct Table([Gate; 256]);

#[repr(C, packed)]
struct TablePointer {
    limit: u16,
    base: u64,
}

/// The interrupt table. The same table serves every CPU.
static TABLE: RacyCell<Table> = RacyCell::new(Table([Gate::EMPTY; 256]));

/// Fills in the interrupt table and makes this CPU use it.
///
/// # Safety
/// Must be called once, on the boot CPU, after its segment tables are
/// loaded and before any other CPU is started.
pub unsafe fn load() {
    // SAFETY: the caller guarantees nothing else is running, so writing the
    // static table is not a race. The stub addresses are real code: the
    // assembly above defines 256 stubs of `STUB_SIZE` bytes each, starting
    // at `kiln_interrupt_stubs`. The table is a static, so the pointer given
    // to the CPU stays valid.
    unsafe {
        let stubs = &raw const kiln_interrupt_stubs as u64;
        let table = &mut (*TABLE.get()).0;
        for (vector, gate) in table.iter_mut().enumerate() {
            let emergency_stack = match vector {
                2 => NMI_STACK,
                8 => DOUBLE_FAULT_STACK,
                18 => MACHINE_CHECK_STACK,
                _ => 0,
            };
            *gate = Gate::new(stubs + (vector * STUB_SIZE) as u64, emergency_stack);
        }
    }
    // SAFETY: the table has just been filled in.
    unsafe { load_on_this_cpu() };
}

/// Makes this CPU use the interrupt table. Every CPU shares the one table.
///
/// # Safety
/// [`load`] must have run (on the boot core) first, and this CPU's segment
/// tables must be loaded.
pub unsafe fn load_on_this_cpu() {
    let pointer = TablePointer {
        limit: (size_of::<Table>() - 1) as u16,
        base: TABLE.get() as u64,
    };
    // SAFETY: the table is a filled-in static, so the pointer given to the
    // CPU stays valid.
    unsafe { asm!("lidt [{}]", in(reg) &pointer, options(readonly, nostack, preserves_flags)) };
}

static BREAKPOINTS: AtomicU64 = AtomicU64::new(0);

pub fn breakpoints_seen() -> u64 {
    BREAKPOINTS.load(Ordering::Relaxed)
}

/// A function that is told about faults which a running program, rather
/// than the core, may have caused: `(instruction, frame pointer, address
/// accessed if it was a page fault)`. It returns only if the fault was not
/// a program's.
pub type FaultHook = unsafe fn(u64, u64, Option<u64>);

static FAULT_HOOK: AtomicUsize = AtomicUsize::new(0);

pub fn set_fault_hook(hook: FaultHook) {
    FAULT_HOOK.store(hook as usize, Ordering::Release);
}

/// Called by the entry stubs for every interrupt and exception.
extern "C" fn dispatch(frame: &mut TrapFrame) {
    match frame.vector {
        3 => {
            BREAKPOINTS.fetch_add(1, Ordering::Relaxed);
        }
        // The faults compiled programs can cause: divide error, invalid
        // instruction (how compiled code signals a trap), general
        // protection and page fault. Offer them to the runtime first.
        0 | 6 | 13 | 14 => {
            offer_to_runtime(frame);
            crash(frame)
        }
        TIMER => {
            crate::percore::on_timer_tick();
            apic::end_of_interrupt();
        }
        // Waking the core is all this interrupt is for.
        WAKE => apic::end_of_interrupt(),
        FLUSH => {
            // SAFETY: reloading the page-table register with its own value
            // changes no mapping; it only empties the CPU's cache of them.
            unsafe { cpu::write_cr3(cpu::read_cr3()) };
            FLUSHES_DONE.fetch_add(1, Ordering::SeqCst);
            apic::end_of_interrupt();
        }
        // A "spurious" interrupt needs no acknowledgement.
        SPURIOUS => {}
        _ => crash(frame),
    }
}

const TIMER: u64 = apic::TIMER_VECTOR as u64;
const WAKE: u64 = apic::WAKE_VECTOR as u64;
const FLUSH: u64 = apic::FLUSH_VECTOR as u64;
const SPURIOUS: u64 = apic::SPURIOUS_VECTOR as u64;

static FLUSHES_DONE: AtomicU64 = AtomicU64::new(0);
static FLUSH_LOCK: crate::sync::SpinLock<()> = crate::sync::SpinLock::new(());

/// See [`super::flush_other_cores`].
pub fn flush_other_cores(others: usize) {
    if others == 0 {
        return;
    }
    let _one_at_a_time = FLUSH_LOCK.lock();
    let target = FLUSHES_DONE.load(Ordering::SeqCst) + others as u64;
    apic::send_to_all_others(apic::FLUSH_VECTOR);
    // The other cores answer within microseconds unless one has interrupts
    // off for a long time, which would be a bug; say so instead of hanging.
    let deadline = super::timestamp() + crate::clock::rate().ns_to_ticks(2_000_000_000);
    while FLUSHES_DONE.load(Ordering::SeqCst) < target {
        assert!(
            super::timestamp() < deadline,
            "a core did not answer a page-mapping flush"
        );
        core::hint::spin_loop();
    }
}

/// Gives the runtime the chance to claim a fault. Does not return if it
/// does: the runtime continues in the core function that called into the
/// program, abandoning this handler's stack frames.
fn offer_to_runtime(frame: &TrapFrame) {
    let hook = FAULT_HOOK.load(Ordering::Acquire);
    // Not while reporting a crash: the report must never be abandoned.
    if hook == 0 || CRASH_DEPTH.load(Ordering::Relaxed) != 0 {
        return;
    }
    let fault_address = (frame.vector == 14).then(cpu::read_cr2);
    // If the program was running with interrupts on, turn them back on:
    // the hook does not return here when it claims the fault, and the code
    // it continues in expects interrupts as they were. An interrupt
    // arriving while the hook runs is harmless; handlers only count ticks.
    if frame.rflags & (1 << 9) != 0 {
        super::enable_interrupts();
    }
    // SAFETY: a non-zero value was stored by `set_fault_hook` from a
    // `FaultHook`. These four exceptions run on the stack that was in use
    // when they happened (no emergency stack), which is what the hook
    // needs in order to continue further up it. Interrupts were off before
    // the fault and are still off, so nothing else depends on this handler
    // returning.
    unsafe {
        let hook: FaultHook = core::mem::transmute(hook);
        hook(frame.rip, frame.rbp, fault_address);
    }
}

/// How many crashes are being reported: more than one means the report
/// itself faulted.
static CRASH_DEPTH: AtomicU64 = AtomicU64::new(0);

/// Prints a crash report and stops the machine.
fn crash(frame: &TrapFrame) -> ! {
    match CRASH_DEPTH.fetch_add(1, Ordering::Relaxed) {
        0 => {
            println!();
            let report = CrashReport {
                frame,
                fault_address: cpu::read_cr2(),
                tables: cpu::read_cr3(),
            };
            println!("{report}");
        }
        // The report itself faulted. Say so with the simplest possible
        // output (a fixed string, no formatting) and stop.
        1 => crate::console::write_str("\nkiln: CRASH: another fault while reporting a crash\n"),
        // Even that faulted: stop silently instead of faulting for ever.
        _ => {}
    }
    exit_emulator(ExitStatus::Fail)
}

unsafe extern "C" {
    static __kiln_text_start: u8;
    static __kiln_text_end: u8;
}

fn in_core_code(address: u64) -> bool {
    let start = &raw const __kiln_text_start as u64;
    let end = &raw const __kiln_text_end as u64;
    (start..end).contains(&address)
}

struct CrashReport<'a> {
    frame: &'a TrapFrame,
    fault_address: u64,
    tables: u64,
}

impl CrashReport<'_> {
    /// True if the faulting access or the stack pointer is in the guard
    /// zone below the core's stack.
    fn stack_overflowed(&self) -> bool {
        crate::mem::stacks::in_guard(self.fault_address)
            || crate::mem::stacks::in_guard(self.frame.rsp)
    }
}

impl fmt::Display for CrashReport<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = self.frame;
        let vector = r.vector as u8;
        writeln!(
            f,
            "kiln: CRASH: {} (exception {vector})",
            fault::exception_name(vector)
        )?;

        match vector {
            14 => {
                let fault = PageFault::from_error_code(r.error_code);
                writeln!(f, "  what:  {}", fault.describe(self.fault_address))?;
            }
            13 => writeln!(
                f,
                "  what:  the CPU refused an instruction; often a wild pointer \
                 (an address that is not valid on this CPU)"
            )?,
            8 if self.stack_overflowed() => writeln!(
                f,
                "  what:  a stack in the core overflowed (it ran into the guard zone below the \
                 stack; usually runaway recursion)"
            )?,
            8 => writeln!(
                f,
                "  what:  an exception could not be delivered; often a stack overflow in the core"
            )?,
            6 => writeln!(
                f,
                "  what:  the CPU met bytes that are not a valid instruction"
            )?,
            0 => writeln!(
                f,
                "  what:  integer division by zero, or a quotient too large"
            )?,
            _ => {}
        }

        let place = if in_core_code(r.rip) {
            "inside the core's code"
        } else {
            "outside the core's code"
        };
        writeln!(f, "  where: instruction at {:#018x}, {place}", r.rip)?;
        if let Some(test) = crate::testing::running() {
            writeln!(f, "  while: running test {test}")?;
        }
        if fault::has_error_code(vector) {
            writeln!(f, "  error code: {:#x}", r.error_code)?;
        }
        writeln!(
            f,
            "  rip={:016x} rsp={:016x} rflags={:016x}",
            r.rip, r.rsp, r.rflags
        )?;
        writeln!(
            f,
            "  cs={:04x} ss={:04x} cr2={:016x} cr3={:016x}",
            r.cs, r.ss, self.fault_address, self.tables
        )?;
        writeln!(
            f,
            "  rax={:016x} rbx={:016x} rcx={:016x} rdx={:016x}",
            r.rax, r.rbx, r.rcx, r.rdx
        )?;
        writeln!(
            f,
            "  rsi={:016x} rdi={:016x} rbp={:016x} r8 ={:016x}",
            r.rsi, r.rdi, r.rbp, r.r8
        )?;
        writeln!(
            f,
            "  r9 ={:016x} r10={:016x} r11={:016x} r12={:016x}",
            r.r9, r.r10, r.r11, r.r12
        )?;
        write!(
            f,
            "  r13={:016x} r14={:016x} r15={:016x}",
            r.r13, r.r14, r.r15
        )
    }
}

crate::core_test! {
    fn breakpoint_exception_is_handled_and_returns() {
        let before = breakpoints_seen();
        super::breakpoint();
        super::breakpoint();
        assert_eq!(breakpoints_seen(), before + 2);
    }
}

crate::core_test! {
    fn registers_survive_an_exception() {
        let (a, b, c): (u64, u64, u64);
        // SAFETY: loads three registers, raises a breakpoint (handled, and
        // returns with registers restored), and reads them back. The stack
        // is used by the exception, which the default options permit.
        unsafe {
            asm!(
                "int3",
                inout("r12") 0x1111_1111_1111_1111_u64 => a,
                inout("r15") 0x2222_2222_2222_2222_u64 => b,
                inout("rax") 0x3333_3333_3333_3333_u64 => c,
            );
        }
        assert_eq!((a, b, c), (0x1111_1111_1111_1111, 0x2222_2222_2222_2222, 0x3333_3333_3333_3333));
    }
}
