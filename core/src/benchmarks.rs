//! Benchmarks for tasks and messages: the three operations Milestone 3 has
//! design targets for.
//!
//! | Operation | Design target |
//! | --- | --- |
//! | Task switch | under 20 ns |
//! | Task creation | under 200 ns |
//! | Posting a message to another core | under 30 ns |
//!
//! Each is measured two ways, like the import call: as time (with
//! hardware virtualisation) and as an exact instruction count (under
//! QEMU's instruction-counting mode, which CI gates on).

use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::mail::{self, Message};
use crate::wasm::Measure;
use crate::{arch, clock, percore, println, task};

/// Prints one result: picoseconds per operation, or instructions per 1000.
fn report(name: &str, measure: Measure, ticks: u64, operations: u64) {
    match measure {
        Measure::Time => {
            let picoseconds = clock::rate().ticks_to_ns(ticks * 1000) / operations;
            println!("bench: {name} {picoseconds} ps");
        }
        Measure::Instructions => {
            println!("bench: {name}_instructions_x1000 {} instructions", ticks * 1000 / operations);
        }
    }
}

/// The shortest of `rounds` runs of `f`, which returns elapsed ticks.
fn shortest(rounds: usize, mut f: impl FnMut() -> u64) -> u64 {
    (0..rounds).map(|_| f()).min().unwrap_or(0)
}

/// Two tasks hand the CPU back and forth. One pass of the loop is two
/// switches: there and back.
///
/// Both sides are tasks. (The context this function is called in belongs
/// to the core itself and only runs when no task is ready, so it cannot be
/// one of the two.)
fn task_switch(measure: Measure) {
    let (passes, rounds): (u64, usize) = match measure {
        Measure::Time => (100_000, 9),
        Measure::Instructions => (500, 1),
    };
    static STOP: AtomicBool = AtomicBool::new(false);
    static TICKS: AtomicU64 = AtomicU64::new(0);
    STOP.store(false, Ordering::Relaxed);

    let measurer = task::spawn(move || {
        // Once untimed, so the partner has started.
        task::yield_now();
        let ticks = shortest(rounds, || {
            arch::without_interrupts(|| {
                let start = arch::timestamp();
                for _ in 0..passes {
                    task::yield_now();
                }
                arch::timestamp() - start
            })
        });
        TICKS.store(ticks, Ordering::Relaxed);
        STOP.store(true, Ordering::Relaxed);
    });
    let partner = task::spawn(|| {
        while !STOP.load(Ordering::Relaxed) {
            task::yield_now();
        }
    });
    measurer.join();
    partner.join();
    report("task_switch", measure, TICKS.load(Ordering::Relaxed), passes * 2);
}

/// Creating a task that is ready to run: its stack (reused from an earlier
/// task), its bookkeeping, and its place in the queue. Running it is not
/// included.
fn task_create(measure: Measure) {
    const BATCH: usize = 8;
    let (batches, rounds): (usize, usize) = match measure {
        Measure::Time => (200, 9),
        Measure::Instructions => (1, 1),
    };
    let mut handles = Vec::with_capacity(BATCH);
    let one_batch = |handles: &mut Vec<task::TaskHandle>| {
        let ticks = arch::without_interrupts(|| {
            let start = arch::timestamp();
            for _ in 0..BATCH {
                handles.push(task::spawn(|| {}));
            }
            arch::timestamp() - start
        });
        // Let them run and finish (not timed), which returns their stacks.
        handles.drain(..).for_each(|handle| handle.join());
        ticks
    };
    // Untimed batches first, so stacks and heap blocks are ready to reuse.
    one_batch(&mut handles);
    one_batch(&mut handles);
    let ticks = shortest(rounds, || (0..batches).map(|_| one_batch(&mut handles)).sum());
    report("task_create", measure, ticks, (batches * BATCH) as u64);
}

static HANDLED: AtomicU64 = AtomicU64::new(0);
static KEEP_AWAKE: AtomicBool = AtomicBool::new(false);
static DRAIN_CONSTANTLY: AtomicBool = AtomicBool::new(false);

fn count_message(_from: usize, _a: u64, _b: u64) {
    HANDLED.fetch_add(1, Ordering::Relaxed);
}

/// Runs on the receiving core: starts a task there that keeps the core
/// busy, so that posts measure the queue and not the cost of waking a
/// sleeping core. A busy core reads its inbox once per timer tick; with
/// `DRAIN_CONSTANTLY` set the task reads it continuously instead.
fn stay_awake(_from: usize, _a: u64, _b: u64) {
    task::spawn(|| {
        while KEEP_AWAKE.load(Ordering::Relaxed) {
            if DRAIN_CONSTANTLY.load(Ordering::Relaxed) {
                mail::deliver();
            }
            if !task::yield_now() {
                core::hint::spin_loop();
            }
        }
    });
}

/// Posting a message to another core that is awake and busy.
///
/// Two cases are reported. In the normal one the receiver is busy with a
/// task and reads its inbox once per timer tick, as busy cores do. In the
/// "contended" one the receiver empties its inbox as fast as the sender
/// fills it, so the two cores fight over the same cache lines on every
/// message; this is the worst case for the sender.
///
/// With only one core (as in instruction-counting mode) the message goes
/// to this core's own inbox, which is the same code path.
fn message_post(measure: Measure, contended: bool) {
    const BURST: u64 = 128; // half a queue
    let (bursts, rounds): (u64, usize) = match (measure, contended) {
        (Measure::Instructions, _) => (1, 1),
        (Measure::Time, true) => (500, 9),
        // Each burst waits for the receiver's next tick, a millisecond.
        (Measure::Time, false) => (40, 5),
    };
    let me = percore::current().index;
    let to = if percore::online_count() > 1 { (me + 1) % percore::online_count() } else { me };
    let message = Message { handler: count_message, a: 0, b: 0 };

    if to != me {
        DRAIN_CONSTANTLY.store(contended, Ordering::Relaxed);
        KEEP_AWAKE.store(true, Ordering::Relaxed);
        mail::post(to, Message { handler: stay_awake, a: 0, b: 0 }).expect("posting");
        // Wait for the receiver to be up and busy.
        let target = percore::get(to).expect("core");
        clock::spin_for_ns(3_000_000);
        assert!(
            !target.for_others.sleeping.load(Ordering::SeqCst),
            "the receiving core should be awake"
        );
    }

    let one_burst = || {
        let before = HANDLED.load(Ordering::Relaxed);
        let ticks = arch::without_interrupts(|| {
            let start = arch::timestamp();
            for _ in 0..BURST {
                mail::post(to, message).expect("the queue has room for a burst");
            }
            arch::timestamp() - start
        });
        // Not timed: wait until the receiver has taken the whole burst.
        while HANDLED.load(Ordering::Relaxed) < before + BURST {
            if to == me {
                mail::deliver();
            }
            core::hint::spin_loop();
        }
        ticks
    };
    one_burst();
    let ticks = shortest(rounds, || (0..bursts).map(|_| one_burst()).sum());
    KEEP_AWAKE.store(false, Ordering::Relaxed);
    // Give the receiver's task time to notice and finish.
    clock::spin_for_ns(3_000_000);
    let name = if contended { "message_post_contended" } else { "message_post" };
    report(name, measure, ticks, bursts * BURST);
}

pub fn run(measure: Measure) {
    task_switch(measure);
    task_create(measure);
    message_post(measure, false);
    // The contended case needs a second core, so it has no instruction count.
    if measure == Measure::Time {
        message_post(measure, true);
    }
}
