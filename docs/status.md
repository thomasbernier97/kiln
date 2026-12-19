# Kiln status

Last updated: 2026-12-19

## Where we are

**Phase A, Milestone 3 complete. Waiting for the owner's review.** This is
the last milestone of Phase A, "Foundations".

| Step | State |
| --- | --- |
| Before any code: tools, repository, documents, upstream reading | Done |
| Milestone 0: Workshop | Done, accepted |
| Milestone 1: Boot and core skeleton | Done, accepted |
| Milestone 2: First WebAssembly in supervisor mode | Done, accepted |
| Milestone 3: Tasks and cores | Done, awaiting review |

## Design targets: where they stand

All measured inside a virtual machine (QEMU with KVM) on the owner's
machine. "On track" and "off track" are the only verdicts until bare metal.

| Operation | Target | Measured (lowest / median / highest of ten runs) | Instructions | Verdict |
| --- | --- | --- | --- | --- |
| Import call into the core | under 5 ns | 2.13 / 2.18 / 2.36 ns | 31 | On track |
| Task switch | under 20 ns | 17.34 / 17.52 / 19.13 ns | 122 | On track, with little room |
| Task creation (reusing a stack) | under 200 ns | 12.51 / 12.67 / 13.26 ns | 137 | On track |
| Posting a message to a busy core | under 30 ns | 3.98 / 6.81 / 7.35 ns | 33 | On track |
| Posting a message to a core that is emptying its inbox continuously | under 30 ns | 59.36 / 61.43 / 62.56 ns | 33 | **Off track** |

See "Measurements" for the conditions and the caveats.

## Carried forward

Nothing is scheduled; Phase A ends here. These are the known gaps a next
phase starts from.

- Task switch is only about 12% under its target. Most of its 122
  instructions are the scheduler's bookkeeping, not the switch itself.
- Posting to a core that is draining its inbox at the same moment costs
  about twice the target, because the two cores contend for the same
  memory. A smarter receiver (taking messages in batches) would help.
- Task creation is measured with a reused stack. Creating a task when no
  spare stack exists maps 1 MiB of memory and has not been measured.
- A message to a busy core waits up to 1 ms (one timer tick).
- Every release of program memory interrupts every core. To be made
  selective.
- AVX is off: programs cannot use AVX or FMA instructions.
- Link and run something that uses `component-model-async`. So far it only
  compiles. WASIp3 depends on it.
- The first program is a hand-written plain module, not a component built
  for `wasm32-wasip3`.
- 2 MiB pages for program memory; freeing empty page tables; returning
  pool memory to the shared heap.
- Tasks cannot move between cores, and nothing balances load.
- Build the compiler with only the x86-64 backend (see the Cranelift note).

## Milestone 3 "Done when" items

| Item | Automated check | Result |
| --- | --- | --- |
| Two programs stuck in endless loops share one core fairly | In-core: `two_endless_programs_share_one_core_fairly`; checked by name from `tests/boot.rs`: `tasks_share_a_core_fairly_and_keep_their_floating_point_state` | Passes: 202 ms and 202 ms of a shared 400 ms |
| Messages bounce between all cores for an hour with none lost | `cargo xtask soak` (by hand, one hour). Short version in the normal checks: `tests/boot.rs`: `messages_bounce_between_all_cores_with_none_lost` (one minute) | Passes: see below |
| Task switch, task creation and message posting are measured against 20 ns, 200 ns and 30 ns | `cargo xtask bench`: `task_switch`, `task_create`, `message_post`, `message_post_contended`, and gated instruction counts for the first three | Measured: see the table above |

Also required for this milestone by the owner:

| Item | Check | Result |
| --- | --- | --- |
| Programs get their own stacks with guard zones | In-core: `each_task_has_its_own_guarded_stack`; programs run as tasks | Passes |
| Wasmtime's per-thread values become per-core | Kept per core and swapped on every task switch, so each task has its own. In-core: the fairness and floating-point tests both yield in the middle of a program call | Passes |
| Every core gets its own guarded core stack | `core/src/smp.rs`; in-core: `every_core_the_machine_has_is_running` | Passes on 4 cores |
| Two tasks do floating-point work, are switched between repeatedly, and both get correct results | In-core: `floating_point_work_survives_task_switches` (about 140 switches) and `floating_point_control_settings_are_per_task` | Passes |
| The hour-long test is a separate command, with a short version in the normal checks | `cargo xtask soak`; one-minute test in `tests/boot.rs` | Done |
| Instruction counts gated in CI | `bench/budgets.toml` | Done |

### The hour-long run

Run once, by hand, on commit `35a0e09`, 2026-12-19 14:11 to 15:11 UTC,
4 cores, QEMU with KVM. The machine was not quiet (load average 44 at the
end).

| What | Value |
| --- | --- |
| Messages delivered | 3,024,005,907 |
| Lost | 0 |
| Out of order | 0 |
| Sender/receiver pairs whose counts disagree | 0 |
| Messages received by each core | 755,983,675 / 755,973,394 / 756,035,032 / 756,013,806 |
| Wake-up interrupts sent to sleeping cores | 2,604,093,524 (86% of messages) |
| Average rate | about 840,000 a second |

## Earlier milestones' "Done when" items

All still pass. Milestone 2: `first_program_prints_through_its_import`,
`misbehaving_programs_are_stopped_and_the_core_keeps_running`, the import
call benchmark, and the Cranelift experiment in
`docs/notes/cranelift-as-wasm.md`. Milestone 1: `in_core_tests_pass`,
`a_bad_memory_access_prints_a_diagnosis`, `boot_time_is_measured`.
Milestone 0: `boots_prints_one_line_and_exits_cleanly` and the GitHub
workflow.

## What exists

- A Cargo workspace pinned to Rust 1.100.1, Wasmtime 51.0.2 and Limine
  12.12.0, dual licensed MIT / Apache-2.0.
- A core that boots through Limine on UEFI and then:
  - handles every processor exception with a plain-language crash report;
  - manages physical memory, its own page tables, a heap and a calibrated
    clock, with per-core pools for frames and small heap blocks;
  - starts every CPU core, each with its own guarded stack and scheduler;
  - runs tasks cooperatively: interrupts only count ticks;
  - loads precompiled WebAssembly programs and runs them in supervisor
    mode as tasks, each on its own guarded stack;
  - makes programs share a core fairly through compiler-inserted checks;
  - ends a program that misbehaves and carries on;
  - passes messages between cores over lock-free queues and wakes
    sleeping cores with an interrupt.
- `kiln-rt`: the one crate that touches Wasmtime.
- `kiln-build`: precompiles programs and assembles the disk image.
- `cargo xtask build | run | test | bench | loc | soak`.
- 147 tests: 84 on the host, 13 that boot QEMU, 50 inside the booted core.
- CI that checks formatting and lints, builds, boots with KVM, runs all
  tests, checks the line budget and runs the benchmarks, including the
  gated instruction counts.

## Measurements

### Instruction counts (exact, gated in CI)

Measured under QEMU's emulator in instruction-counting mode, on one core.
Identical on every run and every machine.

| What | Value |
| --- | --- |
| One call from a program into the core and back | 31 instructions |
| One task switch, including the scheduler's work | about 122 instructions |
| Creating one task, reusing a stack | about 137 instructions |
| Posting one message | 33 instructions |
| 1000 turns of an empty loop in a program | 10,320 instructions (was 3,261 before time slices: the tick check costs 7 instructions a turn) |
| Counting self-check: a loop of exactly 2000 instructions | 2,007 |

### Timings: the ten runs

2026-12-19, 15:24 to 15:25 UTC, commit `0734c02`. AMD Ryzen 9 5900X,
"performance" frequency setting, QEMU 11.1.4 with KVM, 4 virtual cores,
QEMU pinned to host CPUs 0 to 3 (`KILN_QEMU_CPUS=0-3`). Taken ten minutes
after the hour-long test ended. The machine was about 90% idle, not fully
quiet: load average 3.7 before and 4.9 after.

Nanoseconds per operation. Each run is the shortest of several rounds.

| Run | Task switch | Task creation | Message post | Message post, contended | Import call |
| --- | --- | --- | --- | --- | --- |
| 1 | 17.66 | 12.76 | 7.09 | 60.93 | 2.21 |
| 2 | 17.53 | 12.61 | 6.66 | 61.30 | 2.18 |
| 3 | 17.48 | 12.61 | 6.88 | 61.88 | 2.17 |
| 4 | 17.34 | 12.51 | 6.74 | 62.40 | 2.13 |
| 5 | 17.48 | 12.63 | 6.97 | 61.49 | 2.19 |
| 6 | 17.50 | 12.64 | 6.71 | 62.20 | 2.16 |
| 7 | 17.52 | 12.75 | 6.07 | 59.36 | 2.18 |
| 8 | 19.13 | 13.26 | 3.98 | 62.56 | 2.36 |
| 9 | 17.66 | 12.81 | 7.35 | 60.81 | 2.22 |
| 10 | 17.64 | 12.71 | 6.92 | 61.36 | 2.20 |
| **Lowest** | 17.34 | 12.51 | 3.98 | 59.36 | 2.13 |
| **Median** | 17.52 | 12.67 | 6.81 | 61.43 | 2.18 |
| **Highest** | 19.13 | 13.26 | 7.35 | 62.56 | 2.36 |

What each one measures, and what it leaves out:

- **Task switch**: two tasks on one core handing the CPU back and forth;
  the time for one hand-over, including the scheduler's bookkeeping. Both
  tasks have the same floating-point settings, so those are not reloaded.
- **Task creation**: making a task that is ready to run. Its stack is one
  left by an earlier task. Running the task is not included, and neither
  is the case where a new stack has to be mapped.
- **Message post**: posting to another core that is awake and busy with a
  task. A busy core reads its inbox once per timer tick, so the sender is
  not competing with the receiver. Waking a sleeping core is not included.
- **Message post, contended**: the same, but the receiver empties its
  inbox continuously, so both cores hit the same memory on every message.
  This is the worst case for the sender and is over the target.
- Run 8 stands out in every column (it has the slowest switch and the
  fastest post). Something on the host changed for that run; it is
  included as measured.

### Other measurements

| What | Value |
| --- | --- |
| Firmware hand-off to the core's main function | 50 to 550 ms depending on machine load; the core's share is steady at 16 to 18 ms |
| A sleeping core woken by a message and handling it | 14 microseconds (one run) |
| A one-second wait in the core, timed from outside | 1.001 s |
| Trusted core size | 4,029 of 25,000 lines of non-test code, plus 1,815 lines of tests |

## Open questions and risks

- **One unexplained intermittent failure, still open.** During Milestone 2
  the instruction-counting test once timed out after 180 s when run
  alongside the other QEMU tests. It now runs in its own test program,
  never in parallel with them, and every QEMU timeout saves the serial
  output to `target/kiln/timeouts/` (uploaded by CI on failure). It has not
  recurred. Clean full runs since the change: about 10 locally and 4 on
  GitHub. This item stays open until it has a cause or 50 clean full runs.
- **The two-speed import-call timing is not fully explained.** It is a
  host-side effect that disappears when QEMU is pinned; see
  `docs/notes/two-speed-timing.md`.
- **The timing runs were taken on a machine that was not fully quiet.**
- Wasmtime treats `x86_64-unknown-none` as its lowest support tier.
- QEMU's instruction-counting mode cannot run with the timer on or with
  more than one core, so the gated counts cover single-core paths only.
- Kiln requires x2APIC and SSE4.2.
- The shared heap is still the simple placeholder for allocations over
  2048 bytes: slow with many free blocks, and no single allocation above
  16 MiB.
- The first build takes a few minutes, because the host tools include
  Wasmtime's compiler.
- `xorriso` is installed but not used; see decision 0001.
- `cargo xtask run` passes the firmware's screen-clearing codes straight to
  the terminal. Cosmetic.

## Tools on the owner's machine

rustup 1.29.3 with Rust 1.100.1, git 2.56.1, gh 2.106.1, QEMU 11.1.4, OVMF
(edk2-ovmf 202611), mtools 4.0.50, KVM. Also installed but not needed so
far: the `limine` package 12.11.3 and `libisoburn` (xorriso).
