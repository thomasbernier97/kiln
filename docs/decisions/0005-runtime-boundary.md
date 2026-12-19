# 0005: How the core and the runtime fit together

Date: 2026-12-19. Milestone 2.

## The boundary

`kiln-rt` is the only crate that names a Wasmtime type. It has four parts:

- **settings**: the engine configuration, shared by the compiler on the
  build machine and the runtime in the core, so the two cannot drift apart.
- **compile** (build machine only): WebAssembly in, native code out.
  `kiln-build` calls it; it never names Wasmtime itself.
- **runtime**: load code, start a program, call a function. Errors are
  Kiln's own type; a trap is reported by kind.
- **platform** (core only): defines the C functions Wasmtime expects and
  forwards the ones that need memory to a small `Platform` trait the core
  implements.

Rejected: letting the core define Wasmtime's C functions directly. It
would be less code, but it would spread Wasmtime's interface (which
changes between versions) into the core.

## Programs' address space

Programs' code and memory live in their own 16 TiB part of the address
space. A range allocator hands out address ranges; pages are backed with
zeroed frames when the runtime makes them accessible, 4 KiB at a time.

Not done yet: 2 MiB pages for program memory; committing memory lazily on
first touch; freeing page tables that have become empty.

One deliberate gap: taking access away from memory while keeping its
contents is refused with an error. The runtime only does that for features
Kiln has switched off, and an error is safer than silently losing data.

## Trap routing

The exception handler offers four exceptions to the runtime before treating
them as a crash: divide error, invalid instruction, general protection and
page fault. If the runtime does not claim the fault, the normal crash
report follows. Faults are never offered while a crash is being reported.

## Programs arrive as boot modules

`cargo xtask build` precompiles everything in `apps/` and puts the results
in `/apps` on the disk image. The boot loader loads them into memory with
the core. The core trusts them because Kiln's own build produced them;
Wasmtime cannot verify native code.

Rejected for now: reading programs from disk in the core (needs a disk
driver, which is a later phase).

## The first program is hand-written text

`apps/first.wat` is WebAssembly text, not a compiled Rust component. It is
a plain module, not a component. That keeps the riskiest milestone about
one question: can precompiled code run in supervisor mode? Components and
the `wasm32-wasip3` target come afterwards.

## Instruction-count gate

`cargo xtask bench` boots the benchmarks twice: once with KVM for timings
(reported only), and once under QEMU's own emulator with `-icount shift=0`.
In that mode the virtual CPU's time-stamp counter advances by exactly one
per instruction, so the core can count instructions with the same code it
uses to measure time. A loop of exactly 2000 instructions measures as 2007
(the extra seven read the counter), and the counts are identical from run
to run and machine to machine. CI fails if a gated count goes over its
budget.

Rejected: hardware performance counters (not available in GitHub's virtual
machines); a QEMU plugin (not shipped with every QEMU package).

## Per-thread storage and locks

Wasmtime's two "thread-local" slots are global for now, since one program
runs at a time on one CPU. Its locks are spin locks. Both change in
Milestone 3.
