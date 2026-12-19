# The two-speed import-call timing

Date: 2026-12-19. A short, fixed-effort investigation; not fully explained.

## The puzzle

The import-call benchmark gives one of two results and nothing in between:
about 2.35 to 2.40 ns per call (most runs) or about 3.02 ns (roughly one
run in six). The instruction count is 32 per call in both.

## What was tried

| Experiment | Runs | Result |
| --- | --- | --- |
| QEMU not pinned | 28 | 23 fast, 5 slow (3.02 ns) |
| QEMU pinned to host CPU 4 with `taskset` | 16 | all fast (2.38 to 2.42 ns) |
| QEMU pinned to each of 14 different host CPUs in turn, two runs each | 28 | all fast (2.36 to 2.50 ns) |
| Program placement compared across 12 unpinned runs, one of them slow | 12 | identical in every run |

"Placement" means: the number of pages the program occupied, the physical
and virtual address of every one of them, and the core's stack pointer when
the benchmark ran. The slow run had exactly the same values as the eleven
fast ones.

## What this rules out

- **Where the program's code and data sit in the virtual machine's
  memory.** Identical in fast and slow runs.
- **A particular slow host CPU.** Pinned to any one CPU the result is fast.
  The second group of six cores on this processor is about 3% slower than
  the first (2.45 to 2.50 ns against 2.36 to 2.41 ns), which is a real but
  much smaller effect.
- **Anything Kiln does differently.** Same instructions, same addresses.

## What it points to

The slow mode appears only when the host is free to move QEMU's threads
between CPUs, and never when QEMU is confined to one. So the cause is on
the host side: how the host schedules QEMU, not what runs inside it. The
exact mechanism was not found. Two candidates that were not tested: QEMU's
virtual CPU thread sharing a physical core (as its second hardware thread)
with another busy thread, and the virtual CPU being moved between cores
part-way through the benchmark.

## What changed

`cargo xtask` now honours `KILN_QEMU_CPUS`. For example
`KILN_QEMU_CPUS=4 cargo xtask bench` confines QEMU to host CPU 4, and
`KILN_QEMU_CPUS=0-3` to four CPUs. Timings taken for the record should use
it and say so.

## Status

Not blocking. The honest summary of the import-call cost is "2.4 ns when
QEMU is pinned; occasionally 3.0 ns when it is not, for a host-side reason
not yet identified".
