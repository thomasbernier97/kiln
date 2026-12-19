//! Times a do-nothing Linux system call (`getppid`) with the same method as
//! Kiln's import-call benchmark:
//!
//! - a loop that makes the call a million times, and the same loop without
//!   the call;
//! - the difference, divided by the number of calls, is the cost of one;
//! - each is timed several times and the shortest is kept;
//! - time is read from the CPU's time-stamp counter, converted with a rate
//!   measured against the system clock.
//!
//! `getppid` is used because it does almost nothing in the kernel and,
//! unlike `getpid`, is never answered from a cache in user space. The call
//! is made with the `syscall` instruction directly, not through the C
//! library.

use std::arch::asm;
use std::hint::black_box;
use std::time::{Duration, Instant};

const CALLS: u64 = 1_000_000;
const ROUNDS: usize = 9;
const GETPPID: u64 = 110;

#[inline(always)]
fn timestamp() -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: reads the time-stamp counter; no side effects.
    unsafe { asm!("lfence", "rdtsc", out("eax") low, out("edx") high, options(nomem, nostack)) };
    (u64::from(high) << 32) | u64::from(low)
}

#[inline(always)]
fn getppid() -> u64 {
    let result: u64;
    // SAFETY: `getppid` takes no arguments and changes nothing. The
    // `syscall` instruction overwrites rcx and r11, as declared.
    unsafe {
        asm!("syscall", inout("rax") GETPPID => result, out("rcx") _, out("r11") _, options(nostack));
    }
    result
}

#[inline(never)]
fn loop_with_calls(n: u64) -> u64 {
    let mut n = black_box(n);
    let mut last = 0;
    while n != 0 {
        last = getppid();
        n -= 1;
    }
    last
}

#[inline(never)]
fn loop_without_calls(n: u64) -> u64 {
    let mut n = black_box(n);
    while n != 0 {
        // Keeps the loop from being removed; costs nothing at run time.
        unsafe { asm!("", options(nomem, nostack, preserves_flags)) };
        n -= 1;
    }
    n
}

fn shortest(f: fn(u64) -> u64) -> u64 {
    (0..ROUNDS)
        .map(|_| {
            let start = timestamp();
            black_box(f(CALLS));
            timestamp() - start
        })
        .min()
        .unwrap()
}

/// Time-stamp counter ticks per second, measured over 200 ms.
fn ticks_per_second() -> f64 {
    let (clock, ticks) = (Instant::now(), timestamp());
    std::thread::sleep(Duration::from_millis(200));
    (timestamp() - ticks) as f64 / clock.elapsed().as_secs_f64()
}

fn main() {
    let rate = ticks_per_second();
    // Once untimed, as the Kiln benchmark does.
    loop_with_calls(CALLS);
    loop_without_calls(CALLS);
    let with_calls = shortest(loop_with_calls);
    let without_calls = shortest(loop_without_calls);
    let ticks = with_calls.saturating_sub(without_calls) as f64 / CALLS as f64;
    println!("getppid {:.1} ns ({ticks:.1} ticks per call, counter at {:.0} MHz)", ticks / rate * 1e9, rate / 1e6);
}
