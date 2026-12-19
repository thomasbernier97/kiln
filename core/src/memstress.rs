//! The program-memory stress test: programs are created on one core, used
//! on a second and ended on a third, on every core at once, over and over.
//!
//! Run with `selftest=memstress seconds=N`. A short version is part of the
//! normal tests; `cargo xtask stress` runs it for five minutes.
//!
//! What it is for: when a program ends, its memory is unmapped and its
//! frames go back to the allocator, to be handed out again at once. That
//! is only safe if every core that used the memory has first forgotten the
//! old mappings. An early version of Kiln freed the frames before the
//! other cores had done so.
//!
//! The relay between three cores is what makes such a mistake show. The
//! core that *uses* a program keeps cached mappings for its memory. The
//! program is then ended on a *different* core. If the using core were not
//! made to forget, the next program given the same addresses would be read
//! through the stale mappings on that core, and its data would be wrong.
//! The test checks:
//!
//! - a new program's memory reads as zero before it is written;
//! - what the creating core wrote is what the using core reads;
//! - what the using core writes reads back there.
//!
//! This was checked by removing the "make other cores forget" step: the
//! test then fails within a second.

use alloc::boxed::Box;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use kiln_rt::runtime::{Error, Instance, TrapKind};

use crate::mail::{self, Message};
use crate::percore::{self, MAX_CORES};
use crate::wasm::{self, CapturingHost};
use crate::{clock, mem, println, task};

type Program = Instance<CapturingHost>;

/// How many values each program holds, and how many programs one core may
/// have on their way round the relay at once.
const VALUES: u64 = 16;
const IN_FLIGHT: u64 = 8;

static STOP: AtomicBool = AtomicBool::new(false);
static WORKERS_RUNNING: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU64 = AtomicU64::new(0);
/// Programs created by each core, and programs of each core's that have
/// been ended (on another core).
static CREATED: [AtomicU64; MAX_CORES] = [const { AtomicU64::new(0) }; MAX_CORES];
static ENDED: [AtomicU64; MAX_CORES] = [const { AtomicU64::new(0) }; MAX_CORES];

fn error(what: &str, tag: u64) {
    if ERRORS.fetch_add(1, Ordering::Relaxed) < 10 {
        let core = percore::current().index;
        println!("kiln: memstress: ERROR on core {core}, program {tag:#x}: {what}");
    }
}

/// Where a program's values live in its 64 KiB of memory. They start at
/// 1024 to stay clear of the text the program keeps at the bottom of its
/// memory, and are spread over several pages.
fn address(tag: u64, k: u64) -> u32 {
    (1024 + (k * 4099 + tag * 8) % 15_000 * 4) as u32
}

/// The value at position `k`, as written at `stage` 1 (creating core) or 2
/// (using core). Never zero.
fn value(tag: u64, k: u64, stage: u64) -> u32 {
    ((tag << 8) ^ (k << 2) ^ stage ^ 0x5a5a_0000) as u32 | 0x8000_0000
}

/// Stage 1, on the creating core: start a program, check its memory is
/// zero, write values, and send it on.
fn create(program: &kiln_rt::runtime::Program, me: usize, round: u64) -> bool {
    let tag = ((me as u64) << 32) | round;
    let Ok(mut instance) = program.start(CapturingHost::default()) else {
        error("could not start", tag);
        return false;
    };
    for k in 0..VALUES {
        if instance.call::<u32, u32>("read_memory", address(tag, k)) != Ok(0) {
            error("new memory was not zero", tag);
            return false;
        }
    }
    for k in 0..VALUES {
        let wanted = value(tag, k, 1);
        if instance.call::<(u32, u32), u32>("store_and_load", (address(tag, k), wanted))
            != Ok(wanted)
        {
            error("a value did not read back on the creating core", tag);
            return false;
        }
    }
    let cores = percore::online_count();
    let pointer = Box::into_raw(Box::new(instance)) as u64;
    send((me + 1) % cores, Message { handler: use_it, a: pointer, b: tag });
    true
}

/// Stage 2, on the next core: check the creator's values arrived, replace
/// them, fault on purpose now and then, and send the program on.
fn use_it(_from: usize, pointer: u64, tag: u64) {
    // SAFETY: the creating core boxed this program and gave it up; only
    // the message carries the pointer.
    let mut instance = unsafe { Box::from_raw(pointer as *mut Program) };
    for k in 0..VALUES {
        if instance.call::<u32, u32>("read_memory", address(tag, k)) != Ok(value(tag, k, 1)) {
            error("the using core did not see what the creating core wrote", tag);
            break;
        }
        let wanted = value(tag, k, 2);
        if instance.call::<(u32, u32), u32>("store_and_load", (address(tag, k), wanted))
            != Ok(wanted)
        {
            error("a value did not read back on the using core", tag);
            break;
        }
    }
    if tag.is_multiple_of(4) {
        let result = instance.call::<u32, u32>("read_memory", 0x7fff_0000);
        if !matches!(result, Err(Error::Trap(TrapKind::MemoryOutOfBounds, _))) {
            error("an out-of-bounds read did not trap", tag);
        }
    }
    let me = percore::current().index;
    let cores = percore::online_count();
    send((me + 1) % cores, Message { handler: end_it, a: Box::into_raw(instance) as u64, b: tag });
}

/// Stage 3, on a third core: end the program. Its memory is unmapped here,
/// while the core that used it still has the mappings cached.
fn end_it(_from: usize, pointer: u64, tag: u64) {
    // SAFETY: as in `use_it`.
    drop(unsafe { Box::from_raw(pointer as *mut Program) });
    ENDED[(tag >> 32) as usize].fetch_add(1, Ordering::Release);
}

/// Posts a message, waiting if the receiver's queue is full.
fn send(to: usize, message: Message) {
    while mail::post(to, message) == Err(mail::PostError::Full) {
        core::hint::spin_loop();
    }
}

/// Runs on each core: starts the task that creates programs there.
fn start_worker(_from: usize, _a: u64, _b: u64) {
    task::spawn(|| {
        let me = percore::current().index;
        match wasm::load_boot_program("first") {
            Ok(program) => {
                let mut round = 0;
                while !STOP.load(Ordering::Acquire) && ERRORS.load(Ordering::Relaxed) == 0 {
                    let in_flight = round - ENDED[me].load(Ordering::Acquire);
                    if in_flight < IN_FLIGHT {
                        if !create(&program, me, round) {
                            break;
                        }
                        CREATED[me].fetch_add(1, Ordering::Relaxed);
                        round += 1;
                    }
                    // Lets this core handle the programs sent to it.
                    task::yield_now();
                }
                // Wait for this core's programs to finish the relay.
                let deadline = clock::now_ns() + 5_000_000_000;
                while ENDED[me].load(Ordering::Acquire) < round && clock::now_ns() < deadline {
                    task::yield_now();
                }
            }
            Err(_) => error("could not load the program", 0),
        }
        WORKERS_RUNNING.fetch_sub(1, Ordering::Release);
    });
}

/// Runs the test for `seconds` and returns true if nothing went wrong.
pub fn run(seconds: u64) -> bool {
    // The test is driven from a task. (This function's own context belongs
    // to the core and would not run again while this core's worker task is
    // busy, so it could never stop the test.)
    static PASSED: AtomicBool = AtomicBool::new(false);
    let driver = task::spawn(move || PASSED.store(drive(seconds), Ordering::Release));
    driver.join();
    PASSED.load(Ordering::Acquire)
}

/// One line saying where memory is, so that growth can be attributed: the
/// shared heap (how big, how much of it free, in how many pieces), page
/// tables, and the address ranges programs use.
fn report_memory(second: u64) {
    let frames = mem::frame_stats();
    let heap = mem::heap_stats();
    let (heap_blocks, heap_largest) = mem::heap_shape();
    let (ranges, high_water) = wasm::range_stats();
    println!(
        "kiln: memstress: memory t={second} used_frames={} heap_total={} heap_free={} \
         heap_blocks={heap_blocks} heap_largest={heap_largest} spare_blocks={} table_frames={} \
         ranges={ranges} \
         range_high_water={high_water}",
        frames.managed_frames - frames.free_frames,
        heap.total_bytes,
        heap.free_bytes,
        mem::spare_block_bytes(),
        mem::table_frames(),
    );
}

fn drive(seconds: u64) -> bool {
    let cores = percore::online_count();
    println!("kiln: memstress: starting, cores={cores} seconds={seconds}");
    let started = clock::now_ns();
    STOP.store(false, Ordering::Release);
    WORKERS_RUNNING.store(cores as u64, Ordering::Release);
    for core in 0..cores {
        mail::post(core, Message { handler: start_worker, a: 0, b: 0 }).expect("posting");
    }

    // After two seconds everything has warmed up (pools filled, page
    // tables made); memory in use should not grow from then on.
    let mut frames_after_warm_up = None;
    let end = started + seconds * 1_000_000_000;
    let mut next_report = started + 60_000_000_000;
    let mut next_memory_report = started + 2_000_000_000;
    while clock::now_ns() < end && ERRORS.load(Ordering::Relaxed) == 0 {
        task::yield_now();
        let now = clock::now_ns();
        if frames_after_warm_up.is_none() && now >= started + 2_000_000_000 {
            frames_after_warm_up = Some(mem::frame_stats().free_frames);
        }
        if now >= next_memory_report {
            report_memory((now - started) / 1_000_000_000);
            next_memory_report += 10_000_000_000;
        }
        if now >= next_report {
            let programs: u64 = ENDED.iter().map(|p| p.load(Ordering::Relaxed)).sum();
            println!(
                "kiln: memstress: {} s, {programs} programs so far",
                (now - started) / 1_000_000_000
            );
            next_report += 60_000_000_000;
        }
    }
    STOP.store(true, Ordering::Release);
    let deadline = clock::now_ns() + 10_000_000_000;
    while WORKERS_RUNNING.load(Ordering::Acquire) > 0 && clock::now_ns() < deadline {
        task::yield_now();
    }
    let still_running = WORKERS_RUNNING.load(Ordering::Acquire);

    let mut total = 0;
    let mut cores_taking_part = 0;
    let mut unfinished = 0;
    for core in 0..cores {
        let created = CREATED[core].load(Ordering::Relaxed);
        let ended = ENDED[core].load(Ordering::Relaxed);
        println!(
            "kiln: memstress: core {core} created {created} programs, {ended} completed the relay"
        );
        total += ended;
        unfinished += created - ended;
        cores_taking_part += usize::from(ended > 0);
    }
    let free_now = mem::frame_stats().free_frames;
    let frames_lost = frames_after_warm_up.map_or(0, |before| before.saturating_sub(free_now));
    let errors = ERRORS.load(Ordering::Relaxed);
    let elapsed = (clock::now_ns() - started) / 1_000_000_000;
    println!(
        "kiln: memstress: done, cores={cores} seconds={elapsed} programs={total} errors={errors} \
         workers_stuck={still_running} unfinished={unfinished} frames_lost={frames_lost}"
    );
    // Memory in use must be level after warm-up. A little movement is
    // normal (each core keeps a small stock of frames and blocks); a whole
    // 2 MiB step of heap growth (512 frames) is not. Before decision 0009
    // this test lost about 1,900 frames in two minutes to fragmentation.
    errors == 0
        && still_running == 0
        && unfinished == 0
        && cores_taking_part == cores
        && frames_lost < 256
}
