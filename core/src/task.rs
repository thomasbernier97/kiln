//! Tasks and the per-core scheduler.
//!
//! A task is a thread of execution with its own stack. Each CPU core has
//! its own scheduler and its own tasks; a task never moves to another core.
//!
//! Scheduling is cooperative. A task runs until it calls [`yield_now`] or
//! finishes. Nothing ever takes the CPU away from a task: the timer
//! interrupt only advances a counter, and compiled programs check that
//! counter themselves and yield when their time slice is over.
//!
//! Besides its tasks, each core has the context it started in (running on
//! the core's own stack). It runs whenever no task is ready.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{self, Context};
use crate::mem::stacks::{self, Stack};
use crate::percore::{self, Core};

/// How many unused stacks a core keeps ready for new tasks.
const SPARE_STACKS: usize = 16;

struct Shared {
    done: AtomicBool,
    /// Time-stamp counter ticks this task has spent running.
    cpu_ticks: AtomicU64,
}

/// A way to ask about a task after starting it.
#[derive(Clone)]
pub struct TaskHandle(Arc<Shared>);

impl TaskHandle {
    pub fn is_done(&self) -> bool {
        self.0.done.load(Ordering::Acquire)
    }

    /// How long the task has run so far, in time-stamp counter ticks.
    pub fn cpu_ticks(&self) -> u64 {
        self.0.cpu_ticks.load(Ordering::Relaxed)
    }

    /// Runs other tasks until this one has finished.
    pub fn join(&self) {
        while !self.is_done() {
            if !yield_now() {
                core::hint::spin_loop();
            }
        }
    }
}

struct Task {
    context: Context,
    stack: Stack,
    entry: Option<Box<dyn FnOnce() + Send + 'static>>,
    shared: Arc<Shared>,
    /// The runtime's per-thread values while this task is not running.
    runtime_slots: [*mut u8; 2],
}

/// One core's tasks.
pub struct Scheduler {
    /// The running task, or `None` while the core's own context runs.
    current: Option<Box<Task>>,
    ready: VecDeque<Box<Task>>,
    /// The core's own context, saved while a task runs.
    home: Context,
    home_runtime_slots: [*mut u8; 2],
    /// A task that has finished but whose stack was still in use at the
    /// moment of the switch away from it. Cleared by whoever runs next.
    finished: Option<Box<Task>>,
    /// When the running task was switched to.
    switched_at: u64,
    spare_stacks: Vec<Stack>,
    switches: u64,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self {
            current: None,
            ready: VecDeque::new(),
            home: Context::empty(),
            home_runtime_slots: [core::ptr::null_mut(); 2],
            finished: None,
            switched_at: 0,
            spare_stacks: Vec::new(),
            switches: 0,
        }
    }
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

/// This core's scheduler.
///
/// # Safety
/// The returned reference must not be held across a task switch or a call
/// that may reach the scheduler again (such as [`spawn`] or [`yield_now`]).
/// Only task context may call this, never an interrupt handler.
#[expect(
    clippy::mut_from_ref,
    reason = "interior mutability with the contract documented above"
)]
unsafe fn scheduler(core: &Core) -> &mut Scheduler {
    // SAFETY: only the owning core touches its scheduler, and only from
    // task context, so with the caller's promise there is one reference at
    // a time.
    unsafe { &mut *core.scheduler.get() }
}

fn load_runtime_slots(core: &Core, slots: [*mut u8; 2]) {
    core.runtime_slots[0].set(slots[0]);
    core.runtime_slots[1].set(slots[1]);
}

fn save_runtime_slots(core: &Core) -> [*mut u8; 2] {
    [core.runtime_slots[0].get(), core.runtime_slots[1].get()]
}

/// Starts a new task on this core. It first runs when the current task
/// yields or finishes.
pub fn spawn(entry: impl FnOnce() + Send + 'static) -> TaskHandle {
    let core = percore::current();
    // SAFETY: the reference is dropped before anything else can reach the
    // scheduler (`stacks::alloc` does not).
    let spare = unsafe { scheduler(core) }.spare_stacks.pop();
    let stack = spare
        .or_else(stacks::alloc)
        .expect("no memory for a task's stack");
    let shared = Arc::new(Shared {
        done: AtomicBool::new(false),
        cpu_ticks: AtomicU64::new(0),
    });
    // SAFETY: the stack is unused: it is either new or was handed back by
    // a finished task, so its top is free for the initial frame.
    let context = unsafe { arch::prepare(stack.top(), task_entry) };
    let task = Box::new(Task {
        context,
        stack,
        entry: Some(Box::new(entry)),
        shared: shared.clone(),
        runtime_slots: [core::ptr::null_mut(); 2],
    });
    // SAFETY: as above; nothing else runs while the reference is held.
    unsafe { scheduler(core) }.ready.push_back(task);
    TaskHandle(shared)
}

/// Lets the next ready task on this core run. Returns when this context is
/// switched back to. Returns `false`, without switching, if no other task
/// is ready.
pub fn yield_now() -> bool {
    crate::mail::deliver();
    let core = percore::current();
    // SAFETY: the reference is not used after `switch`, and nothing called
    // while it is held reaches the scheduler.
    let scheduler = unsafe { scheduler(core) };
    let Some(mut next) = scheduler.ready.pop_front() else {
        return false;
    };

    let now = arch::timestamp();
    let from: *mut Context = match scheduler.current.take() {
        Some(mut previous) => {
            previous
                .shared
                .cpu_ticks
                .fetch_add(now - scheduler.switched_at, Ordering::Relaxed);
            previous.runtime_slots = save_runtime_slots(core);
            // The task is boxed, so this pointer stays valid when the box
            // moves into the queue.
            let context = &raw mut previous.context;
            scheduler.ready.push_back(previous);
            context
        }
        None => {
            scheduler.home_runtime_slots = save_runtime_slots(core);
            &raw mut scheduler.home
        }
    };
    scheduler.switched_at = now;
    scheduler.switches += 1;
    load_runtime_slots(core, next.runtime_slots);
    let to: *const Context = &raw mut next.context;
    scheduler.current = Some(next);

    // SAFETY: `to` belongs to a task that is not running: it was made by
    // `prepare` or saved by an earlier switch, and its stack is intact
    // because only the task itself uses it. `from` points into a boxed
    // task now in the queue, or into this core's scheduler; both outlive
    // the switch.
    unsafe { arch::switch(from, to) };
    after_switch();
    true
}

/// Runs right after any switch, in the context that was switched to.
fn after_switch() {
    let core = percore::current();
    // SAFETY: the reference is dropped before `retire` is called.
    let finished = unsafe { scheduler(core) }.finished.take();
    if let Some(task) = finished {
        retire(core, *task);
    }
}

/// Cleans up a task that has finished and is no longer on its stack.
fn retire(core: &Core, task: Task) {
    let Task { stack, shared, .. } = task;
    // SAFETY: nothing else reaches the scheduler while the reference is
    // held.
    let scheduler = unsafe { scheduler(core) };
    if scheduler.spare_stacks.len() < SPARE_STACKS {
        scheduler.spare_stacks.push(stack);
    } else {
        // SAFETY: the task has finished and been switched away from, so
        // nothing is running on its stack.
        unsafe { stacks::free(stack) };
    }
    shared.done.store(true, Ordering::Release);
}

/// Where every new task starts.
extern "C" fn task_entry() -> ! {
    after_switch();
    let core = percore::current();
    // SAFETY: the reference is dropped before the task's code runs.
    let entry = unsafe { scheduler(core) }
        .current
        .as_mut()
        .and_then(|task| task.entry.take());
    let entry = entry.expect("a new task has something to run");
    entry();
    finish_current()
}

/// Ends the running task and switches to the next one, or to the core's
/// own context if none is ready.
fn finish_current() -> ! {
    let core = percore::current();
    // SAFETY: the reference is not used after `switch`.
    let scheduler = unsafe { scheduler(core) };
    let mut previous = scheduler.current.take().expect("a task is running");
    let now = arch::timestamp();
    previous
        .shared
        .cpu_ticks
        .fetch_add(now - scheduler.switched_at, Ordering::Relaxed);
    scheduler.switched_at = now;
    scheduler.switches += 1;
    // The task cannot free its own stack while standing on it. It parks
    // itself here; whoever runs next cleans it up (see `after_switch`).
    let from = &raw mut previous.context;
    scheduler.finished = Some(previous);

    let to: *const Context = match scheduler.ready.pop_front() {
        Some(mut next) => {
            load_runtime_slots(core, next.runtime_slots);
            let context = &raw mut next.context;
            scheduler.current = Some(next);
            context
        }
        None => {
            load_runtime_slots(core, scheduler.home_runtime_slots);
            &raw const scheduler.home
        }
    };
    // SAFETY: as in `yield_now`. `from` is written once and never switched
    // back to.
    unsafe { arch::switch(from, to) };
    unreachable!("a finished task was switched back to")
}

/// The number of task switches this core has made.
pub fn switch_count() -> u64 {
    // SAFETY: a single read; nothing else runs meanwhile.
    unsafe { scheduler(percore::current()) }.switches
}

/// What a core does when it has nothing else to do: run tasks as they
/// appear, deliver messages, and sleep in between. Never returns.
pub fn run_core() -> ! {
    let core = percore::current();
    loop {
        if yield_now() {
            continue;
        }
        // Nothing to run. Sleep until an interrupt, unless a message
        // arrived in the meantime. Announcing sleep first and checking
        // second means a sender either sees the announcement (and sends a
        // wake-up interrupt) or its message is seen by the check.
        arch::disable_interrupts();
        core.sleeping.store(true, Ordering::SeqCst);
        if crate::mail::waiting() {
            core.sleeping.store(false, Ordering::SeqCst);
            arch::enable_interrupts();
            continue;
        }
        arch::wait_for_interrupt();
        core.sleeping.store(false, Ordering::SeqCst);
    }
}

#[cfg(target_os = "none")]
mod tests {
    use alloc::vec::Vec;
    use core::arch::asm;
    use core::sync::atomic::AtomicUsize;

    use super::*;
    use crate::sync::SpinLock;

    crate::core_test! {
        fn a_task_runs_and_finishes() {
            static RAN: AtomicBool = AtomicBool::new(false);
            let task = spawn(|| RAN.store(true, Ordering::SeqCst));
            assert!(!task.is_done());
            task.join();
            assert!(RAN.load(Ordering::SeqCst));
            assert!(!yield_now(), "nothing should be left to run");
        }
    }

    crate::core_test! {
        fn tasks_take_turns_in_order() {
            static LOG: SpinLock<Vec<(u8, u8)>> = SpinLock::new(Vec::new());
            LOG.lock().clear();
            let tasks: Vec<TaskHandle> = (0..3u8)
                .map(|id| {
                    spawn(move || {
                        for step in 0..3u8 {
                            LOG.lock().push((id, step));
                            yield_now();
                        }
                    })
                })
                .collect();
            tasks.iter().for_each(TaskHandle::join);
            let expected: Vec<(u8, u8)> =
                (0..3u8).flat_map(|step| (0..3u8).map(move |id| (id, step))).collect();
            assert_eq!(*LOG.lock(), expected);
        }
    }

    crate::core_test! {
        fn each_task_has_its_own_guarded_stack() {
            static STACKS: SpinLock<Vec<u64>> = SpinLock::new(Vec::new());
            STACKS.lock().clear();
            let home = arch::stack_pointer();
            let tasks: Vec<TaskHandle> = (0..4)
                .map(|_| {
                    spawn(|| {
                        STACKS.lock().push(arch::stack_pointer());
                        yield_now();
                    })
                })
                .collect();
            tasks.iter().for_each(TaskHandle::join);

            let megabyte = |address: u64| address >> 20;
            let mut seen: Vec<u64> = STACKS.lock().iter().map(|sp| megabyte(*sp)).collect();
            seen.push(megabyte(home));
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), 5, "four tasks and the core each on a different stack");
            for sp in STACKS.lock().iter() {
                // The megabyte below each stack is its guard zone.
                assert!(stacks::in_guard(sp - stacks::STACK_SIZE));
                assert!(!stacks::in_guard(*sp));
            }
        }
    }

    crate::core_test! {
        fn many_tasks_can_be_created_and_their_stacks_reused() {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            COUNT.store(0, Ordering::SeqCst);
            let before = crate::mem::frame_stats();
            // Warm up, so stacks made for earlier tests and this one exist.
            for _ in 0..2 {
                let tasks: Vec<TaskHandle> =
                    (0..8).map(|_| spawn(|| { COUNT.fetch_add(1, Ordering::SeqCst); })).collect();
                tasks.iter().for_each(TaskHandle::join);
            }
            let warm = crate::mem::frame_stats();
            for _ in 0..200 {
                let tasks: Vec<TaskHandle> =
                    (0..8).map(|_| spawn(|| { COUNT.fetch_add(1, Ordering::SeqCst); })).collect();
                tasks.iter().for_each(TaskHandle::join);
            }
            assert_eq!(COUNT.load(Ordering::SeqCst), 1616);
            // 1600 more tasks used no more physical memory.
            assert_eq!(crate::mem::frame_stats(), warm);
            assert!(before.free_frames >= warm.free_frames);
        }
    }

    /// Reads the control part of the SSE control-and-status register: the
    /// rounding mode and exception masks. The low six bits are status
    /// flags that record what past calculations did (for example "a result
    /// was rounded"); they are not settings, so they are left out.
    fn mxcsr() -> u32 {
        const STATUS_FLAGS: u32 = 0x3f;
        raw_mxcsr() & !STATUS_FLAGS
    }

    fn raw_mxcsr() -> u32 {
        let mut value = 0u32;
        // SAFETY: stores the register into a local variable.
        unsafe { asm!("stmxcsr [{}]", in(reg) &mut value, options(nostack, preserves_flags)) };
        value
    }

    fn set_mxcsr(value: u32) {
        // SAFETY: loads a valid control value (only rounding-mode bits
        // differ from the default).
        unsafe {
            asm!("ldmxcsr [{}]", in(reg) &value, options(nostack, preserves_flags, readonly))
        };
    }

    crate::core_test! {
        fn floating_point_control_settings_are_per_task() {
            // Each task picks a different rounding mode and checks, across
            // many switches, that it still has its own.
            const DEFAULT: u32 = 0x1f80;
            static WRONG: AtomicUsize = AtomicUsize::new(0);
            WRONG.store(0, Ordering::SeqCst);
            let tasks: Vec<TaskHandle> = [0x0000u32, 0x2000, 0x4000, 0x6000]
                .into_iter()
                .map(|rounding| {
                    spawn(move || {
                        if mxcsr() != DEFAULT {
                            WRONG.fetch_add(1, Ordering::SeqCst);
                        }
                        set_mxcsr(DEFAULT | rounding);
                        for _ in 0..500 {
                            yield_now();
                            if mxcsr() != DEFAULT | rounding {
                                WRONG.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                    })
                })
                .collect();
            tasks.iter().for_each(TaskHandle::join);
            assert_eq!(WRONG.load(Ordering::SeqCst), 0);
            assert_eq!(mxcsr(), DEFAULT, "the core's own setting was disturbed");
        }
    }
}
