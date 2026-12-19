# 0007: The hardening pass after Phase A

Date: 2026-12-19. Requested by the project owner before Phase B. Every
change was measured before and after; the numbers are in docs/status.md.
This replaces three statements in decision 0006, marked below.

## Messages: batches and a "waiting" flag

- The receiver takes messages from a queue in batches of up to 32: one
  read of the sender's count and one update of its own per batch.
- Each inbox has a flag on its own cache line. A sender sets it after
  adding a message, if it is not already set. The receiver clears it and
  then empties its queues.
- **A core now checks its inbox at every scheduling point** (every yield
  and every task end), which costs one memory read when nothing is
  waiting. This replaces "a busy core reads its inbox once per timer tick"
  in decision 0006.

The queue's layout was checked and is now pinned by a test: the sender's
count, the receiver's count and the items are on three separate cache
lines, and each side keeps a copy of the other's count so that it reads
the other's line only when the queue looks full (sender) or empty
(receiver).

Cost: posting went from 33 to 37 instructions (the flag).

Did not fully work: posting to a core that is emptying its inbox
continuously improved from about 61 ns to about 51 ns and is still over
the 30 ns target. Each message must move at least the item and the
sender's count between the two cores' caches, and with the receiver
keeping pace it also moves the flag. Getting under 30 ns would need the
receiver to deliberately fall behind (so that it takes real batches),
which trades delay for throughput. Not done.

## Urgent messages

`mail::post_urgent` makes a core that is busy running a program handle the
message promptly. It needs no interrupt. Compiled programs already check a
counter at every loop and function entry; an urgent post advances that
counter, the program's next check calls into the core, and the core finds
the message.

Consequence: Wasmtime's counter is shared by the whole engine, so an
urgent message makes every running program on every core do one early
check. Each finds nothing and carries on, though it may hand the rest of
its time slice to another ready task on its core. A counter per core would
avoid this; Wasmtime does not offer one short of a separate engine per
core, which would mean loading every program once per core.

A normal message to a core running a program that never calls into the
core still waits for the end of the program's time slice, up to 1 ms.
That is what "normal" now means. Anything that must be prompt should be
urgent.

Rejected: an interrupt for urgent messages. It was the fallback if the
counter approach proved impractical; it did not.

## Task switch

- The switch routine is now inline in the scheduler. The compiler is told
  which registers do not survive and saves only those it is using; before,
  the routine saved six registers and the scheduler function saved the
  same six again.
- The run queue links the tasks themselves together instead of keeping
  pointers in a ring buffer.

Result: 122 to 107 instructions, and about 12% less time in a direct
comparison.

## Idle cores wait before sleeping

An idle core watches its inbox flag for 20 microseconds before it sleeps.
This replaces "an idle core sleeps at once". Waking a sleeping core costs
an interrupt, thousands of times more than the wait. Measured on four
cores: the message rate went from 0.88 million to 16 million a second and
the share of messages needing a wake-up from 86% to about 0.01%. A wait of
5 microseconds already gives nearly all of the gain; 20 leaves margin.

Cost: an idle core uses its CPU for 20 microseconds after its last piece
of work. On a machine where power matters this should be tunable; it is
(`task::set_idle_wait_ns`, or `idle_wait_us=N` on the core's command line).

## Ready stacks

Each core maps four stacks when it starts and tops them up while idle, so
starting a task rarely has to map one.

## Heap pools have limits

A pool that holds more than two refills' worth of free blocks gives half
back to the shared heap. This replaces "not done: returning pool memory"
in decision 0006.

The stress test found the need: with blocks allocated on one core and
freed on another, the freeing core's pool grew without limit and the
machine ran out of memory in twelve seconds.

## The stress test is a relay

`selftest=memstress` creates each program on one core, uses it on a second
and ends it on a third. A first version did all three on one core and
could not have caught the original bug (frames freed before other cores
had dropped their cached mappings), because no core then ever holds a
cached mapping for memory that a different core unmaps. The relay version
was checked by removing the cross-core step on purpose: it then fails
after 14 programs.
