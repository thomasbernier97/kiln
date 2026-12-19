# 0006: Tasks, cores and messages

Date: 2026-12-19. Milestone 3.

## Tasks and the scheduler

- A task has its own 1 MiB stack with a 1 MiB guard zone below it. Stacks
  are kept and reused, so creating a task does not map memory.
- Each core has its own scheduler and its own tasks. A task never moves to
  another core.
- Scheduling is cooperative and round-robin. A task runs until it yields or
  finishes.
- Each core also has the context it started in, on the core's own guarded
  stack. It runs only when no task is ready; tasks never yield to it. It is
  where the core sleeps.

Rejected: moving tasks between cores to balance load. It needs locking on
the run queues and makes every per-core structure harder. Not needed yet.

## No interrupt ever switches tasks

The timer interrupt does three things: counts a tick, credits the tick to
the running task (for accounting), and, on the first core only, advances
the counter that compiled programs watch. Programs check that counter at
every loop and function entry and yield by themselves when it has moved.

This is the brief's design. Its cost is visible in the benchmarks: the
check adds 7 instructions to every turn of a loop in a program (an empty
loop went from 3 to 10 instructions per turn).

Only one core advances the programs' counter, so a time slice is one tick
(1 ms) however many cores there are.

## Floating-point state

Because switches only happen at function calls, never from an interrupt,
no floating-point *values* are live at a switch: the calling convention
makes every floating-point register the caller's to save. This was checked
in Wasmtime's compiler source: compiled code calls into the runtime with a
convention in which all such registers are caller-saved. (The one
exception, a register-preserving convention, is used only for debugger
breakpoints, which Kiln does not enable.)

What must survive a switch are two control settings: the SSE control
register (rounding mode, exception masks) and the x87 control word. The
switch saves both, and restores them only if the next task's differ.

Two tests cover this: tasks with different rounding modes keep their own
across hundreds of switches, and two programs doing long floating-point
calculations get the same results interleaved as alone.

AVX is still off: the runtime is told the CPU has no AVX or FMA. Turning
it on means managing more CPU state, and would be a separate decision.

Rejected: saving all floating-point registers on every switch (correct but
slow, about 25 ns by itself, more than the whole 20 ns target); saving them
lazily on first use (each first use traps, which is slow in a virtual
machine).

## The runtime's per-thread values

Wasmtime keeps two per-thread pointers. They are stored per core and
swapped on every task switch, so each task (and each core's own context)
has its own pair. Storing them only per core, without the swap, would be
wrong: a program that yields in the middle of a call would leave its
pointer behind for the next task.

## Starting cores

The boot loader starts every core and parks the others. The first core
builds for each: per-core data, CPU tables with emergency stacks, and a
guarded stack; then releases it. Cores start one at a time.

Kiln requires x2APIC (the register-based mode of the interrupt controller).
Rejected: also supporting the older memory-mapped mode. Every x86-64 CPU
since about 2011 has x2APIC, and QEMU provides it.

## Stale mappings on other cores

When program memory is unmapped, or its access reduced, every other core
is interrupted to drop its cached mappings, and the caller waits until all
have answered. Frames are freed only after that. (An automated review
caught an earlier version that freed first.)

This is simple and slow: every release of program memory interrupts every
core. Fine for now; to be made selective later.

## Messages

- Every ordered pair of cores has its own queue: one sender, one receiver,
  no locks. A message is a function to call on the receiving core plus two
  numbers.
- A sleeping core is woken by an interrupt. The sender adds the message
  and then checks whether the receiver is asleep; the receiver announces
  sleep and then checks its queues. Both orderings are strict, so a message
  is never left with a sleeping core.
- *(Replaced by decision 0007: a core now checks its inbox at every
  scheduling point, and urgent messages reach a busy program promptly.)*
  **A busy core reads its inbox once per timer tick; an idle core reads it
  at once.** Checking on every yield cost more than the task switch itself.
  So a message to a busy core can wait up to 1 ms.

Rejected: one shared queue per core with a lock (contention between
senders); checking the inbox on every yield (cost about 5 ns per switch).

## Memory pools

- Each core keeps a stock of up to 64 single frames, refilled from and
  drained to the shared allocator half a stock at a time.
- Heap allocations up to 2048 bytes come from the calling core's own
  pools (eight block sizes), with no lock. A block freed on another core
  joins that core's pool. Larger allocations use the shared heap.

Not done: pools for 2 MiB blocks. (Returning pool memory to the shared
heap was added in decision 0007.)

## Running time is sampled

A task's running time is counted in timer ticks: each tick is credited to
the task it interrupts. Reading the clock on every switch instead cost
about 10 ns per switch. Sampling is exact enough for fairness (two endless
programs measured 202 and 202 ticks) and wrong for tasks that run for much
less than a tick at a time.

## Instruction counting and more than one core

QEMU's instruction-counting mode shares one count between all virtual
cores, so counted benchmarks run on one core. It also cannot read the
interrupt controller's timer ("Bad icount read"), so in that mode the timer
is not started and counted sections run with interrupts off. The message
benchmark posts to the core's own inbox there, which is the same code.
