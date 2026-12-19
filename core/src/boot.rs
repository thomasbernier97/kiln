//! Start-up: from the boot loader's hand-off to the core's main function.

use core::hint::black_box;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::arch::{self, ExitStatus};
use crate::cmdline::{self, Mode};
use crate::{clock, limine, mem, percore, println, smp, testing, wasm};

#[used]
#[unsafe(link_section = ".limine_requests_start")]
static REQUESTS_START: limine::RequestsStartMarker = limine::RequestsStartMarker::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static BASE_REVISION: limine::BaseRevision = limine::BaseRevision::new(6);

#[used]
#[unsafe(link_section = ".limine_requests")]
static CMDLINE: limine::Request<limine::CmdlineResponse> = limine::Request::new(limine::CMDLINE);

#[used]
#[unsafe(link_section = ".limine_requests")]
static MEMORY_MAP: limine::Request<limine::MemoryMapResponse> =
    limine::Request::new(limine::MEMORY_MAP);

#[used]
#[unsafe(link_section = ".limine_requests")]
static DIRECT_MAP: limine::Request<limine::DirectMapResponse> =
    limine::Request::new(limine::DIRECT_MAP);

#[used]
#[unsafe(link_section = ".limine_requests")]
static EXECUTABLE_ADDRESS: limine::Request<limine::ExecutableAddressResponse> =
    limine::Request::new(limine::EXECUTABLE_ADDRESS);

/// The boot stack is the core's stack for now; ask for more than the default
/// 64 KiB.
#[used]
#[unsafe(link_section = ".limine_requests")]
static STACK_SIZE: limine::StackSizeRequest = limine::StackSizeRequest::new(256 * 1024);

#[used]
#[unsafe(link_section = ".limine_requests")]
static BOOTLOADER_PERFORMANCE: limine::Request<limine::BootloaderPerformanceResponse> =
    limine::Request::new(limine::BOOTLOADER_PERFORMANCE);

#[used]
#[unsafe(link_section = ".limine_requests")]
static TSC_FREQUENCY: limine::Request<limine::TscFrequencyResponse> =
    limine::Request::new(limine::TSC_FREQUENCY);

#[used]
#[unsafe(link_section = ".limine_requests")]
static MODULES: limine::ModuleRequest = limine::ModuleRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
static OTHER_CORES: limine::MpRequest = limine::MpRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests_end")]
static REQUESTS_END: limine::RequestsEndMarker = limine::RequestsEndMarker::new();

/// The time-stamp counter when the boot loader handed over.
static ENTRY_TIMESTAMP: AtomicU64 = AtomicU64::new(0);

/// The time-stamp counter at hand-off from the boot loader.
pub fn entry_timestamp() -> u64 {
    ENTRY_TIMESTAMP.load(Ordering::Relaxed)
}

/// The time-stamp counter when the core's main function started.
static MAIN_TIMESTAMP: AtomicU64 = AtomicU64::new(0);

/// The boot loader's own estimate of the time-stamp counter's rate, if it
/// gave one.
pub fn boot_loader_tsc_hz() -> Option<u64> {
    TSC_FREQUENCY.response().map(|r| r.frequency).filter(|hz| *hz != 0)
}

/// The contents of a file the boot loader loaded alongside the core, found
/// by the end of its path (for example `"/apps/first.cwasm"`).
pub fn boot_file(path_end: &str) -> Option<&'static [u8]> {
    MODULES.modules().find(|file| file.path.ends_with(path_end)).map(|file| file.contents)
}

/// The number of CPU cores the boot loader found.
pub fn cpu_count() -> usize {
    OTHER_CORES.response().map_or(1, |cpus| cpus.cpus().count())
}

/// Called once by `_start`, on the boot CPU, with interrupts off.
pub fn entry() -> ! {
    ENTRY_TIMESTAMP.store(arch::timestamp(), Ordering::Relaxed);
    arch::serial::init();

    if !BASE_REVISION.is_supported() {
        println!("kiln: boot loader does not support protocol revision 6");
        arch::exit_emulator(ExitStatus::Fail);
    }

    // SAFETY: this is the boot CPU's first and only call, made before
    // anything depends on the CPU tables.
    unsafe { arch::init_boot_cpu() };
    // SAFETY: called once, here, on the boot core, before anything looks
    // for per-core data.
    unsafe { percore::install_boot_core() };

    let memory_map = MEMORY_MAP.response().expect("the boot loader gave no memory map");
    let direct_map = DIRECT_MAP.response().expect("the boot loader gave no direct map");
    // SAFETY: called once, here, with the boot loader's own answers.
    unsafe { mem::init(memory_map, direct_map.offset) };
    let image =
        EXECUTABLE_ADDRESS.response().expect("the boot loader did not say where the core is");
    // SAFETY: called once, here, right after the allocator is set up and
    // still on the boot loader's page tables, with its own answers.
    unsafe { mem::init_core_space(memory_map, image) };

    // Leave the boot loader's stack for one of the core's own, which has a
    // guard zone below it so that an overflow is caught.
    let stack = mem::stacks::alloc().expect("no memory for the core's stack");
    // SAFETY: the stack is freshly mapped and used by nothing else.
    unsafe { arch::run_on_stack(stack.top(), on_core_stack) }
}

/// The rest of start-up, running on the core's own stack.
extern "C" fn on_core_stack() -> ! {
    clock::init();
    wasm::init();
    let cmdline = CMDLINE.response().map_or("", |r| r.as_str());
    percore::set_timer_wanted(!cmdline::has_word(cmdline, "count=instructions"));
    crate::mail::create_inbox(percore::current(), cpu_count());
    percore::mark_online();
    percore::start_interrupts();
    crate::task::prepare_ready_stacks();
    if let Some(cpus) = OTHER_CORES.response() {
        // SAFETY: called once, here, with this core fully set up.
        unsafe { smp::start_other_cores(cpus) };
    }

    MAIN_TIMESTAMP.store(arch::timestamp(), Ordering::Relaxed);
    main(cmdline)
}

/// The core's main function: everything is set up, decide what to do.
fn main(cmdline: &str) -> ! {
    deliberate_failures(cmdline);
    if let Some(microseconds) = cmdline::number(cmdline, "idle_wait_us") {
        crate::task::set_idle_wait_ns(microseconds * 1000);
    }
    if cmdline::has_word(cmdline, "selftest=memstress") {
        let seconds = cmdline::number(cmdline, "seconds").unwrap_or(15);
        let passed = crate::memstress::run(seconds);
        arch::exit_emulator(if passed { ExitStatus::Pass } else { ExitStatus::Fail });
    }
    if cmdline::has_word(cmdline, "selftest=bounce") {
        let seconds = cmdline::number(cmdline, "seconds").unwrap_or(60);
        let passed = crate::bounce::run(seconds);
        arch::exit_emulator(if passed { ExitStatus::Pass } else { ExitStatus::Fail });
    }
    if cmdline::has_word(cmdline, "demo=first") {
        wasm::run_first_program();
        arch::exit_emulator(ExitStatus::Pass);
    }
    match cmdline::mode(cmdline) {
        Mode::Run => println!("kiln: core started"),
        Mode::Test => {
            testing::run_all();
        }
        Mode::Bench => run_benchmarks(cmdline),
    }
    arch::exit_emulator(ExitStatus::Pass)
}

/// Failures the test suite asks for, to check that they are reported
/// properly instead of resetting or hanging the machine.
fn deliberate_failures(cmdline: &str) {
    if cmdline::has_word(cmdline, "selftest=panic") {
        panic!("deliberate panic requested by selftest=panic");
    }
    if cmdline::has_word(cmdline, "selftest=badaccess") {
        println!("kiln: writing to an unmapped address, as requested by selftest=badaccess");
        let nowhere = black_box(0x0000_1234_5678_9000_u64) as *mut u64;
        // SAFETY: deliberately not sound. Nothing is mapped at this address,
        // so the write faults; the point is to exercise the fault handler.
        unsafe { nowhere.write_volatile(1) };
        println!("kiln: the write did not fault");
        arch::exit_emulator(ExitStatus::Fail);
    }
    if cmdline::has_word(cmdline, "selftest=stackoverflow") {
        println!("kiln: recursing without end, as requested by selftest=stackoverflow");
        let depth = endless_recursion(0);
        println!("kiln: the recursion ended at depth {depth}");
        arch::exit_emulator(ExitStatus::Fail);
    }
    if cmdline::has_word(cmdline, "selftest=sleep") {
        // Lets the test suite compare the core's clock with the clock of
        // the machine running QEMU.
        println!("kiln: sleep start");
        clock::spin_for_ns(1_000_000_000);
        println!("kiln: sleep end");
        arch::exit_emulator(ExitStatus::Pass);
    }
    if cmdline::has_word(cmdline, "selftest=writeconst") {
        static CONSTANT: u64 = 7;
        println!("kiln: writing to read-only memory, as requested by selftest=writeconst");
        let constant = black_box(&raw const CONSTANT) as *mut u64;
        // SAFETY: deliberately not sound. The static is in read-only
        // memory, so the write faults; the point is to check that the
        // core's page tables enforce that.
        unsafe { constant.write_volatile(8) };
        println!("kiln: the write did not fault");
        arch::exit_emulator(ExitStatus::Fail);
    }
}

/// Calls itself for ever, using some stack each time, until the stack
/// overflows.
#[allow(unconditional_recursion)]
#[inline(never)]
fn endless_recursion(depth: u64) -> u64 {
    let mut padding = [depth; 32];
    black_box(&mut padding);
    endless_recursion(depth + 1) + padding[0]
}

/// Benchmarks print one line each: `bench: <name> <value> <unit>`.
///
/// There are two sets. Normally the core reports timings. When started
/// with `count=instructions` (under QEMU's instruction-counting mode, where
/// the time-stamp counter advances by one per instruction) it reports
/// instruction counts instead, which are exactly repeatable and so can be
/// held to a budget in CI.
fn run_benchmarks(cmdline: &str) {
    if cmdline::has_word(cmdline, "count=instructions") {
        // Checks the counting itself: a loop of exactly 2000 instructions.
        let (start, end) = arch::counted_loop(1000);
        println!("bench: counted_loop_2000 {} instructions", end - start);
        wasm::run_benchmarks(wasm::Measure::Instructions);
        crate::benchmarks::run(wasm::Measure::Instructions);
    } else {
        // Checks the harness itself: the cost of 1000 turns of an empty loop.
        let mut best = u64::MAX;
        for _ in 0..20 {
            let start = arch::timestamp();
            for i in 0..1000u64 {
                black_box(i);
            }
            best = best.min(arch::timestamp() - start);
        }
        println!("bench: empty_loop_1000 {best} tsc_ticks");
        report_boot_time();
        wasm::run_benchmarks(wasm::Measure::Time);
        crate::benchmarks::run(wasm::Measure::Time);
    }
    println!("bench: done");
}

/// Reports how long start-up took, in three parts:
///
/// - firmware: from machine reset until the firmware started the boot loader
/// - boot loader: from then until it handed over to the core
/// - core: from hand-off until the core's main function
///
/// The first two come from the boot loader's own measurements. "Firmware
/// hand-off to main" is the boot loader part plus the core part.
fn report_boot_time() {
    let rate = clock::rate();
    let core_ticks = MAIN_TIMESTAMP.load(Ordering::Relaxed) - entry_timestamp();
    let core_usec = rate.ticks_to_ns(core_ticks) / 1000;
    println!("bench: boot_core_entry_to_main {core_usec} usec");
    match BOOTLOADER_PERFORMANCE.response() {
        Some(boot) => {
            let firmware_usec = boot.init_usec.saturating_sub(boot.reset_usec);
            let loader_usec = boot.exec_usec.saturating_sub(boot.init_usec);
            println!("bench: boot_firmware {firmware_usec} usec");
            println!("bench: boot_loader {loader_usec} usec");
            println!("bench: boot_handoff_to_main {} usec", loader_usec + core_usec);
        }
        None => println!("kiln: the boot loader gave no timings"),
    }
    println!("kiln: time-stamp counter calibrated at {} Hz", rate.hz());
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    if let Some(test) = testing::running() {
        println!("FAILED");
        println!("kiln: test {test} failed");
    }
    println!("kiln: PANIC: {info}");
    arch::exit_emulator(ExitStatus::Fail)
}
