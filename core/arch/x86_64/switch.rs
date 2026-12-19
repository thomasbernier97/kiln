//! Switching the CPU from one task to another.
//!
//! A task switch is voluntary: a task calls into the scheduler, which calls
//! [`switch`]. Because it is an ordinary function call, the calling
//! convention already guarantees that only a handful of registers hold
//! anything the task still needs. Those are saved on the task's own stack,
//! the stack pointer is swapped, and the same registers are restored from
//! the next task's stack.
//!
//! Floating point: at a function call no floating-point *values* are live
//! (all such registers belong to the caller to save), but two control
//! settings must survive: the SSE control register (rounding mode and
//! exception masks) and the x87 control word. Both are saved, and restored
//! if the next task's differ from the current ones (loading them is slow,
//! and tasks nearly always have the same settings).
//! This is only correct because tasks are never switched by an interrupt.

use core::arch::global_asm;

/// A suspended task's saved state: just its stack pointer. Everything else
/// is on its stack.
#[repr(C)]
pub struct Context {
    stack_pointer: u64,
}

impl Context {
    pub const fn empty() -> Self {
        Self { stack_pointer: 0 }
    }
}

global_asm!(
    r#"
    .section .text.kiln_switch, "ax"
    .global kiln_switch
    .balign 16
kiln_switch:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    push 0
    stmxcsr [rsp]
    fnstcw [rsp + 4]
    mov rax, [rsp]
    mov [rdi], rsp
    mov rsp, [rsi]
    cmp rax, [rsp]
    je 2f
    ldmxcsr [rsp]
    fldcw [rsp + 4]
2:
    add rsp, 8
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret
    "#
);

unsafe extern "C" {
    fn kiln_switch(from: *mut Context, to: *const Context);
}

/// Saves the running task's state in `from` and continues the task whose
/// state is in `to`. Returns when something later switches back to `from`.
///
/// # Safety
/// `to` must hold a state saved by an earlier `switch` or made by
/// [`prepare`], whose stack is still intact and not in use by any CPU.
/// `from` must stay valid until it is switched back to.
pub unsafe fn switch(from: *mut Context, to: *const Context) {
    // SAFETY: passed on from the caller.
    unsafe { kiln_switch(from, to) };
}

/// The default floating-point control settings: all exceptions masked,
/// round to nearest.
const DEFAULT_MXCSR: u32 = 0x1f80;
const DEFAULT_X87_CONTROL: u32 = 0x037f;

/// Makes a state that, when switched to, starts running `entry` on the
/// stack whose upper end is `stack_top`.
///
/// # Safety
/// `stack_top` must be the 16-byte-aligned upper end of at least 128 bytes
/// of mapped, writable memory that nothing else is using.
pub unsafe fn prepare(stack_top: u64, entry: extern "C" fn() -> !) -> Context {
    // What `kiln_switch` pops, lowest address first: the floating-point
    // control settings, six registers, then the address to "return" to.
    // One more slot above keeps the stack aligned the way a function
    // expects on entry.
    let frame: [u64; 9] = [
        u64::from(DEFAULT_MXCSR) | (u64::from(DEFAULT_X87_CONTROL) << 32),
        0,
        0,
        0,
        0,
        0,
        0,
        entry as usize as u64,
        0,
    ];
    let stack_pointer = stack_top - size_of_val(&frame) as u64;
    // SAFETY: the caller guarantees this memory is writable and unused.
    unsafe { (stack_pointer as *mut [u64; 9]).write(frame) };
    Context { stack_pointer }
}
