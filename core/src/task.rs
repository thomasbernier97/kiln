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
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch::{self, Context};
use crate::mem::stacks::{self, Stack};
use crate::percore::{self, Core};
use crate::sync::queue::{Linked, Queue};

/// How many unused stacks a core keeps ready for new tasks.
const SPARE_STACKS: usize = 16;

struct Shared {
    done: AtomicBool,
    /// Timer ticks that arrived while this task was running. With 1000
    /// ticks a second this is, near enough, milliseconds of running time.
    ticks_running: AtomicU64,
}

/// A way to ask about a task after starting it.
#[derive(Clone)]
pub struct TaskHandle(Arc<Shared>);

impl TaskHandle {
    pub fn is_done(&self) -> bool {
        self.0.done.load(Ordering::Acquire)
    }

    /// How long the task has run so far, in timer ticks (1000 a second).
    /// It is measured by sampling: each tick is charged to whichever task
    /// it interrupts.
    pub fn ticks_running(&self) -> u64 {
        self.0.ticks_running.load(Ordering::Relaxed)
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
    /// The task behind this one in the run queue.
    next: *mut Task,
    context: Context,
    stack: Stack,
    entry: Option<Box<dyn FnOnce() + Send + 'static>>,
    shared: Arc<Shared>,
    /// The runtime's per-thread values while this task is not running.
    runtime_slots: [*mut u8; 2],
}

// SAFETY: `link` always returns the `next` field, which only the run
// queue touches.
unsafe impl Linked for Task {
    fn link(&mut self) -> &mut *mut Self {
        &mut self.next
    }
}

/// One core's tasks.
pub struct Scheduler {
    /// The running task, or `None` while the core's own context runs.
    current: Option<Box<Task>>,
    ready: Queue<Task>,
    /// The core's own context, saved while a task runs.
    home: Context,
    home_runtime_slots: [*mut u8; 2],
    /// A task that has finished but whose stack was still in use at the
    /// moment of the switch away from it. Cleared by whoever runs next.
    finished: Option<Box<Task>>,
    spare_stacks: Vec<Stack>,
    switches: u64,
}

impl Scheduler {
    pub const fn new() -> Self {
        Self {
            current: None,
            ready: Queue::new(),
            home: Context::empty(),
            home_runtime_slots: [core::ptr::null_mut(); 2],
            finished: None,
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
#[expect(clippy::mut_from_ref, reason = "interior mutability with the contract documented above")]
unsafe fn scheduler(core: &Core) -> &mut Scheduler {
    // SAFETY: only the owning core touches its scheduler, and only from
    // task context, so with the caller's promise there is one reference at
    // a time.
    unsafe { &mut *core.scheduler.get() }
}

/// Tells the timer interrupt which task future ticks belong to.
///
/// The pointer is into the task's shared state, which lives at least as
/// long as the task. It is always replaced here, at the switch away from a
/// task, before that task can be cleaned up.
fn charge_ticks_to(core: &Core, task: Option<&Task>) {
    let counter = match task {
        Some(task) => &raw const task.shared.ticks_running,
        None => core::ptr::null(),
    };
    core.running_task_ticks.store(counter.cast_mut(), Ordering::Relaxed);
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
    let stack = spare.or_else(stacks::alloc).expect("no memory for a task's stack");
    spawn_on_stack(stack, entry)
}

fn spawn_on_stack(stack: Stack, entry: impl FnOnce() + Send + 'static) -> TaskHandle {
    let core = percore::current();
    let shared =
        Arc::new(Shared { done: AtomicBool::new(false), ticks_running: AtomicU64::new(0) });
    // SAFETY: the stack is unused: it is either new or was handed back by
    // a finished task, so its top is free for the initial frame.
    let context = unsafe { arch::prepare(stack.top(), task_entry) };
    let task = Box::new(Task {
        next: core::ptr::null_mut(),
        context,
        stack,
        entry: Some(Box::new(entry)),
        shared: shared.clone(),
        runtime_slots: [core::ptr::null_mut(); 2],
    });
    // SAFETY: nothing else runs while the reference is held.
    unsafe { scheduler(core) }.ready.push_back(task);
    TaskHandle(shared)
}

/// Like [`spawn`], but always maps a brand-new stack instead of reusing
/// one. For measuring what that costs.
pub fn spawn_with_new_stack(entry: impl FnOnce() + Send + 'static) -> TaskHandle {
    let stack = stacks::alloc_new().expect("no memory for a task's stack");
    spawn_on_stack(stack, entry)
}

/// Removes and returns this core's spare stacks. For benchmarks.
pub fn take_spare_stacks() -> Vec<Stack> {
    // SAFETY: a single access; nothing else runs meanwhile.
    core::mem::take(&mut unsafe { scheduler(percore::current()) }.spare_stacks)
}

/// Undoes [`take_spare_stacks`].
pub fn give_back_spare_stacks(mut stacks: Vec<Stack>) {
    // SAFETY: a single access; nothing else runs meanwhile.
    unsafe { scheduler(percore::current()) }.spare_stacks.append(&mut stacks);
}

/// Lets the next ready task on this core run. Returns when this context is
/// switched back to. Returns `false`, without switching, if no other task
/// is ready.
pub fn yield_now() -> bool {
    let core = percore::current();
    // One read of a flag when nothing is waiting.
    crate::mail::deliver();
    // SAFETY: the reference is not used after `switch`, and nothing called
    // while it is held reaches the scheduler.
    let scheduler = unsafe { scheduler(core) };
    let Some(mut next) = scheduler.ready.pop_front() else {
        return false;
    };

    let from: *mut Context = match scheduler.current.take() {
        Some(mut previous) => {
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
    scheduler.switches += 1;
    load_runtime_slots(core, next.runtime_slots);
    charge_ticks_to(core, Some(&next));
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
    let entry = unsafe { scheduler(core) }.current.as_mut().and_then(|task| task.entry.take());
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
    scheduler.switches += 1;
    // The task cannot free its own stack while standing on it. It parks
    // itself here; whoever runs next cleans it up (see `after_switch`).
    let from = &raw mut previous.context;
    scheduler.finished = Some(previous);

    let to: *const Context = match scheduler.ready.pop_front() {
        Some(mut next) => {
            load_runtime_slots(core, next.runtime_slots);
            charge_ticks_to(core, Some(&next));
            let context = &raw mut next.context;
            scheduler.current = Some(next);
            context
        }
        None => {
            load_runtime_slots(core, scheduler.home_runtime_slots);
            charge_ticks_to(core, None);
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

/// How long an idle core keeps looking for work before it goes to sleep,
/// in nanoseconds. Waking a sleeping core takes an interrupt, which costs
/// far more than a short wait; so if work tends to arrive soon after the
/// last piece finished, waiting briefly is a clear win. See
/// docs/status.md for the measurements behind the default.
static IDLE_WAIT_NS: AtomicU64 = AtomicU64::new(DEFAULT_IDLE_WAIT_NS);
pub const DEFAULT_IDLE_WAIT_NS: u64 = 20_000;

/// Changes how long idle cores wait before sleeping. Zero means sleep at
/// once.
pub fn set_idle_wait_ns(nanoseconds: u64) {
    IDLE_WAIT_NS.store(nanoseconds, Ordering::Relaxed);
}

/// How many ready-to-use stacks a core keeps topped up while idle, so that
/// starting a task rarely has to map a new one.
const READY_STACKS: usize = 4;

/// Makes sure this core has its ready stacks. Called when a core starts.
pub fn prepare_ready_stacks() {
    while top_up_ready_stacks() {}
}

/// Maps one more ready stack if this core has fewer than it should.
/// Returns true if it did.
fn top_up_ready_stacks() -> bool {
    let core = percore::current();
    // SAFETY: a single read; nothing else runs meanwhile.
    if unsafe { scheduler(core) }.spare_stacks.len() >= READY_STACKS {
        return false;
    }
    let Some(stack) = stacks::alloc() else { return false };
    // SAFETY: as above; `stacks::alloc` does not reach the scheduler.
    unsafe { scheduler(core) }.spare_stacks.push(stack);
    true
}

/// One step of what a core does when it has nothing else to do: handle
/// messages and run a ready task if there is one; otherwise top up its
/// ready stacks, wait briefly in case work arrives, and then sleep until
/// the next interrupt.
pub fn idle_once() {
    crate::mail::deliver();
    if yield_now() {
        return;
    }
    if top_up_ready_stacks() {
        return;
    }
    let core = percore::current();

    // Wait briefly, watching the inbox flag (one memory read per look).
    let wait = IDLE_WAIT_NS.load(Ordering::Relaxed);
    if wait > 0 {
        let Some(inbox) = core.inbox() else { return };
        let end = arch::timestamp() + crate::clock::rate().ns_to_ticks(wait);
        while arch::timestamp() < end {
            if inbox.pending() {
                return;
            }
            core::hint::spin_loop();
        }
    }

    // Nothing came. Sleep until an interrupt, unless a message arrived in
    // the meantime. Announcing sleep first and checking second means a
    // sender either sees the announcement (and sends a wake-up interrupt)
    // or its message is seen by the check.
    let interrupts_were_on = arch::interrupts_enabled();
    arch::disable_interrupts();
    core.for_others.sleeping.store(true, Ordering::SeqCst);
    if crate::mail::waiting() {
        core.for_others.sleeping.store(false, Ordering::SeqCst);
    } else {
        // Enables interrupts and stops until one arrives.
        arch::wait_for_interrupt();
        core.for_others.sleeping.store(false, Ordering::SeqCst);
    }
    if interrupts_were_on {
        arch::enable_interrupts();
    } else {
        arch::disable_interrupts();
    }
}

/// What a core does for ever once it is set up: [`idle_once`], repeated.
pub fn run_core() -> ! {
    loop {
        idle_once();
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
