//! Starting the machine's other CPU cores.
//!
//! The boot loader starts every core and parks all but one. The core that
//! booted then sets up, for each of the others, the same things it has
//! itself (per-core data, CPU tables, a stack with a guard zone) and
//! releases it. From then on every core runs its own scheduler.

use alloc::boxed::Box;

use crate::limine::{MpCpu, MpResponse};
use crate::mem::stacks;
use crate::percore::{self, Core};
use crate::{arch, mem, task};

/// What a starting core needs to find.
struct Start {
    core: &'static Core,
    tables: *mut arch::CpuTables,
    stack_top: u64,
}

/// Starts every core the boot loader found, one at a time, and returns the
/// total number running (including this one).
///
/// # Safety
/// Must be called once, on the boot core, after its own set-up is complete.
pub unsafe fn start_other_cores(cpus: &MpResponse) -> usize {
    for cpu in cpus.cpus() {
        if cpu.apic_id == cpus.boot_core_apic_id {
            continue;
        }
        let index = percore::online_count();
        assert!(index < percore::MAX_CORES, "more CPU cores than Kiln supports");

        let core: &'static Core = Box::leak(Box::new(Core::new(index)));
        crate::mail::create_inbox(core, cpus.cpus().count());
        let stack = stacks::alloc().expect("no memory for a core's stack");
        let start = Box::leak(Box::new(Start {
            core,
            tables: arch::new_core_tables(),
            stack_top: stack.top(),
        }));
        // SAFETY: the boot loader parked this core and nothing has started
        // it yet; `entry` sets it up from scratch.
        unsafe { cpu.start(entry, start as *const Start as u64) };

        // One at a time keeps start-up simple.
        let deadline = crate::clock::now_ns() + 5_000_000_000;
        while percore::online_count() == index {
            assert!(crate::clock::now_ns() < deadline, "CPU core {index} did not start");
            core::hint::spin_loop();
        }
    }
    percore::online_count()
}

/// Where a released core begins: on the boot loader's stack and page
/// tables, with interrupts off.
extern "C" fn entry(cpu: &'static MpCpu) -> ! {
    // SAFETY: the argument is the leaked `Start` stored by
    // `start_other_cores` for this core; it is in memory both the boot
    // loader's and the core's page tables map.
    let start = unsafe { &*(cpu.argument() as *const Start) };
    // SAFETY: this is the first thing this CPU does, and the tables and
    // per-core data in `start` were made for it alone.
    unsafe {
        arch::init_secondary_cpu(mem::core_space_root(), start.tables);
        percore::install(start.core);
        arch::run_on_stack(start.stack_top, on_own_stack)
    }
}

/// The rest of a core's start-up, on its own guarded stack.
extern "C" fn on_own_stack() -> ! {
    percore::start_interrupts();
    task::prepare_ready_stacks();
    percore::mark_online();
    task::run_core()
}
