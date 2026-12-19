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
static KEEP_DRAINING: AtomicBool = AtomicBool::new(false);
static BUSY_STOP: AtomicBool = AtomicBool::new(false);
static BUSY_RUNNING: AtomicBool = AtomicBool::new(false);

fn count_message(_from: usize, _a: u64, _b: u64) {
    HANDLED.fetch_add(1, Ordering::Relaxed);
}

/// Runs on the receiving core: starts a task there that does nothing but
/// empty the inbox, as fast as it can.
fn drain_constantly(_from: usize, _a: u64, _b: u64) {
    task::spawn(|| {
        while KEEP_DRAINING.load(Ordering::Relaxed) {
            mail::deliver();
            core::hint::spin_loop();
        }
    });
}

/// Runs on the receiving core: starts a program there that computes
/// without pause until told to stop. This is the hardest kind of busy core
/// to get a message to: it never calls into the core of its own accord.
fn start_busy_program(_from: usize, _a: u64, _b: u64) {
    task::spawn(|| {
        let program = crate::wasm::load_boot_program("first").expect("loading");
        let host = crate::wasm::StoppableHost::new(&BUSY_STOP);
        let mut instance = program.start(host).expect("starting");
        BUSY_RUNNING.store(true, Ordering::Release);
        let _ = instance.call::<(), ()>("spin_forever", ());
        BUSY_RUNNING.store(false, Ordering::Release);
    });
}

/// Makes core `to` busy with a program, and waits until it is.
fn make_busy(to: usize) {
    BUSY_STOP.store(false, Ordering::Release);
    mail::post(to, Message { handler: start_busy_program, a: 0, b: 0 }).expect("posting");
    while !BUSY_RUNNING.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    clock::spin_for_ns(2_000_000);
}

/// Stops the program started by [`make_busy`], and waits until it has.
fn stop_busy() {
    BUSY_STOP.store(true, Ordering::Release);
    while BUSY_RUNNING.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
}

/// Posting a message to another core.
///
/// Two cases are reported. In the normal one the receiver is busy running
/// a program, and takes its messages when the program's time slice ends.
/// In the "contended" one the receiver does nothing but empty its inbox,
/// as fast as the sender fills it, so the two cores fight over the same
/// cache lines on every message; this is the worst case for the sender.
/// (An idle core that is waiting briefly before it sleeps behaves this
/// way.)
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

    if to != me && contended {
        KEEP_DRAINING.store(true, Ordering::Relaxed);
        mail::post(to, Message { handler: drain_constantly, a: 0, b: 0 }).expect("posting");
        clock::spin_for_ns(3_000_000);
    } else if to != me {
        make_busy(to);
    }

    let one_burst = || {
        let before = HANDLED.load(Ordering::Relaxed);
        let ticks = arch::without_interrupts(|| {
            let start = arch::timestamp();
            for _ in 0..BURST {
                // Built here, from constants, so that the loop measures the
                // post and not the copying of a message kept elsewhere.
                let message = Message { handler: count_message, a: 0, b: 0 };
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
    if to != me && contended {
        KEEP_DRAINING.store(false, Ordering::Relaxed);
        clock::spin_for_ns(3_000_000);
    } else if to != me {
        stop_busy();
    }
    let name = if contended { "message_post_contended" } else { "message_post" };
    report(name, measure, ticks, bursts * BURST);
}

/// Creating a task when the core has no spare stack, so a new 1 MiB stack
/// has to be found and mapped. Reported in nanoseconds.
fn task_create_new_stack() {
    const TASKS: usize = 8;
    // Put this core's spare stacks aside so every task needs a new one.
    let aside = task::take_spare_stacks();
    let mut handles = Vec::with_capacity(TASKS);
    let ticks = {
        let start = arch::timestamp();
        for _ in 0..TASKS {
            handles.push(task::spawn_with_new_stack(|| {}));
        }
        arch::timestamp() - start
    };
    handles.drain(..).for_each(|handle| handle.join());
    task::give_back_spare_stacks(aside);
    let nanoseconds = clock::rate().ticks_to_ns(ticks) / TASKS as u64;
    println!("bench: task_create_new_stack {nanoseconds} ns");
}

static DELAYS: crate::sync::SpinLock<Vec<u64>> = crate::sync::SpinLock::new(Vec::new());

/// Runs on the receiving core: records how long the message took to be
/// handled. `posted_at` is the sender's time-stamp counter reading.
fn record_delay(_from: usize, posted_at: u64, _b: u64) {
    let delay = arch::timestamp().saturating_sub(posted_at);
    DELAYS.lock().push(delay);
    HANDLED.fetch_add(1, Ordering::Release);
}

/// The delay from posting a message to a busy core until its handler runs
/// there. The receiving core is running a program that never yields by
/// itself. Reports the median and the longest of many samples.
fn message_delay(urgent: bool) {
    const SAMPLES: usize = 200;
    if percore::online_count() < 2 {
        return;
    }
    let to = (percore::current().index + 1) % percore::online_count();
    make_busy(to);

    DELAYS.lock().clear();
    for sample in 0..SAMPLES as u64 {
        // Vary the moment within the receiver's time slice.
        clock::spin_for_ns(100_000 + sample * 7_919 % 900_000);
        let before = HANDLED.load(Ordering::Acquire);
        let message = Message { handler: record_delay, a: arch::timestamp(), b: 0 };
        if urgent {
            mail::post_urgent(to, message).expect("posting");
        } else {
            mail::post(to, message).expect("posting");
        }
        while HANDLED.load(Ordering::Acquire) == before {
            core::hint::spin_loop();
        }
    }
    stop_busy();

    let mut delays = core::mem::take(&mut *DELAYS.lock());
    delays.sort();
    let rate = clock::rate();
    let name = if urgent { "message_delay_urgent" } else { "message_delay_normal" };
    println!("bench: {name}_median {} ns", rate.ticks_to_ns(delays[delays.len() / 2]));
    println!("bench: {name}_longest {} ns", rate.ticks_to_ns(delays[delays.len() - 1]));
}

pub fn run(measure: Measure) {
    task_switch(measure);
    task_create(measure);
    message_post(measure, false);
    // The rest need a second core or real time, so they have no
    // instruction counts.
    if measure == Measure::Time {
        message_post(measure, true);
        message_delay(false);
        message_delay(true);
        task_create_new_stack();
    }
}
