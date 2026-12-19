# Kiln status

Last updated: 2026-12-19

## Where we are

**Phase A, Milestone 1 complete. Waiting for the owner's review before
Milestone 2.** Milestone 0 was accepted on 2026-12-19.

| Step | State |
| --- | --- |
| Before any code: tools, repository, documents, upstream reading | Done |
| Milestone 0: Workshop | Done, accepted |
| Milestone 1: Boot and core skeleton | Done, awaiting review |
| Milestone 2: First WebAssembly in supervisor mode | Not started |
| Milestone 3: Tasks and cores | Not started |

## Carried forward

Things promised for a later milestone, kept here so they are not forgotten.

**Milestone 2**

- Gate benchmarks on instruction counts. This must land together with the
  first real benchmark (the import-call cost). Owner's instruction,
  2026-12-19.
- Test early whether Wasmtime's `component-model-async` feature builds
  without `std` (needed for WASIp3 components).

**Milestone 3**

- Give the core and each task a stack with a guard page. Today the core
  runs on the boot loader's stack, which has none.
- Replace the placeholder heap with per-core pools.
- Tell other CPUs to drop stale cached page mappings after an unmap.
- Save and restore floating-point state per task (and decide on AVX).

## Milestone 1 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| The core's own tests pass inside QEMU | `tests/boot.rs`, test `in_core_tests_pass`: boots with `mode=test`, which runs all 19 in-core tests | Passes |
| A deliberate bad memory access prints a diagnosis instead of resetting the machine | `tests/boot.rs`, test `a_bad_memory_access_prints_a_diagnosis` (and `a_write_to_read_only_memory_prints_a_diagnosis`) | Passes |
| The time from firmware hand-off to the core's main function is measured and recorded | `tests/boot.rs`, test `boot_time_is_measured`; reported by `cargo xtask bench`; recorded below | Passes |

Also checked: `the_calibrated_clock_keeps_real_time` times a one-second
wait inside the core from outside the virtual machine.

## Milestone 0 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| A fresh clone plus one command produces a disk image that boots in QEMU, prints one line on the serial port and exits cleanly | `tests/boot.rs`, test `boots_prints_one_line_and_exits_cleanly` | Passes |
| The GitHub checks do the same on every push | `.github/workflows/ci.yml` | Passes |

## What exists

- A Cargo workspace pinned to Rust 1.100.1 and Limine 12.12.0, dual
  licensed MIT / Apache-2.0.
- A core that boots through Limine on UEFI and then:
  - loads its own CPU tables and handles every processor exception with a
    plain-language crash report;
  - switches on floating point (x87 and SSE);
  - manages physical memory with a buddy allocator fed by the firmware
    memory map;
  - runs on page tables it built itself, with code, constants and data
    mapped with least access, and physical memory mapped with 2 MiB pages;
  - has a heap, so `Box`, `Vec` and `String` work;
  - has a clock calibrated against the PC timer chip;
  - can run its own tests (`mode=test`) and benchmarks (`mode=bench`).
- `cargo xtask build | run | test | bench | loc`.
- 83 tests: 57 on the host, 7 that boot QEMU, 19 inside the booted core.
- CI that checks formatting and lints, builds, boots with KVM, runs all
  tests, checks the line budget and runs the benchmarks.

## Measurements

Taken on the owner's machine, QEMU 11.1.4 with KVM, 2026-12-19. The machine
was busy with other work at the time (load average about 28), so treat
these as rough. None is a verdict on a design target; no design target has
been measured yet.

| What | Value |
| --- | --- |
| Firmware hand-off to the core's main function | 50 ms (boot loader 34 ms + core 16 ms) |
| Of the core's 16 ms: clock calibration | about 15 ms |
| Machine reset until the firmware starts the boot loader | 865 ms |
| A one-second wait in the core, timed from outside | 1.001 s |
| `empty_loop_1000` (harness self-check) | 888 TSC ticks |
| Trusted core size | 3,103 of 25,000 lines (about half is tests) |

The boot loader's share varied between 34 ms and 365 ms from run to run
with the machine under load; the core's share stayed between 16 and 18 ms.

## Open questions and risks

- WASIp3 components need Wasmtime's `component-model-async` feature, which
  is not on Wasmtime's list of features supported without `std`. To be
  tested early in Milestone 2. Does not block Phase A.
- Wasmtime treats `x86_64-unknown-none` as its lowest support tier.
- The core's stack has no guard page; a stack overflow in the core would
  corrupt memory silently. See "Carried forward".
- The double-fault path (emergency stack) is set up but has no test,
  because the only honest way to trigger it is a stack overflow, which
  needs the guard page.
- The heap is a simple placeholder: slow with many free blocks, and no
  single allocation above 16 MiB.
- `xorriso` is installed but not used; see decision 0001.
- `cargo xtask run` passes the firmware's screen-clearing codes straight to
  the terminal. Cosmetic.

## Tools on the owner's machine

rustup 1.29.3 with Rust 1.100.1, git 2.56.1, gh 2.106.1, QEMU 11.1.4, OVMF
(edk2-ovmf 202611), mtools 4.0.50, KVM. Also installed but not needed so
far: the `limine` package 12.11.3 and `libisoburn` (xorriso).
