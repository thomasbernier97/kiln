# Kiln status

Last updated: 2026-12-19

## Where we are

**Phase A, before Milestone 0.** The "First, before any code" list is done
except for two missing tools. No code has been written yet.

| Step | State |
| --- | --- |
| Check installed tools | Done. `limine` and `xorriso` are missing |
| GitHub repository | Done. Public, at https://github.com/thomasbernier97/kiln |
| Architecture, plan, rules, status documents | Done |
| Read upstream documentation | Done. See `docs/notes/upstream-2026-12.md` |
| Milestone 0: Workshop | Not started. Waiting for the owner |
| Milestone 1: Boot and core skeleton | Not started |
| Milestone 2: First WebAssembly in supervisor mode | Not started |
| Milestone 3: Tasks and cores | Not started |

## Waiting on the owner

1. Install the two missing tools:
   `sudo pacman -S --needed limine libisoburn`
2. Go-ahead to start Milestone 0.

## Tools on this machine

| Tool | State |
| --- | --- |
| rustup 1.29.3, Rust 1.100.1 | Installed |
| git 2.56.1, gh 2.106.1 (logged in) | Installed |
| qemu-system-x86_64 11.1.4 | Installed |
| OVMF firmware (edk2-ovmf 202611) | Installed |
| mtools 4.0.50 | Installed |
| KVM (`/dev/kvm`) | Available |
| limine | Missing |
| xorriso (package `libisoburn`) | Missing |

## Open questions and risks

- WASIp3 components need Wasmtime's `component-model-async` feature, which is
  not on Wasmtime's list of features supported without `std`. Not yet tested.
  Does not block Phase A.
- Wasmtime treats `x86_64-unknown-none` as its lowest support tier.
- Nothing has been built yet, so "Wasmtime 51.0.2 builds on stable Rust for
  our target" is still an expectation, not a result.

## Measurements

None yet.
