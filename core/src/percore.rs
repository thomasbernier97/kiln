//! Data each CPU core keeps for itself.
//!
//! Every core has one [`Core`]. The CPU's GS register points at it, so
//! finding "my core's data" is a single instruction. Most fields are used
//! only by the core that owns them and need no locking: tasks never move
//! between cores, and interrupt handlers touch only the atomic fields.

use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::arch;
use crate::sync::OwnLine;
use crate::task::Scheduler;

pub const MAX_CORES: usize = 64;

/// How many single frames a core keeps for itself at most.
pub const FRAME_CACHE_SIZE: usize = 64;

/// How often each core's timer interrupts. One tick is one time slice.
pub const TICKS_PER_SECOND: u64 = 1000;

/// The few fields of a core that other cores read when they send it a
/// message. They change rarely and have a cache line to themselves, so
/// posting a message is not slowed by the receiving core's busy fields.
pub struct ForOthers {
    /// True while the core is stopped waiting for an interrupt.
    pub sleeping: AtomicBool,
    /// The hardware's identifier for this core.
    pub apic_id: AtomicU32,
    /// Messages from other cores. Set once, before the core is used.
    inbox: AtomicPtr<crate::mail::Inbox>,
}

#[repr(C)]
pub struct Core {
    /// This structure's own address. Must be the first field: the CPU reads
    /// it through GS to find the structure.
    self_address: AtomicUsize,
    /// 0 for the core that booted the machine, then 1, 2, ...
    pub index: usize,
    pub for_others: OwnLine<ForOthers>,
    /// Timer interrupts seen by this core.
    pub ticks: AtomicU64,
    /// Where the timer interrupt records that a tick went to the running
    /// task: that task's counter, or null when no task is running. This is
    /// how tasks' running time is measured, without reading the clock on
    /// every task switch.
    pub running_task_ticks: AtomicPtr<AtomicU64>,
    /// The tick at which this core last looked at its inbox while busy.
    pub mail_checked_at: Cell<u64>,
    /// The runtime's two per-thread values for whatever is running on this
    /// core now. Saved and restored when tasks switch.
    pub runtime_slots: [Cell<*mut u8>; 2],
    /// This core's tasks. Only this core touches it.
    pub scheduler: UnsafeCell<Scheduler>,
    /// This core's pools of small heap blocks. Only this core touches it.
    pub heap_pools: UnsafeCell<crate::mem::pool::Pools>,
    /// This core's stock of single frames of physical memory. Only this
    /// core touches the frames; any core may read the count.
    pub frame_cache: UnsafeCell<[u64; FRAME_CACHE_SIZE]>,
    pub frames_cached: AtomicUsize,
}

// SAFETY: fields that are not atomic (`mail_checked_at`, `runtime_slots`,
// `scheduler`,
// `heap_pools`, `frame_cache`) are only ever accessed by the core that
// owns the structure, from task context; interrupt handlers and other
// cores use the atomic fields only.
unsafe impl Sync for Core {}

impl Core {
    pub const fn new(index: usize) -> Self {
        Self {
            self_address: AtomicUsize::new(0),
            index,
            for_others: OwnLine(ForOthers {
                sleeping: AtomicBool::new(false),
                apic_id: AtomicU32::new(0),
                inbox: AtomicPtr::new(core::ptr::null_mut()),
            }),
            ticks: AtomicU64::new(0),
            running_task_ticks: AtomicPtr::new(core::ptr::null_mut()),
            mail_checked_at: Cell::new(0),
            runtime_slots: [Cell::new(core::ptr::null_mut()), Cell::new(core::ptr::null_mut())],
            scheduler: UnsafeCell::new(Scheduler::new()),
            heap_pools: UnsafeCell::new(crate::mem::pool::Pools::new()),
            frame_cache: UnsafeCell::new([0; FRAME_CACHE_SIZE]),
            frames_cached: AtomicUsize::new(0),
        }
    }

    pub fn inbox(&self) -> Option<&'static crate::mail::Inbox> {
        // SAFETY: a non-null pointer was stored by `set_inbox` from a
        // `'static` reference.
        unsafe { self.for_others.inbox.load(Ordering::Acquire).as_ref() }
    }

    pub fn set_inbox(&self, inbox: &'static crate::mail::Inbox) {
        self.for_others.inbox.store(inbox as *const _ as *mut _, Ordering::Release);
    }
}

static BOOT_CORE: Core = Core::new(0);
static CORES: [AtomicPtr<Core>; MAX_CORES] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; MAX_CORES];
static ONLINE: AtomicUsize = AtomicUsize::new(0);

/// Makes `core` the data of the CPU core running this code.
///
/// # Safety
/// Must be called once per CPU core, on that core, with a `core` no other
/// CPU uses.
pub unsafe fn install(core: &'static Core) {
    let address = core as *const Core as usize;
    core.self_address.store(address, Ordering::Relaxed);
    // SAFETY: `core` is `'static` and begins with a word holding its own
    // address, as required.
    unsafe { arch::set_core_pointer(address) };
    CORES[core.index].store(address as *mut Core, Ordering::Release);
}

/// Sets up the data of the core that booted the machine.
///
/// # Safety
/// Must be called once, early, on the boot core.
pub unsafe fn install_boot_core() {
    // SAFETY: passed on from the caller.
    unsafe { install(&BOOT_CORE) };
}

/// Marks this core as up and running.
pub fn mark_online() {
    ONLINE.fetch_add(1, Ordering::SeqCst);
}

/// The number of cores that are up and running.
pub fn online_count() -> usize {
    ONLINE.load(Ordering::SeqCst)
}

/// The data of the core running this code.
#[inline]
pub fn current() -> &'static Core {
    // SAFETY: `install` pointed GS at a `'static` `Core`.
    unsafe { &*(arch::core_pointer() as *const Core) }
}

/// The data of core number `index`, if that core has been set up.
pub fn get(index: usize) -> Option<&'static Core> {
    let pointer = CORES.get(index)?.load(Ordering::Acquire);
    // SAFETY: non-null entries were stored by `install` from `'static`
    // references.
    unsafe { pointer.as_ref() }
}

/// Called from the timer interrupt. It only counts: interrupts never
/// switch tasks. Compiled programs notice the advancing count at their
/// next check and give up the CPU themselves.
pub fn on_timer_tick() {
    let core = current();
    core.ticks.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the scheduler only ever stores null or a pointer to a
    // counter inside a task's shared state, and replaces it before that
    // task can be freed (see `task`).
    if let Some(counter) = unsafe { core.running_task_ticks.load(Ordering::Relaxed).as_ref() } {
        counter.fetch_add(1, Ordering::Relaxed);
    }
    // One core advances the count that programs watch, so that a time
    // slice is one tick long however many cores there are.
    if core.index == 0 {
        crate::wasm::on_tick();
    }
}

/// False when the core was started for instruction counting. QEMU's
/// instruction-counting mode cannot read the timer's count (it stops with
/// "Bad icount read"), and the counted benchmarks run with interrupts off
/// anyway, so in that mode the timer is simply not started.
static TIMER_WANTED: AtomicBool = AtomicBool::new(true);

/// Chooses whether cores start their timers. Call before any core calls
/// [`start_interrupts`].
pub fn set_timer_wanted(wanted: bool) {
    TIMER_WANTED.store(wanted, Ordering::Relaxed);
}

/// Switches on this core's interrupt controller and timer, and starts
/// accepting interrupts.
pub fn start_interrupts() {
    let core = current();
    core.for_others.apic_id.store(arch::init_interrupt_controller(), Ordering::Relaxed);
    if TIMER_WANTED.load(Ordering::Relaxed) {
        arch::start_timer(TICKS_PER_SECOND);
    }
    arch::enable_interrupts();
}

crate::core_test! {
    fn each_core_finds_its_own_data() {
        let core = current();
        assert_eq!(core.index, 0);
        assert!(core::ptr::eq(core, get(0).unwrap()));
        assert!(online_count() >= 1);
    }
}

crate::core_test! {
    fn every_core_the_machine_has_is_running() {
        let count = crate::boot::cpu_count();
        assert_eq!(online_count(), count);
        // Each has its own data and its own hardware identifier.
        let mut ids = alloc::vec::Vec::new();
        for index in 0..count {
            let core = get(index).expect("core data");
            assert_eq!(core.index, index);
            ids.push(core.for_others.apic_id.load(Ordering::Relaxed));
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count);
        crate::print!("({count} cores) ");
    }
}

crate::core_test! {
    fn every_core_takes_timer_ticks() {
        let count = online_count();
        let before: alloc::vec::Vec<u64> =
            (0..count).map(|i| get(i).unwrap().ticks.load(Ordering::Relaxed)).collect();
        crate::clock::spin_for_ns(20_000_000);
        for (index, before) in before.iter().enumerate() {
            let ticks = get(index).unwrap().ticks.load(Ordering::Relaxed) - before;
            assert!((15..=25).contains(&ticks), "core {index}: {ticks} ticks in 20 ms");
        }
    }
}

crate::core_test! {
    fn timer_ticks_arrive_at_the_right_rate() {
        assert!(arch::interrupts_enabled());
        let core = current();
        let before = core.ticks.load(Ordering::Relaxed);
        crate::clock::spin_for_ns(50_000_000);
        let ticks = core.ticks.load(Ordering::Relaxed) - before;
        // 50 ms at 1000 ticks a second.
        assert!((45..=55).contains(&ticks), "{ticks} ticks in 50 ms");
    }
}
