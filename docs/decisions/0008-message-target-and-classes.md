# 0008: What the message-post target covers, and the two message classes

Date: 2026-12-19. Decided by the project owner after the hardening pass.

## The 30 ns target applies to the uncontended case

- The "posting a message to another core: under 30 ns" target applies when
  the receiver is not emptying its inbox at the same moment.
- The contended case (the receiver draining continuously, about 51 ns) is
  measured and reported in the benchmarks. It is not gated and has no
  target.
- The contended case must not be "fixed" by making the receiver fall
  behind on purpose. That would trade delay for a better-looking number.

Why: with the receiver keeping pace, every message moves at least the item
and the sender's count between the two cores' caches. That is the price of
two cores touching the same memory, not something the queue design can
remove (decision 0007).

Rejected: delaying the receiver so that it takes real batches.

## Two message classes, both permanent

- **Normal**: seen at the receiving core's next scheduling point. To a
  core running a program that never calls into the core, that is the end
  of the time slice, up to about 1 ms.
- **Urgent**: prompt, without an interrupt. The post advances the counter
  compiled programs check, so the running program calls into the core at
  its next check.

I/O completions and calls between trust domains will be urgent.

## Accepted cost, and an open question

An urgent message makes every running program on every core do one early
check, because Wasmtime's counter is shared by the whole engine. This is
accepted for now.

**Open question, to revisit before trust domains (milestone 12):** whether
that engine-wide early check is still acceptable once calls between trust
domains are urgent messages, or whether Kiln then needs a counter per core
(for example one engine per core, at the cost of loading every program
once per core).
