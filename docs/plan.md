# Kiln plan

Kiln is a hobby project with no deadline. This file covers Phase A,
"Foundations": milestones 0 to 3. Work goes in order, and stops after each
milestone for the project owner's review.

Every "Done when" item must be an automated test in the repository.

## Milestone 0: Workshop

Build:

- the Cargo workspace
- pinned tool versions
- `cargo xtask build | run | test | bench`
- a QEMU launcher that reports pass or fail through an exit code (the
  isa-debug-exit device)
- a GitHub Actions workflow that builds the image and boots it in QEMU with KVM
- a benchmark harness with a budgets file
- a script that counts trusted-core lines and fails above 25,000

Done when:

- a fresh clone plus one command produces a disk image that boots in QEMU,
  prints one line on the serial port and exits cleanly
- the GitHub checks do the same on every push

## Milestone 1: Boot and core skeleton

Build:

- boot through Limine on UEFI
- serial logging
- CPU setup and a handler for every processor exception that prints a readable
  crash report
- a physical memory allocator fed by the firmware memory map
- page tables owned by the core
- a heap
- a calibrated clock
- a test runner that works inside QEMU

Done when:

- the core's own tests pass inside QEMU
- a deliberate bad memory access prints a diagnosis instead of resetting the
  machine
- the time from firmware hand-off to the core's main function is measured and
  recorded

## Milestone 2: First WebAssembly in supervisor mode

This is the riskiest step in the whole project. The design depends on it.

Build:

- the `rt` module implementing the platform interface Wasmtime asks a custom
  system to provide (virtual memory, and delivery of traps)
- page faults and illegal instructions inside program code routed back to the
  runtime instead of crashing the core
- loading of precompiled native code into executable memory
- `kiln-build` precompiling a first module
- one import that writes a line to the console

Done when:

- a precompiled module prints through its import
- an out-of-bounds memory access, a division by zero and a stack overflow each
  end the program and leave the core running
- the cost of one import call is measured against the 5 ns target
- a short host-side experiment confirms whether Cranelift itself builds as a
  WebAssembly program, with the result recorded in `docs/`

Fallback: if native compiled code cannot be made to work in supervisor mode
after a serious attempt, do not hack around it. Get the same module running on
Pulley, Wasmtime's portable interpreter, write up exactly what blocked the
native path, and stop for the owner to decide.

## Milestone 3: Tasks and cores

Build:

- task switching and one scheduler per core
- start-up of every CPU core, each with its own memory pools
- the timer-advances-a-counter design, with epoch checks making programs yield
- lock-free single-producer queues between cores, and a wake-up interrupt for
  sleeping cores
- floating-point state handled correctly across task switches

Done when:

- two programs stuck in endless loops share one core fairly
- messages bounce between all cores for an hour with none lost
- task switch, task creation and message posting are measured against 20 ns,
  200 ns and 30 ns

## End of each milestone

Stop and report: what was built, the test output, the benchmark numbers, the
core line count, anything surprising, and a recommendation for what comes
next. Wait for the owner's go-ahead before starting the next milestone.
