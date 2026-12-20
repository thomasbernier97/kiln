# Kiln status

Last updated: 2026-12-20

## Where we are

**Paused by the owner on 2026-12-20.** Phase B has started and Step 0 is
done. One question is waiting for the owner before Milestone 4 can go onto
the main branch. See "Paused: how to pick this up" just below, then
"Phase B, Step 0".

| Step | State |
| --- | --- |
| Before any code: tools, repository, documents, upstream reading | Done |
| Milestone 0: Workshop | Done, accepted |
| Milestone 1: Boot and core skeleton | Done, accepted |
| Milestone 2: First WebAssembly in supervisor mode | Done, accepted |
| Milestone 3: Tasks and cores | Done, accepted |
| Hardening pass before Phase B | Done |
| Phase B, Step 0a: memory creep | Done, on the main branch |
| Phase B, Step 0b: an ordinary `wasm32-wasip3` program inside Kiln | **Works. Not on the main branch: it breaks a benchmark gate (see below)** |
| Milestone 4: Components and capabilities | Partly built, not on the main branch |
| Milestone 5: Ordinary programs | Not started |

## Paused: how to pick this up

Nothing is running. The main branch is at the Step 0 commits and its
GitHub check is green.

**The question still open.** Building Wasmtime with component support
takes the plain-module import call from 31 to 53 instructions, over its
gate of 31.5. The owner has not answered yet. The two options put to them:

1. Raise that gate to the measured 53, add the component import call as a
   new gated benchmark at its measured 895 instructions and mark it "off
   track" against the 5 ns target, and finish Milestone 4. Looking for a
   cheaper path becomes its own piece of work. (Recommended.)
2. Pause Milestone 4 for a fixed effort on bringing the 895 down first,
   most likely by carrying a patch to Wasmtime or binding the hot
   interfaces a different way.

Do not change the gate or commit anything that needs component support
until the owner chooses.

**Where the uncommitted work is.** It is in the working folder on the
owner's machine (`git status` lists it). A second copy, refreshed at the
pause, is in `target/kiln/wip/`: `m4-tracked.patch` (changes to existing
files) and `m4-untracked.tar.gz` (new files). That folder is not in git
and `cargo clean` would remove it.

**State of that work when paused.**

- In-core tests: 57 passed, including all the launcher tests listed under
  "Milestone 4 so far".
- `cargo xtask bench` fails on the import-call gate only.
- `cargo xtask test` as a whole was last run to the end before the
  launcher was wired into boot; run it again before committing.
- `core/src/mem/program.rs` (address windows, memory on demand, images)
  is a draft that is not compiled in yet. To wire it in it needs: a
  per-core "current window" pointer, a hook for page faults (vector 14),
  a flush-all-pages routine, the image functions in `rt`, and
  `memory_init_cow(true)`.
- Decision 0010 still describes wrappers as living in the same store as
  the program. That is out of date: each wrapper runs in a store of its
  own, with its own budget and capabilities. Correct it before committing.
- The new benchmarks in `bench/budgets.toml` are provisional and ungated.

**Left to do for Milestone 4, in order.** Commit the groundwork once the
gate question is settled; address windows with guard regions, memory on
demand and 2 MiB pages; copy-on-write start images; guarded stacks for
asynchronous programs; the memory-budget test (`apps/memory-hog`); the
10,000-instance test; instance start measured with and without an image
and gated; asynchronous work mapped onto Kiln tasks; placing instances on
cores; real budgets for the new benchmarks; then stop and report.

**Questions to raise with the owner (not blocking).**

- "Copy-on-write start images" is planned as Wasmtime's shared image of a
  program's initial memory. Running a program's start-up code once at
  build time and saving the result would be a larger, separate step.
- A whole-seconds clock does not stop a program timing things by watching
  for the moment the value changes.
- Proper ten-run pinned timings need the owner to quiet the machine first.
- Milestone 5 needs the WASI SDK, which is not installed. Give the install
  command and wait when the C program is reached.

## Phase B, Step 0

### 0a. Memory creep: fragmentation, not a leak. Fixed.

Decision 0009 has the evidence and the fix. In short: per-core pools were
giving spare blocks back to the shared heap one at a time, which left
holes that could not merge; the heap doubled while the memory in use
stayed at 2.4 MiB. Spare blocks now move between cores in batches through
shared lists.

The owner's test for "fixed": memory in use reaches a steady level and
stays there over a 30-minute run.

| What | Value |
| --- | --- |
| Run | `cargo xtask stress 1800 4`, 2026-12-19, 4 cores |
| Programs that completed the relay | 117,335,087 |
| Errors | 0 |
| Frames in use, 180 readings ten seconds apart | lowest 6,595, highest 6,686 (6,606 at 2 s, 6,636 at the end) |
| Shared heap | 4 MiB at every reading, 5 free pieces at most |
| Page tables | 330 frames at 2 s, 346 from 5 minutes on |
| Frames lost after warm-up, as the test counts it | 0 |

Before the fix the same test lost about 1,900 frames in two minutes. The
check in the normal tests now fails at 256 frames (was 4,096).

Side effect: about 40% more programs complete in the same time.

### 0b. An ordinary `wasm32-wasip3` program runs inside Kiln

**It runs**, with no patches and no nightly Rust: a plain Rust program
using the standard library, whose entry point is an asynchronous function
and which prints through a stream. Details in
`docs/notes/wasip3-in-the-core.md`.

**But it costs more than the design allows for**, in two ways. Both were
found by the benchmark gate, which did its job.

| What | Before | With Wasmtime's component support built in | Target |
| --- | --- | --- | --- |
| Import call from a plain module (the Milestone 2 benchmark) | 31 instructions, 2.17 ns | **53 instructions**, roughly 3.5 to 4.5 ns | under 5 ns |
| Import call from a component, through a typed interface | (did not exist) | **895 instructions, about 87 ns** | under 5 ns |
| Call from the core into a component function that does nothing | (did not exist) | 12,604 instructions, about 2.5 microseconds | none set |
| Starting an instance and ending it again | (did not exist) | 361,487 instructions; 71 microseconds in the one quiet run | 50 microseconds for the start |

The instruction counts are exact. The timings were taken on a machine that
was not quiet and are rough; proper ten-run timings wait for the owner.

- The first row is not caused by any setting. Building Wasmtime with its
  component support adds a check to every return from the core to a
  program ("has a component trapped?"), 18 instructions, and its async
  support adds 4 more. Found by building with each feature in turn: 31,
  31 (async alone), 49 (components), 53 (components with async).
- The second row is the one that matters from here on, because programs
  are to be components. On every call Wasmtime creates and removes a
  record of a "host task", sets up contexts for converting values, and
  checks flags. That is where the 895 instructions go.
- For scale: a do-nothing Linux system call measured 244 ns on this
  machine (`docs/notes/syscall-baseline.md`). A component's import call at
  about 87 ns is about a third of that, not a hundredth.

### Decision needed from the owner

The gate on the plain-module import call is 31,500 instructions per 1000
calls. With component support built in it measures 53,005. The working
rules say not to weaken a test to make it pass, so nothing that needs
component support (Step 0b and all of Milestone 4) has been committed.
The options are set out in the report for this stop.

### Milestone 4 so far (working on the owner's machine, not committed)

- Kiln's interfaces in `wit/system.wit`; the capability table; manifests;
  the launcher; a wrapper component (a clock that reports whole seconds).
  Decision 0010.
- These tests pass inside Kiln: a program not granted the clock cannot
  learn the time by any of eight routes (and the same program, granted
  the clock, can: the control); a program behind the wrapper sees only
  whole seconds and cannot reach the real clock; a revoked capability
  stops working at once.
- Not built yet: address windows, memory on demand and 2 MiB pages,
  copy-on-write start images (the page-table groundwork is written and
  tested on the host), the memory-budget test, the 10,000-instance test,
  asynchronous work mapped onto Kiln tasks, placing instances on cores.

### A red check on GitHub, and its cause

The docs-only commit `e6b9080` failed on GitHub twice and passed on the
third try. A core saw 11 to 14 timer ticks in 20 ms instead of 20. Cause:
the QEMU tests in one test program ran at the same time, eleven four-core
virtual machines on a four-CPU runner. The launcher now runs one virtual
machine at a time per process (commit `93aa55c`); the QEMU test program
takes 16 s instead of 3 s. The check on that commit passed first time.

### A benchmark that was measuring itself

The message-post count read 37 instructions in one build and 41 in
another with no change to the code being measured. The benchmark copied
its test message on every turn, and the compiler laid that copy out
differently when unrelated code changed. The message is now built inside
the measured loop: 34 instructions, the same in both builds, and the
budget is lowered to match. The lesson: an instruction count is exact for
one build, but small counts can still move by a few instructions when the
compiler rearranges code. Budgets have about 1.5% headroom.

## Design targets: where they stand

All measured inside a virtual machine (QEMU with KVM) on the owner's
machine. "On track" and "off track" are the only verdicts until bare metal.

| Operation | Target | Measured (lowest / median / highest of ten runs) | Instructions | Verdict |
| --- | --- | --- | --- | --- |
| Import call into the core | under 5 ns | 2.14 / 2.17 / 2.19 ns | 31 | On track |
| Task switch | under 20 ns | 15.31 / 15.39 / 15.51 ns | 107 | On track |
| Task creation (a ready stack) | under 200 ns | 11.17 / 11.24 / 11.41 ns | 132 | On track |
| Posting a message to a core busy with a program | under 30 ns | 6.48 / 7.00 / 7.50 ns | 37 | On track |
| Posting a message to a core that is emptying its inbox continuously | no target (decision 0008); reported only | 47.59 / 50.81 / 56.44 ns | 37 | Reported |

These are the figures from the hardening pass (2026-12-19, 16:07 UTC). The
figures from the end of Milestone 3 are kept under "Measurements".

See "Hardening pass" and "Measurements" for the conditions and caveats.

## Hardening pass

Requested by the owner before Phase B. Each item was measured before and
after. Design notes are in decision 0007. All timings: QEMU 11.1.4 with
KVM, 4 virtual cores pinned to host CPUs 0 to 3, AMD Ryzen 9 5900X, with
nothing else running on the machine by the owner's account (load average
between 1.6 and 5.3 during the runs, most of it from these tests).

### Summary

| # | Item | Before | After | Outcome |
| --- | --- | --- | --- | --- |
| 1 | Contended message post | 61.4 ns | 50.8 ns | Improved; **still over the 30 ns target** |
| 1 | Queue layout | (not checked) | Sender's count, receiver's count and items on separate cache lines; each side caches the other's count | Confirmed, and pinned by a test |
| 2 | Task switch | 17.48 ns, 122 instructions | 15.37 ns, 107 instructions | Improved by 12% |
| 3a | Inbox check on a busy core | once per timer tick | every scheduling point, one memory read when empty | Done |
| 3b | Urgent message to a core running a program | 505 µs (same as normal) | 219 ns median | Done, **without an interrupt** |
| 3 | Normal message to a core running a program | 509 µs median | 506 µs median | **Unchanged, by design** (see below) |
| 4 | Idle cores wait 20 µs before sleeping | 0.88 million messages/s, 86% needing a wake-up | 16 million messages/s, 0.01% | Large improvement |
| 5 | Task creation, no ready stack | 25.6 µs | 3.7 µs | Faster, but **not because of a code change** (see below) |
| 5 | Task creation, ready stack | 12.67 ns | 11.24 ns | Each core now keeps 4 stacks ready |
| 6 | Stress test of program memory across cores | none | 24.3 million programs in 5 minutes, no errors | Done; found a real leak on the way |
| 7 | One-minute message test on 12 cores | not run | 1.19 billion messages, none lost | Passed |
| 8 | Linux `getppid` on the host | not measured | 243.8 ns | Recorded in `docs/notes/syscall-baseline.md` |

### Things that did not improve, or need explaining

- **Contended message post is still off track** at about 51 ns. Batching
  helps less than hoped, because a receiver that keeps pace with the sender
  takes batches of one. See decision 0007.
- **A normal message to a core running a program that never calls into
  the core still waits about half a millisecond** (up to 1.2 ms): the
  program only reaches a scheduling point when its time slice ends.
  Anything that must be prompt has to be posted as urgent. The delay to a
  core that is busy with tasks that yield often was not measured
  separately; it should be small, since such a core checks at every yield.
- **Urgent messages are prompt on the median, not always.** The longest of
  200 samples was under 1 µs in six of ten runs, but 1.4, 2.2, 11.7 and
  19.7 µs in the others.
- **An urgent message makes every running program on every core do one
  early check**, because Wasmtime's counter is shared by all of them.
- **Task creation with no ready stack: the 7-fold drop is mostly not
  Kiln's doing.** The code that maps a new stack did not change. The time
  is dominated by the host making physical memory available the first
  time the virtual machine touches it, and which memory the benchmark
  happens to get changed. Treat "a few to a few tens of microseconds" as
  the honest figure.
- **Posting costs 4 more instructions** (37, was 33): the price of the
  "messages waiting" flag.
- **The stress test's memory use still creeps up slowly.** After the pool
  fix it no longer runs out of memory, but frames in use after warm-up
  were 376 to 1,418 in runs of 15 to 90 seconds and 2,408 after 300
  seconds. That suggests slow growth, probably the shared heap fragmenting
  as pools hand blocks back, rather than a level plateau. Not
  investigated.
- **Idle cores now use CPU for 20 µs after their last work.** Tunable.

### Item 2: task switch, before against after

The code before the pass (commit `ea96268`) and after, built side by side
and run alternately. Nanoseconds per switch.

| Run | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | Lowest | Median | Highest |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Before | 17.47 | 17.51 | 17.74 | 17.31 | 17.49 | 17.47 | 17.49 | 17.31 | 17.49 | 17.27 | 17.27 | 17.48 | 17.74 |
| After | 15.40 | 15.44 | 15.66 | 15.37 | 15.27 | 15.38 | 15.27 | 15.23 | 15.29 | 15.47 | 15.23 | 15.37 | 15.66 |

The import call, untouched by the pass, measured 2.14 to 2.19 ns in the
"before" builds and 2.10 to 2.18 ns in the "after" builds, so the machine
was steady.

### Item 4: idle wait

The message test for 20 seconds at each setting, 4 cores.

| Idle wait | Messages per second | Wake-up interrupts, as a share of messages |
| --- | --- | --- |
| 0 (sleep at once) | 878,017 | 86.2% |
| 1 µs | 1,565,661 | 44.6% |
| 2 µs | 10,540,900 | 2.5% |
| 5 µs | 16,009,231 | 0.05% |
| 20 µs (the default) | 15,996,895 | 0.013% |
| 50 µs | 16,033,987 | 0.007% |
| 200 µs | 16,283,840 | 0.0003% |

Nothing was lost at any setting.

### Item 6: stress test

`cargo xtask stress`: every core creates programs; each program is used on
the next core and ended on the one after, so memory is always unmapped on
a core other than the one that last used it.

| What | Value |
| --- | --- |
| Run | 300 s, 4 cores, commit `3cad3e5`, 15:56 to 16:01 UTC |
| Programs that completed the relay | 24,263,805 |
| Errors (memory not zero, or a value not reading back) | 0 |
| Frames in use at the end beyond the level after warm-up | 2,408 (9.4 MiB) |

Checked by sabotage: with the "make other cores forget" step removed, the
test fails after 14 programs.

A 15-second version runs in the normal checks (in `tests/heavy.rs`).

### Item 7: 12 cores

`cargo xtask soak 60 12`, 16:05 UTC: 1,189,838,167 messages in 60 s, 0
lost, 0 out of order, 36,193 wake-ups. Each of the 12 cores received
between 99.14 and 99.17 million.

### The ten runs

16:07 to 16:08 UTC, commit `3cad3e5`.

| Run | Task switch (ns) | Task creation (ns) | Post (ns) | Post, contended (ns) | Normal delay, median (µs) | Normal delay, longest (µs) | Urgent delay, median (ns) | Urgent delay, longest (ns) | New-stack creation (µs) | Import call (ns) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 15.34 | 11.23 | 6.69 | 49.52 | 509 | 995 | 219 | 869 | 3.66 | 2.15 |
| 2 | 15.50 | 11.37 | 6.84 | 47.59 | 504 | 897 | 219 | 1,369 | 4.36 | 2.19 |
| 3 | 15.47 | 11.41 | 7.50 | 56.44 | 504 | 897 | 219 | 339 | 3.77 | 2.19 |
| 4 | 15.51 | 11.26 | 7.33 | 51.79 | 509 | 897 | 219 | 489 | 3.72 | 2.19 |
| 5 | 15.51 | 11.35 | 7.13 | 53.12 | 504 | 897 | 229 | 19,706 | 4.15 | 2.16 |
| 6 | 15.34 | 11.19 | 7.07 | 50.20 | 509 | 955 | 209 | 2,168 | 3.69 | 2.17 |
| 7 | 15.35 | 11.18 | 6.48 | 50.29 | 512 | 896 | 219 | 409 | 3.63 | 2.16 |
| 8 | 15.32 | 11.18 | 6.83 | 51.33 | 501 | 1,247 | 219 | 11,714 | 3.61 | 2.16 |
| 9 | 15.43 | 11.34 | 6.94 | 53.52 | 509 | 897 | 219 | 619 | 4.29 | 2.19 |
| 10 | 15.31 | 11.17 | 7.06 | 47.88 | 503 | 896 | 219 | 839 | 3.66 | 2.14 |
| **Lowest** | 15.31 | 11.17 | 6.48 | 47.59 | 501 | 896 | 209 | 339 | 3.61 | 2.14 |
| **Median** | 15.39 | 11.24 | 7.00 | 50.81 | 506 | 897 | 219 | 854 | 3.71 | 2.17 |
| **Highest** | 15.51 | 11.41 | 7.50 | 56.44 | 512 | 1,247 | 229 | 19,706 | 4.36 | 2.19 |

The delays are measured to a core running a program that never calls into
the core of its own accord, 200 samples per run.

## Carried forward

The known gaps.

- Posting to a core that is draining its inbox at the same moment costs
  about 51 ns against a 30 ns target, after the hardening pass.
- A normal message to a core running a program that never calls into the
  core waits for the end of the time slice, up to about 1 ms. Urgent
  messages do not.
- An urgent message makes every running program on every core do one
  early check, because Wasmtime's counter is engine-wide.
- The core's own starting context on each core only runs when no task is
  ready there, so long-running work in it can be starved by a task. Two
  tests tripped over this; both now run their driver as a task.
- Every release of program memory interrupts every core. To be made
  selective.
- AVX is off: programs cannot use AVX or FMA instructions.
- A component's import call costs about 895 instructions, against a
  design target of 5 ns (see "Phase B, Step 0").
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
- `cargo xtask build | run | test | bench | loc | soak | stress`.
- 159 tests on the main branch: 95 on the host, 14 that boot QEMU, 50
  inside the booted core.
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
| One task switch, including the scheduler's work | about 107 instructions (122 before the hardening pass) |
| Creating one task, with a ready stack | about 132 instructions |
| Posting one message | 34 instructions (the 37 reported after the hardening pass included about 3 of the benchmark's own) |
| 1000 turns of an empty loop in a program | 10,320 instructions (was 3,261 before time slices: the tick check costs 7 instructions a turn) |
| Counting self-check: a loop of exactly 2000 instructions | 2,007 |

### Timings at the end of Milestone 3: the ten runs

Superseded by the hardening pass above; kept for the record.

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
| Trusted core size | 4,602 of 25,000 lines of non-test code, plus 2,031 lines of tests (main branch) |

## Open questions and risks

- **One unexplained intermittent failure, still open.** During Milestone 2
  the instruction-counting test once timed out after 180 s when run
  alongside the other QEMU tests. It now runs in its own test program,
  never in parallel with them, and every QEMU timeout saves the serial
  output to `target/kiln/timeouts/` (uploaded by CI on failure). It has not
  recurred. Clean full runs since the change: about 14 locally and 8 on
  GitHub. This item stays open until it has a cause or 50 clean full runs.
- **The timing-sensitive tests can fail on an overloaded machine.** The
  first two hardening commits failed on GitHub: the new one-minute message
  test and the stress test, each keeping four virtual cores busy, ran at
  the same time as eleven other virtual machines on a 4-CPU runner. Two
  in-core tests then failed, correctly: clock calibration (3.25 GHz
  measured against the boot loader's 2.60 GHz) and timer ticks (8 to 10 in
  20 ms instead of 20). The heavy tests now run in their own test program,
  one at a time, after the others. The lesson stands: Kiln's tests assume
  the virtual machine gets the CPU it asks for.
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
