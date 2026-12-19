# Kiln status

Last updated: 2026-12-19

## Where we are

**Phase A, Milestone 0 complete. Waiting for the owner's review before
Milestone 1.**

| Step | State |
| --- | --- |
| Before any code: tools, repository, documents, upstream reading | Done |
| Milestone 0: Workshop | Done, awaiting review |
| Milestone 1: Boot and core skeleton | Not started |
| Milestone 2: First WebAssembly in supervisor mode | Not started |
| Milestone 3: Tasks and cores | Not started |

## Milestone 0 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| A fresh clone plus one command produces a disk image that boots in QEMU, prints one line on the serial port and exits cleanly | `tests/boot.rs`, test `boots_prints_one_line_and_exits_cleanly`, run by `cargo xtask test`. Also checked once by hand from a fresh clone with `cargo xtask run` | Passes |
| The GitHub checks do the same on every push | `.github/workflows/ci.yml` | Passes (first run: 2026-12-19, with KVM) |

Extra check added: `a_panicking_core_is_reported_as_a_failure`, which proves
the launcher can tell a failing core from a passing one.

## What exists

- A Cargo workspace pinned to Rust 1.100.1 and Limine 12.12.0.
- A core that boots through Limine on UEFI, sets up the serial port, prints
  one line and stops QEMU with a pass or fail code. Nothing else yet: no
  exception handlers, no memory management.
- `cargo xtask build | run | test | bench | loc`.
- 21 tests: 19 on the host, 2 that boot QEMU.
- A CI workflow that checks formatting and lints, builds the image, boots
  it with KVM, runs all tests, checks the line budget and runs the
  benchmarks.

## Measurements

Taken on the owner's machine, QEMU 11.1.4 with KVM, 2026-12-19. These are
not verdicts on any design target; no design target has been measured yet.

| What | Value |
| --- | --- |
| `cargo xtask run`, start of QEMU to clean exit | 0.8 s |
| `empty_loop_1000` (harness self-check) | 1665 TSC ticks |
| Trusted core size | 327 of 25,000 lines |

## Open questions and risks

- WASIp3 components need Wasmtime's `component-model-async` feature, which
  is not on Wasmtime's list of features supported without `std`. To be
  tested early in Milestone 2. Does not block Phase A.
- Wasmtime treats `x86_64-unknown-none` as its lowest support tier.
- Benchmarks are not yet gated on instruction counts; see decision 0002.
- `xorriso` is installed but not used; see decision 0001.
- `cargo xtask run` passes the firmware's screen-clearing codes straight to
  the terminal, so it wipes the screen before the core's output. Cosmetic.

## Tools on the owner's machine

rustup 1.29.3 with Rust 1.100.1, git 2.56.1, gh 2.106.1, QEMU 11.1.4, OVMF
(edk2-ovmf 202611), mtools 4.0.50, KVM. Also installed but not needed so
far: the `limine` package 12.11.3 and `libisoburn` (xorriso).
