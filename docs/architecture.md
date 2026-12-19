# Kiln architecture

Kiln is an original operating system that compiles every program itself.

## The idea

- Programs are WebAssembly components.
- Kiln validates each program and compiles it ahead of time to native code. The
  safety checks (memory bounds, stack limits, yield points) are built into the
  compiled code.
- Everything runs in one address space in supervisor mode: apps, services and
  drivers alike. Isolation comes from the compiler, not from the CPU's
  user/kernel split.
- A request to the system is a function call, not a system call.
- A small trusted core is written in Rust. Everything else is a component.

## Decisions already made

These are fixed. Changing any of them needs the project owner's agreement.

| Area | Decision |
| --- | --- |
| Core language | Rust, `no_std`, stable toolchain, version pinned in `rust-toolchain.toml`. Nightly only with the owner's agreement. |
| Core target | `x86_64-unknown-none`. This target generates no floating-point code, but compiled WebAssembly uses floating point, so the core enables and preserves floating-point state for program code. |
| Program format | WebAssembly components. Component target: `wasm32-wasip3`. |
| Runtime library | Wasmtime's `no_std` build, one exact pinned version, reached only through the `rt` module so it can be replaced later. It contains no compiler; modules are precompiled on the build machine. |
| Compiler | Cranelift, ahead of time, run by the host tool `kiln-build`. |
| Boot | UEFI through the Limine boot loader and the Limine boot protocol. |
| First hardware | QEMU, x86-64, UEFI firmware (OVMF), virtio devices, KVM on. |
| Scheduling | One cooperative scheduler per CPU core. Interrupts never switch tasks. A timer only advances a counter; compiler-inserted checks (Wasmtime's epoch interruption) make a program yield. |
| Memory | One 64-bit address space, 2 MiB pages where possible, per-core memory pools, no swap. Page-table code is built to hold several address spaces later. |
| Trusted core budget | Under 25,000 lines of Rust, counted by CI. |
| Non-goals | POSIX, running Linux binaries, a global file system, 32-bit CPUs. |

## Performance targets

Design targets, not yet proven. A target is reported as "on track" or "off
track" until it has been measured on bare metal.

| Operation | Target |
| --- | --- |
| Import call into the core | under 5 ns |
| Task switch | under 20 ns |
| Task creation | under 200 ns |
| Posting a message to another core | under 30 ns |

## Repository layout

One Cargo workspace.

| Path | Contents |
| --- | --- |
| `core/` | Trusted core: memory, scheduler, loader, interrupts |
| `core/arch/x86_64/` | Everything CPU-specific, behind one thin interface |
| `rt/` | The only code that touches Wasmtime |
| `wit/` | Interface definitions |
| `components/` | System components (empty for now) |
| `apps/` | Demo and test programs |
| `tools/xtask/` | Build, run, test and bench commands |
| `tools/kiln-build/` | Host tool: precompiles modules, assembles the disk image |
| `bench/` | Benchmark programs and a budgets file |
| `tests/` | Tests that boot Kiln in QEMU |
| `docs/` | Architecture, plan, status, decision records |

## How the pieces fit

1. **Build time, on the host.** `kiln-build` takes a WebAssembly program,
   compiles it with Cranelift for `x86_64-unknown-none`, and puts the
   precompiled code into the disk image next to the core and Limine.
2. **Boot.** OVMF starts Limine. Limine loads the core in the higher half of
   the address space and hands over the memory map and the list of CPU cores.
3. **Core start-up.** The core sets up the CPU (including floating point),
   exception handlers, the physical memory allocator, its own page tables, a
   heap and a calibrated clock. It then starts the other CPU cores.
4. **Loading a program.** The core hands precompiled code to `rt`. `rt` asks
   the core for executable memory and for memory the program can use, through
   the platform interface Wasmtime defines for custom systems.
5. **Running.** The program is a task on one core's scheduler. Its calls into
   the system are direct function calls. A timer interrupt advances a counter.
   The compiled program checks that counter at loop heads and function entries
   and yields when its time is up.
6. **Faults.** A page fault or illegal instruction inside program code is
   routed to `rt`, which ends that program. The core keeps running. A fault in
   the core itself prints a crash report.

## What Phase A built

The decision records in `docs/decisions/` say how each part works and what
was rejected. In brief: programs are precompiled by `kiln-build` and
delivered with the core by the boot loader; each runs as a task on its own
guarded stack on one core; cores exchange messages over lock-free queues.
`docs/status.md` has the measurements against the performance targets.

## Trust boundary

The trusted core is `core/` and `rt/` plus the pinned Wasmtime runtime. The
host tool `kiln-build` is also trusted, because Wasmtime does not fully check
precompiled code when loading it. Safety depends on the code having been
produced by our own compiler step.

## Findings from upstream documentation

See [notes/upstream-2026-12.md](notes/upstream-2026-12.md) for what the
Wasmtime, Limine and Rust documentation said on 2026-12-19, including the
points that conflict with the decisions above.
