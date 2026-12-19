# 0003: Choices made in the core skeleton

Date: 2026-12-19. Milestone 1.

## Crash reports

Every one of the 256 interrupt vectors has an entry stub. Any exception in
the core, other than a breakpoint, prints a report (what happened in plain
words, where, the registers) and stops the machine with the "fail" code. If
printing the report itself faults, a fixed one-line message is printed
instead; if that faults too, the machine just stops. Double faults,
non-maskable interrupts and machine checks run on their own emergency
stacks.

Rejected: trying to continue after a core fault. A fault in the core is a
bug; carrying on would hide it.

## In-core tests are gathered by the linker

Rust's built-in test framework needs the standard library, and the custom
test framework feature needs nightly. Instead a `core_test!` macro places a
small record for each test in a dedicated section, and the linker script
collects them. Booting with `mode=test` runs them all. A failing test
panics, which reports the test's name and fails the run.

Rejected: a hand-written list of tests (easy to forget an entry). The
host-side test asserts a minimum count so tests cannot silently vanish.

## Physical memory: a buddy allocator

Blocks of 2^n frames from 4 KiB to 16 MiB, merged by absolute frame number
so that every block is aligned to its own size. This is what makes 2 MiB
pages possible. Bookkeeping is a 12-byte record per frame in a table
carved from usable memory at start-up; the allocator never touches the
memory it manages, so it is unit-tested on the host.

Rejected: a bitmap (cannot find large aligned blocks quickly); free lists
threaded through the free memory itself (cannot be tested on the host
without simulating memory).

Not done yet: per-core pools (Milestone 3), and reclaiming the memory the
boot loader used for its own data.

## Page tables

- The core builds its own tables and stops using the boot loader's.
- Physical memory is mapped at the boot loader's direct-map offset with
  2 MiB pages wherever alignment allows, read+write, never executable.
- The core image is mapped with least access: code read+execute, constants
  read-only, data read+write. A mapping that is both writable and
  executable is refused everywhere.
- **Several address spaces.** `AddressSpace` is an ordinary value; any
  number can exist. The core's space fills in all 256 top-level entries of
  the upper half at creation. Other spaces copy those entries, so they
  share the core's mappings for ever, including ones made later, and have a
  private lower half. A host test and an in-core test (which switches the
  CPU to a second space and back) cover this. Cost: 1 MiB of tables.
- The page-table code takes its memory through a small trait, so the same
  code runs in host unit tests against simulated memory.
- The build fails if the linker meets a section the linker script does not
  place. (A stray section once ended up outside the mapped image.)

Not done yet: 1 GiB pages; telling other CPUs to drop stale cached mappings
(needed from Milestone 3); splitting a 2 MiB page to unmap part of it.

## Heap

A first-fit free list sorted by address, with merging of neighbours. It
grows by taking blocks of at least 2 MiB from the physical allocator.

Rejected for now: size-class pools. They are faster but are exactly the
"per-core memory pools" of Milestone 3, so the simple heap is a placeholder
that keeps the core's own data structures working until then.

Known limits: slow with many free blocks; never gives memory back to the
physical allocator; a single allocation cannot exceed 16 MiB.

## Clock

The time-stamp counter, calibrated at start-up against the PC timer chip
(three 5 ms samples, keeping the shortest). Checked three ways: a second
measurement over a different interval, the boot loader's own estimate, and
a host-side test that times a one-second wait from outside the virtual
machine.

Rejected: trusting the boot loader's estimate alone (it is "best effort"
and may be absent); reading the rate from CPUID (not available on all CPUs
or under all hypervisors). Either could later replace the 15 ms calibration
when present.

## Floating point

x87 and SSE are switched on at start-up. The core itself is still compiled
without floating point. AVX, and saving floating-point state per task, come
with Milestones 2 and 3.

## The core's stack

The core runs on the stack the boot loader provides (256 KiB requested).
It has no guard page, so a stack overflow in the core would corrupt memory
instead of producing a clean report. To be fixed when tasks get their own
stacks in Milestone 3.
