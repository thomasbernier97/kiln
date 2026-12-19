# A do-nothing Linux system call, for comparison

Date: 2026-12-19. Host-side measurement; nothing here runs in Kiln.

## Why

Kiln's central bet is that a request to the system can be a function call
instead of a system call. The import-call benchmark measures Kiln's side of
that. This measures the other side: the cheapest possible system call on
the same machine.

## Method

`experiments/syscall-baseline/` times `getppid` with the same method as the
import-call benchmark: a loop that makes the call a million times, minus
the same loop without the call, divided by the number of calls; the
shortest of nine rounds; time from the CPU's time-stamp counter.

`getppid` does almost nothing in the kernel, and (unlike `getpid` on some
systems) is never answered from a cache in user space. The call is made
with the `syscall` instruction directly, not through the C library.

Ten runs, pinned to host CPU 4 with `taskset`.

## Result

| | Lowest | Median | Highest |
| --- | --- | --- | --- |
| Linux `getppid`, on the host | 242.0 ns | 243.8 ns | 245.2 ns |
| Kiln import call, in QEMU with KVM | 2.14 ns | 2.17 ns | 2.19 ns |

The ten `getppid` runs, in nanoseconds: 243.5, 244.5, 244.1, 242.9, 242.3,
245.2, 244.5, 245.2, 243.1, 242.0.

On this machine a do-nothing system call costs about 110 times as much as
a do-nothing call from a Kiln program into the core.

## Read this before quoting the ratio

- **Most of the 244 ns is protection against CPU flaws, not the system
  call itself.** This kernel (Linux 7.3.8 on an AMD Ryzen 9 5900X) runs
  with its defaults: "Safe RET", retpolines, and related measures on every
  entry to and exit from the kernel. Without them a system call on this
  kind of CPU is typically several times cheaper. Kiln has no such
  measures on this path because the call never leaves the address space or
  changes privilege level; whether Kiln needs its own defences against the
  same class of flaws is an open design question, not something this
  measurement settles.
- **The two numbers come from different environments.** `getppid` ran on
  the bare machine. The Kiln call ran inside a virtual machine, which for
  code that never leaves the virtual CPU costs almost nothing extra, but
  it is not the same thing as bare metal.
- **Neither call does anything.** Real requests do work, and the work
  usually dwarfs the cost of getting there.
- This is one machine, one kernel, one day.

## To reproduce

```
cd experiments/syscall-baseline
cargo build --release
taskset -c 4 target/release/syscall-baseline
```
