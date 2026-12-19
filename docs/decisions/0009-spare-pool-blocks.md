# 0009: Spare pool blocks go to shared lists, not back to the heap

Date: 2026-12-19. Step 0 of Phase B. Replaces "Heap pools have limits" in
decision 0007.

## The problem

Under the relay stress test, memory in use crept up: about 1,400 frames
after 90 seconds, 2,408 after five minutes. The owner asked whether this
was a leak or fragmentation.

**It was fragmentation, not a leak.** The stress test now prints where
memory is every ten seconds. Before the fix, over two minutes:

| Time | Shared heap, total | Of which free | Free pieces | Page tables | Address ranges |
| --- | --- | --- | --- | --- | --- |
| 2 s | 8 MiB | 5.5 MiB | 448 | 342 frames | 4 |
| 32 s | 12 MiB | 9.7 MiB | 1,168 | 352 | 2 |
| 62 s | 14 MiB | 11.7 MiB | 1,120 | 352 | 4 |
| 112 s | 16 MiB | 13.7 MiB | 1,227 | 356 | 2 |

- The memory actually in use from the heap stayed at about 2.4 MiB the
  whole time. Nothing was being lost.
- Page tables and the address ranges programs use were steady. They were
  not the cause.
- The heap doubled anyway, and nearly all of it was free, in over a
  thousand pieces.

## The cause

A per-core pool takes memory from the shared heap in 64 KiB chunks and cuts
each into blocks. In the stress test blocks are allocated on one core and
freed on another, so the freeing core's pools fill up. Decision 0007 made a
full pool give half its blocks back to the shared heap, one block at a
time. Each returned block was a small hole inside a 64 KiB chunk whose
other blocks were still in pools somewhere. Holes can only merge when their
neighbours are free too, so they stayed small; a pool needing a new 64 KiB
chunk could not use them; and the heap grew by another 2 MiB.

There was a bound, but a useless one: every block sitting in a pool could
pin a whole 64 KiB chunk, which works out to hundreds of megabytes per
core.

## The fix

Blocks never go back to the shared heap one by one.

- A pool over its limit hands a **batch** (half its limit, one refill's
  worth) to a set of shared lists, one list per block size, behind a lock.
- A pool that runs dry takes a batch from the shared list for its size. It
  is given a fresh 64 KiB chunk only when that list is empty.

So memory used for one block size is bounded by what is in use at the
peak, plus each core's pool limit, plus at most one batch per core in
transit. The shared heap now only sees whole chunks and large allocations.

After the fix, the same two-minute run: the heap stays at 4 MiB with 5 free
pieces from the second sample on, and frames in use stay between 6,588 and
6,652. The 30-minute run is in `docs/status.md`.

Side effect: the stress test completes about 40% more programs in the same
time (10.7 million in two minutes, was 7.7 million), because the shared
heap's free list is short again.

## What still is not done

- Memory given to one block size never moves to another size, and the
  shared heap never hands memory back to the physical allocator. Both are
  bounded by peak use, so neither is a leak.
- The shared heap is still the simple first-fit list for large blocks.

## Rejected

- Waiting to see whether the creep levelled off by itself. The growth was
  slowing, but the worst-case bound was far too large to rely on.
- Returning whole chunks only when every block of a chunk is free. It
  needs per-chunk bookkeeping on the hot path, and does nothing for the
  stress test's pattern, in which chunks are never wholly free.

## The check

The stress test fails if frames in use at the end are 256 or more above
the level after warm-up (was 4,096). One 2 MiB step of heap growth is 512
frames, so a single step fails it.
