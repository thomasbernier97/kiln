//! Running WebAssembly programs in the core.
//!
//! This module is the core's side of the runtime boundary. It gives the
//! runtime (`kiln-rt`) what it needs from the system: address space and
//! memory for programs, and word of CPU faults. In return the core gets
//! three operations: load precompiled code, start it, and call it.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicPtr, Ordering};

use kiln_rt::platform::{self, Access, Platform};
use kiln_rt::runtime::{Error, Host, Instance, Program, Runtime};

use crate::arch::paging::{self, PAGE_2M, PAGE_4K};
use crate::mem::frame::FRAME_SIZE;
use crate::mem::ranges::RangeAllocator;
use crate::mem::{alloc_frames, free_frames, phys_to_virt, with_core_space};
use crate::sync::SpinLock;
use crate::{arch, print, println};

/// The part of the address space set aside for programs' code and memory:
/// 16 TiB, above the core's stack and below the core image.
const REGION_START: u64 = 0xffff_e000_0000_0000;
const REGION_END: u64 = 0xffff_f000_0000_0000;

static RANGES: SpinLock<Option<RangeAllocator>> = SpinLock::new(None);

/// For diagnostics: how many separate free address ranges the program
/// region has, and how many bytes from its start the last one begins.
pub fn range_stats() -> (usize, u64) {
    RANGES.lock().as_ref().map_or((0, 0), |r| {
        (r.free_range_count(), r.last_free_start().saturating_sub(REGION_START))
    })
}

/// The core's implementation of what the runtime needs.
struct CorePlatform;

static PLATFORM: CorePlatform = CorePlatform;

/// The whole pages covered by `base..base + size`, as (start, length), if
/// `base` is page-aligned and the range is inside the program region. Like
/// `mprotect` on Linux, a length that ends part-way through a page covers
/// the whole of that page.
fn page_range(base: *mut u8, size: usize) -> Option<(u64, u64)> {
    let start = base as u64;
    let len = (size as u64).checked_next_multiple_of(PAGE_4K)?;
    let end = start.checked_add(len)?;
    let valid = start.is_multiple_of(PAGE_4K) && start >= REGION_START && end <= REGION_END;
    valid.then_some((start, len))
}

fn paging_access(access: Access) -> Option<paging::Access> {
    match access {
        Access::None => None,
        Access::Read => Some(paging::Access::READ),
        Access::ReadWrite => Some(paging::Access::READ_WRITE),
        Access::ReadExecute => Some(paging::Access::READ_EXECUTE),
    }
}

/// Unmaps everything in a range and returns the frames to the allocator.
///
/// The order matters once more than one core is running. A core that used
/// these pages may still have their mappings cached. If a frame went back
/// to the allocator first, it could be handed to someone else while that
/// core could still reach it through the stale mapping. So: unmap, make
/// every core forget the mappings, and only then free the frames.
///
/// # Safety
/// Nothing may use the range's current contents afterwards.
unsafe fn discard(start: u64, len: u64) -> bool {
    let mut frames = Vec::new();
    let unmapped = with_core_space(|space, mem| {
        // SAFETY: the caller guarantees the contents are no longer used.
        unsafe {
            space.unmap_sparse(mem, start, len, |virt, phys, _size| {
                arch::flush_page(virt);
                frames.push(phys);
            })
        }
        .is_ok()
    });
    if !frames.is_empty() {
        arch::flush_other_cores(crate::percore::online_count().saturating_sub(1));
    }
    for phys in frames {
        // SAFETY: the page is unmapped and no core has its mapping cached
        // any more. Every frame mapped in this region was allocated for it
        // alone by `protect` below, as a single 4 KiB frame.
        unsafe { free_frames(phys, 0) };
    }
    unmapped
}

// SAFETY: address ranges come from an allocator over a region nothing else
// uses; pages are backed by freshly allocated, zeroed frames when they
// first become accessible; and access is enforced by the page tables.
unsafe impl Platform for CorePlatform {
    fn page_size(&self) -> usize {
        PAGE_4K as usize
    }

    fn reserve(&self, size: usize) -> Option<NonNull<u8>> {
        let size = (size as u64).checked_next_multiple_of(PAGE_4K)?;
        // Large reservations start on a 2 MiB boundary so that they can use
        // 2 MiB pages in future.
        let align = if size >= PAGE_2M { PAGE_2M } else { PAGE_4K };
        let base = RANGES.lock().as_mut()?.alloc(size, align)?;
        NonNull::new(base as *mut u8)
    }

    unsafe fn protect(&self, base: *mut u8, size: usize, access: Access) -> bool {
        let Some((start, len)) = page_range(base, size) else {
            return false;
        };
        let wanted = paging_access(access);
        let mut access_changed = false;
        let done = with_core_space(|space, mem| {
            for virt in (start..start + len).step_by(PAGE_4K as usize) {
                match (space.translate(mem, virt), wanted) {
                    (None, None) => {}
                    (None, Some(access)) => {
                        let Some(frame) = alloc_frames(0) else {
                            return false;
                        };
                        // SAFETY: the frame was just allocated, so nothing
                        // else uses it; it is zeroed through the direct map
                        // before the program can see it, and mapped at an
                        // address inside a reservation the runtime owns.
                        let mapped = unsafe {
                            phys_to_virt(frame).write_bytes(0, FRAME_SIZE as usize);
                            space.map(mem, virt, frame, PAGE_4K, access)
                        };
                        if mapped.is_err() {
                            // SAFETY: the frame was never mapped.
                            unsafe { free_frames(frame, 0) };
                            return false;
                        }
                    }
                    // Hiding memory while keeping its contents is not
                    // supported; refuse loudly instead of losing data. The
                    // runtime only needs it for features Kiln has off.
                    (Some(_), None) => return false,
                    (Some(current), Some(access)) => {
                        if current.access != access {
                            // SAFETY: the page belongs to a reservation the
                            // runtime owns and it asked for this change; the
                            // cached mapping is dropped straight away.
                            let changed = unsafe { space.set_access(mem, virt, PAGE_4K, access) };
                            arch::flush_page(virt);
                            access_changed = true;
                            if changed.is_err() {
                                return false;
                            }
                        }
                    }
                }
            }
            true
        });
        if access_changed {
            // Another core may have the old, more permissive mapping
            // cached (for example still writable after code was made
            // read+execute). Make every core forget it before returning.
            arch::flush_other_cores(crate::percore::online_count().saturating_sub(1));
        }
        done
    }

    unsafe fn reset(&self, base: *mut u8, size: usize, access: Access) -> bool {
        let Some((start, len)) = page_range(base, size) else {
            return false;
        };
        // SAFETY: the runtime is discarding this range's contents.
        if !unsafe { discard(start, len) } {
            return false;
        }
        // SAFETY: as for `protect`; the range is now empty.
        access == Access::None || unsafe { self.protect(base, size, access) }
    }

    fn runtime_slot(&self, slot: usize) -> *mut u8 {
        crate::percore::current().runtime_slots[slot].get()
    }

    fn set_runtime_slot(&self, slot: usize, value: *mut u8) {
        crate::percore::current().runtime_slots[slot].set(value);
    }

    unsafe fn release(&self, base: *mut u8, size: usize) -> bool {
        let Some((start, len)) = page_range(base, size) else {
            return false;
        };
        // SAFETY: the runtime no longer uses the range.
        if !unsafe { discard(start, len) } {
            return false;
        }
        if let Some(ranges) = RANGES.lock().as_mut() {
            ranges.free(start, len);
        }
        true
    }
}

/// Passes a CPU fault to the runtime. See [`platform::handle_fault`].
///
/// # Safety
/// As for [`platform::handle_fault`].
unsafe fn fault_hook(ip: u64, fp: u64, fault_address: Option<u64>) {
    // SAFETY: passed on from the caller.
    unsafe { platform::handle_fault(ip as usize, fp as usize, fault_address.map(|a| a as usize)) };
}

/// Connects the runtime to the core. Called once at start-up.
pub fn init() {
    *RANGES.lock() = Some(RangeAllocator::new(REGION_START, REGION_END));
    platform::install(&PLATFORM);
    arch::set_fault_hook(fault_hook);
}

static RUNTIME: AtomicPtr<Runtime> = AtomicPtr::new(core::ptr::null_mut());

/// The core's one runtime, created on first use.
pub fn runtime() -> Result<&'static Runtime, Error> {
    let existing = RUNTIME.load(Ordering::Acquire);
    // SAFETY: a non-null pointer was stored below from a leaked box, so it
    // is valid for ever.
    if let Some(runtime) = unsafe { existing.as_ref() } {
        return Ok(runtime);
    }
    let runtime = Box::leak(Box::new(Runtime::new()?));
    RUNTIME.store(runtime, Ordering::Release);
    Ok(runtime)
}

/// Loads a precompiled program that the boot loader delivered with the
/// core, by file name (for example `"first"` for `/apps/first.cwasm`).
pub fn load_boot_program(name: &str) -> Result<Program, Error> {
    let path = alloc::format!("/apps/{name}.cwasm");
    let code = crate::boot::boot_file(&path)
        .ok_or_else(|| Error::Load(alloc::format!("{path} is not in the disk image")))?;
    // SAFETY: files under /apps in the disk image are put there by
    // `kiln-build`, which produces them with Kiln's own compile step.
    unsafe { runtime()?.load(code) }
}

/// Called on every timer tick of the first core: advances the counter that
/// running programs watch, which makes them yield at their next check.
pub fn on_tick() {
    let runtime = RUNTIME.load(Ordering::Acquire);
    // SAFETY: as in `runtime()`: non-null means a leaked, valid runtime.
    if let Some(runtime) = unsafe { runtime.as_ref() } {
        runtime.tick();
    }
}

/// A host that writes each piece of text a program prints as one line on
/// the console.
pub struct ConsoleHost;

impl Host for ConsoleHost {
    fn print(&mut self, text: &[u8]) {
        for chunk in text.utf8_chunks() {
            print!("{}", chunk.valid());
            if !chunk.invalid().is_empty() {
                print!("\u{fffd}");
            }
        }
        println!();
    }

    fn time_slice_ended(&mut self) -> bool {
        crate::task::yield_now();
        true
    }
}

/// A host that keeps what a program prints, for tests, and that can be
/// told to stop its program.
#[derive(Default)]
pub struct CapturingHost {
    pub printed: Vec<Vec<u8>>,
    /// Set to stop the program at the end of its current time slice.
    pub stop: alloc::sync::Arc<core::sync::atomic::AtomicBool>,
    /// How many time slices the program has used up.
    pub slices: u64,
}

impl Host for CapturingHost {
    fn print(&mut self, text: &[u8]) {
        self.printed.push(text.to_vec());
    }

    fn time_slice_ended(&mut self) -> bool {
        self.slices += 1;
        if self.stop.load(Ordering::Acquire) {
            return false;
        }
        crate::task::yield_now();
        true
    }
}

/// A host for a program that prints nothing and runs until a flag is set.
pub struct StoppableHost {
    stop: &'static core::sync::atomic::AtomicBool,
}

impl StoppableHost {
    pub fn new(stop: &'static core::sync::atomic::AtomicBool) -> Self {
        Self { stop }
    }
}

impl Host for StoppableHost {
    fn print(&mut self, _text: &[u8]) {}

    fn time_slice_ended(&mut self) -> bool {
        if self.stop.load(Ordering::Acquire) {
            return false;
        }
        crate::task::yield_now();
        true
    }
}

/// Runs the first program's `hello` function, which prints one line.
pub fn run_first_program() {
    let result = load_boot_program("first")
        .and_then(|program| program.start(ConsoleHost))
        .and_then(|mut instance: Instance<ConsoleHost>| instance.call::<(), ()>("hello", ()));
    match result {
        Ok(()) => println!("kiln: the program finished"),
        Err(error) => panic!("the first program failed: {error:?}"),
    }
}

/// What the benchmarks report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    /// Time, from the calibrated clock.
    Time,
    /// Instructions executed. Only meaningful under QEMU's
    /// instruction-counting mode, where one tick is one instruction.
    Instructions,
}

/// Measures the cost of a call from a program into the core.
///
/// The program's `call_nop(n)` runs a loop that calls an empty core
/// function `n` times; `spin(n)` is the same loop without the call. The
/// difference, divided by `n`, is the cost of one call there and back.
pub fn run_benchmarks(measure: Measure) {
    let (calls, rounds): (u32, usize) = match measure {
        Measure::Time => (1_000_000, 9),
        // Counting is exact, so one short round is enough.
        Measure::Instructions => (1_000, 1),
    };

    let mut instance = load_boot_program("first")
        .and_then(|program| program.start(ConsoleHost))
        .expect("starting the benchmark program");
    let call_nop = instance.function::<u32, ()>("call_nop").expect("call_nop");
    let spin = instance.function::<u32, ()>("spin").expect("spin");

    // The shortest of several rounds is the one least disturbed by
    // anything else the machine was doing.
    let mut shortest = |function: &kiln_rt::runtime::Function<u32, ()>| {
        (0..rounds)
            .map(|_| {
                let start = arch::timestamp();
                function.call(&mut instance, calls).expect("benchmark call");
                arch::timestamp() - start
            })
            .min()
            .unwrap_or(0)
    };
    // One untimed call of each first, so that anything done only on first
    // use is not measured.
    shortest(&call_nop);
    shortest(&spin);
    let with_calls = shortest(&call_nop);
    let without_calls = shortest(&spin);
    let ticks = with_calls.saturating_sub(without_calls);
    let per_1000 = ticks * 1000 / u64::from(calls);

    match measure {
        Measure::Time => {
            println!("bench: import_call_x1000 {per_1000} tsc_ticks");
            let picoseconds = crate::clock::rate().ticks_to_ns(ticks * 1000) / u64::from(calls);
            println!("bench: import_call {picoseconds} ps");
        }
        Measure::Instructions => {
            println!("bench: import_call_instructions_x1000 {per_1000} instructions");
            println!("bench: spin_loop_instructions_x1000 {without_calls} instructions");
        }
    }
}

#[cfg(target_os = "none")]
mod tests {
    use kiln_rt::runtime::TrapKind;

    use super::*;
    use crate::mem::frame_stats;

    fn start() -> Instance<CapturingHost> {
        let program = load_boot_program("first").expect("loading the first program");
        program.start(CapturingHost::default()).expect("starting the first program")
    }

    /// Checks a call ended with the given trap, and that both the core and
    /// the program instance still work afterwards.
    fn expect_trap<R: core::fmt::Debug>(
        instance: &mut Instance<CapturingHost>,
        result: Result<R, Error>,
        kind: TrapKind,
    ) {
        match result {
            Err(Error::Trap(found, _)) if found == kind => {}
            other => panic!("expected a {kind:?} trap, got {other:?}"),
        }
        assert_eq!(instance.call::<(u32, u32), u32>("add", (2, 3)), Ok(5));
    }

    crate::core_test! {
        fn precompiled_module_prints_through_its_import() {
            let mut instance = start();
            instance.call::<(), ()>("hello", ()).unwrap();
            assert_eq!(instance.host().printed, [b"hello from WebAssembly".to_vec()]);
        }
    }

    crate::core_test! {
        fn program_arithmetic_and_memory_work() {
            let mut instance = start();
            assert_eq!(instance.call::<(u32, u32), u32>("add", (40, 2)), Ok(42));
            assert_eq!(instance.call::<(u32, u32), u32>("store_and_load", (1000, 0xfeed)), Ok(0xfeed));
            // The last four bytes of the program's one 64 KiB page.
            assert_eq!(instance.call::<(u32, u32), u32>("store_and_load", (65532, 7)), Ok(7));
            assert_eq!(instance.call::<(u32, u32), u32>("divide", (84, 2)), Ok(42));
        }
    }

    crate::core_test! {
        fn program_floating_point_works() {
            // Floats cross the boundary as raw bits, so the core (built
            // without floating point) never touches a float register.
            let mut instance = start();
            let bits = |x: f64| x.to_bits();
            let average = instance.call::<(u64, u64), u64>("float_average_bits", (bits(1.5), bits(4.0)));
            assert_eq!(average, Ok(bits(2.75)));
            // Rounding uses SSE4.1 instructions in the compiled code.
            assert_eq!(instance.call::<u64, u64>("float_floor_bits", bits(-2.5)), Ok(bits(-3.0)));
        }
    }

    crate::core_test! {
        fn out_of_bounds_memory_access_ends_the_program_not_the_core() {
            let mut instance = start();
            // One byte past the end, far past it, and the highest address.
            for address in [65533u32, 0x7fff_0000, u32::MAX] {
                let result = instance.call::<u32, u32>("read_memory", address);
                expect_trap(&mut instance, result, TrapKind::MemoryOutOfBounds);
            }
        }
    }

    crate::core_test! {
        fn division_by_zero_ends_the_program_not_the_core() {
            let mut instance = start();
            let result = instance.call::<(u32, u32), u32>("divide", (1, 0));
            expect_trap(&mut instance, result, TrapKind::DivisionByZero);
        }
    }

    crate::core_test! {
        fn stack_overflow_ends_the_program_not_the_core() {
            let mut instance = start();
            let result = instance.call::<(), u32>("recurse_forever", ());
            expect_trap(&mut instance, result, TrapKind::StackOverflow);
            // And again, to show the stack was fully unwound the first time.
            let result = instance.call::<(), u32>("recurse_forever", ());
            expect_trap(&mut instance, result, TrapKind::StackOverflow);
        }
    }

    crate::core_test! {
        fn unreachable_instruction_ends_the_program_not_the_core() {
            let mut instance = start();
            let result = instance.call::<(), ()>("unreachable", ());
            expect_trap(&mut instance, result, TrapKind::Unreachable);
        }
    }

    crate::core_test! {
        fn printing_from_outside_program_memory_is_refused() {
            let mut instance = start();
            let result = instance.call::<(u32, u32), ()>("print_range", (65530, 100));
            assert!(matches!(result, Err(Error::Trap(TrapKind::Other, _))), "{result:?}");
            assert!(instance.host().printed.is_empty());
            instance.call::<(u32, u32), ()>("print_range", (16, 5)).unwrap();
            assert_eq!(instance.host().printed, [b"hello".to_vec()]);
        }
    }

    crate::core_test! {
        fn asking_for_a_missing_function_is_an_error() {
            let mut instance = start();
            let missing = instance.call::<(), ()>("no_such_function", ());
            assert!(matches!(missing, Err(Error::NoSuchFunction(_))));
            let wrong_type = instance.call::<u64, u64>("add", 1);
            assert!(matches!(wrong_type, Err(Error::NoSuchFunction(_))));
        }
    }

    crate::core_test! {
        fn instances_are_isolated_from_each_other() {
            let (mut a, mut b) = (start(), start());
            assert_eq!(a.call::<(u32, u32), u32>("store_and_load", (64, 111)), Ok(111));
            assert_eq!(b.call::<(u32, u32), u32>("store_and_load", (64, 222)), Ok(222));
            assert_eq!(a.call::<u32, u32>("read_memory", 64), Ok(111));
            assert_eq!(b.call::<u32, u32>("read_memory", 64), Ok(222));
        }
    }

    crate::core_test! {
        fn program_memory_is_given_back_when_it_ends() {
            // Run once first so that one-off costs (page tables for this
            // part of the address space, heap growth) are already paid.
            drop(start());
            let before = frame_stats();
            for _ in 0..20 {
                let mut instance = start();
                assert_eq!(instance.call::<(u32, u32), u32>("add", (1, 1)), Ok(2));
            }
            assert_eq!(frame_stats(), before);
        }
    }

    crate::core_test! {
        /// Milestone 3: two programs stuck in endless loops share one core
        /// fairly. Nothing interrupts them: each notices the timer's
        /// counter advance and yields by itself.
        fn two_endless_programs_share_one_core_fairly() {
            use core::sync::atomic::AtomicBool;
            use crate::task;

            let stop = alloc::sync::Arc::new(AtomicBool::new(false));
            let endless = |stop: &alloc::sync::Arc<AtomicBool>| {
                let stop = stop.clone();
                task::spawn(move || {
                    let program = load_boot_program("first").expect("loading");
                    let host = CapturingHost { stop, ..Default::default() };
                    let mut instance = program.start(host).expect("starting");
                    let result = instance.call::<(), ()>("spin_forever", ());
                    assert!(matches!(result, Err(Error::Trap(TrapKind::Stopped, _))), "{result:?}");
                    assert!(instance.host().slices > 50, "the program should have yielded often");
                })
            };
            let (a, b) = (endless(&stop), endless(&stop));

            // A third task keeps time and stops the other two after 400 ms.
            // (This test's own context does not run again until every task
            // has finished, so it cannot do that itself.)
            let timekeeper = {
                let stop = stop.clone();
                task::spawn(move || {
                    let end = crate::clock::now_ns() + 400_000_000;
                    while crate::clock::now_ns() < end {
                        task::yield_now();
                    }
                    stop.store(true, Ordering::Release);
                })
            };
            for handle in [&a, &b, &timekeeper] {
                handle.join();
            }

            // Running time is counted in timer ticks, 1000 a second.
            let (a_ms, b_ms) = (a.ticks_running(), b.ticks_running());
            crate::print!("(ran {a_ms} ms and {b_ms} ms) ");
            // Each got close to half of the 400 ms; the two differ by under 5%.
            assert!(a_ms >= 150 && b_ms >= 150, "{a_ms} ms and {b_ms} ms");
            assert!(a_ms.abs_diff(b_ms) * 20 < a_ms + b_ms, "{a_ms} ms and {b_ms} ms");
        }
    }

    crate::core_test! {
        /// Milestone 3: two tasks do floating-point work, are switched
        /// between repeatedly, and both get correct results.
        fn floating_point_work_survives_task_switches() {
            use core::sync::atomic::AtomicU64;
            use crate::task;

            const TURNS: u32 = 8_000_000;
            let seeds = [1.25f64.to_bits(), 7.5f64.to_bits()];

            // The right answers: each calculation run alone, start to finish.
            let alone = seeds.map(|seed| {
                start().call::<(u64, u32), u64>("float_work", (seed, TURNS)).expect("float_work")
            });
            assert_ne!(alone[0], alone[1]);

            // Now both at once, taking turns on this core.
            static RESULTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
            let switches_before = task::switch_count();
            let tasks: alloc::vec::Vec<task::TaskHandle> = (0..2)
                .map(|i| {
                    let seed = seeds[i];
                    task::spawn(move || {
                        let mut instance = start();
                        let result = instance.call::<(u64, u32), u64>("float_work", (seed, TURNS));
                        RESULTS[i].store(result.expect("float_work"), Ordering::SeqCst);
                    })
                })
                .collect();
            tasks.iter().for_each(task::TaskHandle::join);
            let switches = task::switch_count() - switches_before;
            crate::print!("({switches} switches) ");

            assert!(switches >= 20, "the two calculations should have been interleaved");
            assert_eq!(RESULTS[0].load(Ordering::SeqCst), alone[0]);
            assert_eq!(RESULTS[1].load(Ordering::SeqCst), alone[1]);
        }
    }

    crate::core_test! {
        fn damaged_program_code_is_refused() {
            let good = crate::boot::boot_file("/apps/first.cwasm").unwrap();
            let runtime = runtime().unwrap();
            // SAFETY: neither input is run. Both are refused when loading:
            // the first is not the compiler's output format at all, and the
            // second is cut short.
            unsafe {
                assert!(matches!(runtime.load(b"not a program"), Err(Error::Load(_))));
                assert!(matches!(runtime.load(&good[..good.len() / 2]), Err(Error::Load(_))));
            }
        }
    }
}
