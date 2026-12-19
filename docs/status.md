# Kiln status

Last updated: 2026-12-19

## Where we are

**Phase A, Milestone 2 complete. Waiting for the owner's review before
Milestone 3.**

Native compiled WebAssembly runs in supervisor mode inside the core. The
Pulley fallback was not needed.

| Step | State |
| --- | --- |
| Before any code: tools, repository, documents, upstream reading | Done |
| Milestone 0: Workshop | Done, accepted |
| Milestone 1: Boot and core skeleton | Done, accepted |
| Milestone 2: First WebAssembly in supervisor mode | Done, awaiting review |
| Milestone 3: Tasks and cores | Not started |

## Carried forward

Things promised for a later milestone, kept here so they are not forgotten.

**Milestone 3**

- Give each task its own stack with a guard zone. (The core's own stack
  got one early, before Milestone 2.)
- Replace the placeholder heap with per-core pools.
- Tell other CPUs to drop stale cached page mappings after an unmap.
- Save and restore floating-point state per task, and decide on AVX. Until
  then AVX and FMA are reported to the runtime as missing.
- Make Wasmtime's two per-thread slots per task. They are global now.
- Restore the interrupt flag correctly when a trap is taken while
  interrupts are enabled. Today interrupts are always off.

**After Phase A**

- Link and run something that uses `component-model-async` (so far it only
  compiles).
- Use 2 MiB pages for program memory, and free empty page tables.
- Build the compiler with only the x86-64 backend (see the Cranelift note).

## Milestone 2 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| A precompiled module prints through its import | `tests/boot.rs`: `first_program_prints_through_its_import`; in-core: `precompiled_module_prints_through_its_import` | Passes |
| An out-of-bounds memory access, a division by zero and a stack overflow each end the program and leave the core running | `tests/boot.rs`: `misbehaving_programs_are_stopped_and_the_core_keeps_running`, which checks the three in-core tests by name. Each in-core test calls the program again after the trap | Passes |
| The cost of one import call is measured against the 5 ns target | `cargo xtask bench` reports `import_call`; ten runs recorded below | Measured: on track |
| A host-side experiment confirms whether Cranelift builds as a WebAssembly program, recorded in `docs/` | `experiments/cranelift-as-wasm/`, result in `docs/notes/cranelift-as-wasm.md`. Not part of CI | Done: yes, it builds and runs |

Also delivered in this milestone, at the owner's request:

| Item | Check | Result |
| --- | --- | --- |
| Instruction-count gate with the first real benchmark | `cargo xtask bench` (gated budgets in `bench/budgets.toml`); `tests/boot.rs`: `instruction_counting_mode_counts_instructions` | Passes |
| Core stack with a guard zone, and a double-fault test using a real stack overflow | `tests/boot.rs`: `a_stack_overflow_in_the_core_prints_a_diagnosis` | Passes |
| Line budget counts non-test code only | `cargo xtask loc`; decision 0004 | Done |
| Wasmtime 51.0.2 builds for the core's target on stable Rust | The core's build itself | Yes, unpatched |
| Does `component-model-async` build without the standard library? | `cargo check`, recorded in `docs/notes/wasmtime-51-in-the-core.md` | It compiles; not yet run |

## Milestone 1 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| The core's own tests pass inside QEMU | `tests/boot.rs`: `in_core_tests_pass` (32 in-core tests) | Passes |
| A deliberate bad memory access prints a diagnosis instead of resetting the machine | `tests/boot.rs`: `a_bad_memory_access_prints_a_diagnosis` | Passes |
| The time from firmware hand-off to the core's main function is measured and recorded | `tests/boot.rs`: `boot_time_is_measured`; recorded below | Passes |

## Milestone 0 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| A fresh clone plus one command produces a disk image that boots in QEMU, prints one line on the serial port and exits cleanly | `tests/boot.rs`: `boots_prints_one_line_and_exits_cleanly` | Passes |
| The GitHub checks do the same on every push | `.github/workflows/ci.yml` | Passes |

## What exists

- A Cargo workspace pinned to Rust 1.100.1, Wasmtime 51.0.2 and Limine
  12.12.0, dual licensed MIT / Apache-2.0.
- A core that boots through Limine on UEFI and then:
  - handles every processor exception with a plain-language crash report;
  - runs on its own stack with a guard zone, so a stack overflow is caught;
  - manages physical memory, its own page tables, a heap and a calibrated
    clock;
  - **loads precompiled WebAssembly programs and runs them in supervisor
    mode**, giving them memory and one way to call back (print a line);
  - ends a program that misbehaves and carries on.
- `kiln-rt`: the one crate that touches Wasmtime.
- `kiln-build`: precompiles programs and assembles the disk image.
- `cargo xtask build | run | test | bench | loc`.
- 115 tests: 72 on the host, 11 that boot QEMU, 32 inside the booted core.
- CI that checks formatting and lints, builds, boots with KVM, runs all
  tests, checks the line budget and runs the benchmarks, including the
  gated instruction counts.

## Measurements

### Instruction counts (exact, gated in CI)

Measured under QEMU's emulator in instruction-counting mode. Identical on
every run.

| What | Value |
| --- | --- |
| One call from a program into the core and back | 32 instructions (32,015 per 1000) |
| 1000 turns of an empty loop in a program, including one entry and exit | 3,261 instructions |
| Counting self-check: a loop of exactly 2000 instructions | 2,007 |

### Timings

Taken on the owner's machine, QEMU 11.1.4 with KVM, 2026-12-19.

| What | Value |
| --- | --- |
| Import call (design target: under 5 ns) | 2.35 to 3.02 ns over ten runs, median 2.39 ns. **On track.** See below |
| Firmware hand-off to the core's main function | 50 to 215 ms depending on machine load; the core's share is steady at 16 to 17 ms |
| A one-second wait in the core, timed from outside | 1.001 s |
| Trusted core size | 2,973 of 25,000 lines of non-test code, plus 1,401 lines of tests |

#### Import call: the ten runs

Machine quiet (load average 0.75 at the start), AMD Ryzen 9 5900X,
"performance" frequency setting, QEMU with KVM. Each run is the shortest of
nine rounds of one million calls, minus the same loop without the call.

| Run | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| ns per call | 2.38 | 3.02 | 2.35 | 2.39 | 2.35 | 2.38 | 3.02 | 3.02 | 2.39 | 2.39 |

Lowest 2.35 ns, median 2.39 ns, highest 3.02 ns. The instruction count was
32 per call in every run.

The results fall into two groups: seven runs at 2.35 to 2.39 ns and three
at 3.02 ns, with nothing in between. The instruction count is the same in
both, so the difference is in how fast the CPU runs the same instructions,
not in what Kiln does. The cause has not been investigated; likely
candidates are which CPU core QEMU happened to run on and where the
program's code landed in memory.

Verdict against the 5 ns design target: **on track**. Every run is under
the target, the slowest by about 40%. This is inside a virtual machine;
"met" waits for bare metal.

GitHub's machines gave 3.4 ns in the one run looked at.

## Open questions and risks

- **One unexplained intermittent failure.** The first time the full QEMU
  test set ran with the new instruction-counting test, that test timed out
  after 180 s. It passes in about 6 s on its own, and eight further full
  runs passed. Cause not found. If it recurs, the test prints the serial
  output so the stuck point will be visible.
- Wasmtime treats `x86_64-unknown-none` as its lowest support tier.
- `component-model-async` compiles without the standard library but has
  not been run. WASIp3 depends on it.
- The first program is a hand-written plain module, not a component built
  for `wasm32-wasip3`.
- Programs share the core's stack and Wasmtime's per-thread slots are
  global; both are fine for one program on one CPU and must change in
  Milestone 3.
- The heap is a simple placeholder: slow with many free blocks, and no
  single allocation above 16 MiB.
- The first build now takes a few minutes, because the host tools include
  Wasmtime's compiler.
- `xorriso` is installed but not used; see decision 0001.
- `cargo xtask run` passes the firmware's screen-clearing codes straight to
  the terminal. Cosmetic.

## Tools on the owner's machine

rustup 1.29.3 with Rust 1.100.1, git 2.56.1, gh 2.106.1, QEMU 11.1.4, OVMF
(edk2-ovmf 202611), mtools 4.0.50, KVM. Also installed but not needed so
far: the `limine` package 12.11.3 and `libisoburn` (xorriso).
