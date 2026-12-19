# 0002: Workshop conventions

Date: 2026-12-19. Milestone 0.

## How a run reports pass or fail

The core writes to QEMU's `isa-debug-exit` device at I/O port `0xf4`: `0x10`
for pass, `0x11` for fail. QEMU then exits with `(value << 1) | 1`, so 33
means pass and 35 means fail. Any other ending (a reset, a hang cut off by
the 60 second limit, QEMU's own exit code 0) is reported as unexpected and
treated as a failure. Zero is never "pass", so a core that stops for the
wrong reason cannot look like a success.

## How the core is told what to do

Through its command line in `limine.conf`: `mode=run`, `mode=test` or
`mode=bench`. One core binary serves all three; only the image differs.
Rejected: separate core builds per mode, which would mean the tested binary
is not the binary that runs.

## Host tools use no outside libraries

`xtask` and `kiln-build` use only Rust's standard library and call `curl`,
`tar`, `sha256sum` and `mtools`. The budgets file is a small subset of TOML
parsed by hand. This keeps a fresh clone fast to build. It will change in
Milestone 2, when `kiln-build` needs Wasmtime's compiler.

## What counts as a trusted-core line (replaced by decision 0004)

`cargo xtask loc` counts lines in `.rs` files under `core/` and `rt/` that
are not blank and not only a `//` comment. Tests inside those folders count.
Wasmtime itself is trusted but is not counted, since the budget is for code
Kiln owns. Rejected: counting every line, which would punish the safety
comments the working rules require.

## Benchmarks

The core prints `bench: <name> <value> <unit>` lines. `cargo xtask bench`
compares them with `bench/budgets.toml`. Every result must have a budget and
every budget a result. A budget is either gated (going over fails) or
reported only. Timings in ticks or nanoseconds are reported only, because
they are noise on shared CI machines.

Not done yet: gating on instruction counts. That needs a way to count
instructions inside the virtual machine, and there is nothing worth gating
until Milestone 2. It will be decided there.

## KVM is required

The launcher refuses to run without KVM unless `KILN_ALLOW_TCG=1` is set, so
a machine that silently fell back to slow emulation cannot produce
misleading timings.
