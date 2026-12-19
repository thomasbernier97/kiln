//! Switching the CPU from one task to another.
//!
//! A task switch is voluntary: a task calls into the scheduler, which calls
//! [`switch`]. Because it happens at a known point in ordinary code, the
//! compiler can be told exactly which registers do not survive it, and it
//! then saves only the ones it is actually using. The few it cannot be
//! told about are saved by hand on the task's own stack. Then the stack
//! pointer is swapped and execution continues in the other task, at this
//! same point.
//!
//! Floating point: at a switch no floating-point *values* are live (they
//! are all declared lost, like at any function call), but two control
//! settings must survive: the SSE control register (rounding mode and
//! exception masks) and the x87 control word. Both are saved, and restored
//! if the next task's differ from the current ones (loading them is slow,
//! and tasks nearly always have the same settings).
//! This is only correct because tasks are never switched by an interrupt.

use core::arch::{asm, global_asm};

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

/// Saves the running task's state in `from` and continues the task whose
/// state is in `to`. Returns when something later switches back to `from`.
///
/// # Safety
/// `to` must hold a state saved by an earlier `switch` or made by
/// [`prepare`], whose stack is still intact and not in use by any CPU.
/// `from` must stay valid until it is switched back to.
#[inline(always)]
pub unsafe fn switch(from: *mut Context, to: *const Context) {
    // What is on a suspended task's stack, lowest address first: the
    // address to continue at, its floating-point control settings, rbx and
    // rbp. (The compiler does not allow rbx or rbp to be declared lost, so
    // they are saved by hand.)
    //
    // `rax` carries the outgoing task's floating-point settings across the
    // switch, so the incoming side can tell whether its own differ.
    //
    // SAFETY: the caller guarantees `to` is a valid suspended state. Every
    // register the incoming task might have changed is either saved and
    // restored here or declared lost to the compiler, which then reloads
    // or saves what it needs. The stack pointer on leaving the block (in
    // the task that is resumed) is what it was when that task entered it.
    unsafe {
        asm!(
            "push rbp",
            "push rbx",
            "push 0",
            "stmxcsr [rsp]",
            "fnstcw [rsp + 4]",
            "mov rax, [rsp]",
            "lea rcx, [rip + 2f]",
            "push rcx",
            "mov [rdi], rsp",
            "mov rsp, [rsi]",
            "pop rcx",
            "jmp rcx",
            "2:",
            "cmp rax, [rsp]",
            "je 3f",
            "ldmxcsr [rsp]",
            "fldcw [rsp + 4]",
            "3:",
            "add rsp, 8",
            "pop rbx",
            "pop rbp",
            inout("rdi") from => _,
            inout("rsi") to => _,
            lateout("r12") _,
            lateout("r13") _,
            lateout("r14") _,
            lateout("r15") _,
            clobber_abi("C"),
        );
    }
}

// Where a new task starts. `switch` jumps here with the stack as `prepare`
// left it: the task's entry function, then a spare slot. It loads the
// default floating-point control settings (all exceptions masked, round to
// nearest) and calls the entry function with the stack aligned as a called
// function expects.
global_asm!(
    r#"
    .section .text.kiln_task_start, "ax"
    .global kiln_task_start
    .balign 16
kiln_task_start:
    pop rdx
    mov rax, 0x0000037f00001f80
    push rax
    ldmxcsr [rsp]
    fldcw [rsp + 4]
    xor ebp, ebp
    call rdx
    ud2
    "#
);

unsafe extern "C" {
    fn kiln_task_start();
}

/// Makes a state that, when switched to, starts running `entry` on the
/// stack whose upper end is `stack_top`.
///
/// # Safety
/// `stack_top` must be the 16-byte-aligned upper end of at least 128 bytes
/// of mapped, writable memory that nothing else is using.
pub unsafe fn prepare(stack_top: u64, entry: extern "C" fn() -> !) -> Context {
    // Lowest address first: where `switch` jumps, what the start routine
    // pops, and one spare slot. After the start routine's pop and push the
    // stack pointer is `stack_top - 16`, which is the alignment a `call`
    // must be made with.
    let frame: [u64; 3] = [kiln_task_start as *const () as u64, entry as *const () as u64, 0];
    let stack_pointer = stack_top - size_of_val(&frame) as u64;
    // SAFETY: the caller guarantees this memory is writable and unused.
    unsafe { (stack_pointer as *mut [u64; 3]).write(frame) };
    Context { stack_pointer }
}
