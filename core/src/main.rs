//! The bootable Kiln core.
//!
//! On the build machine this file compiles to an empty program so that
//! `cargo test` and `cargo clippy` work across the whole workspace.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod boot {
    use core::hint::black_box;
    use core::panic::PanicInfo;

    use kiln_core::arch::{self, ExitStatus};
    use kiln_core::cmdline::{self, Mode};
    use kiln_core::limine;
    use kiln_core::println;

    #[used]
    #[unsafe(link_section = ".limine_requests_start")]
    static REQUESTS_START: limine::RequestsStartMarker = limine::RequestsStartMarker::new();

    #[used]
    #[unsafe(link_section = ".limine_requests")]
    static BASE_REVISION: limine::BaseRevision = limine::BaseRevision::new(6);

    #[used]
    #[unsafe(link_section = ".limine_requests")]
    static CMDLINE: limine::Request<limine::CmdlineResponse> =
        limine::Request::new(limine::CMDLINE);

    #[used]
    #[unsafe(link_section = ".limine_requests_end")]
    static REQUESTS_END: limine::RequestsEndMarker = limine::RequestsEndMarker::new();

    /// Where the boot loader jumps to. It provides a stack and has interrupts
    /// switched off.
    #[unsafe(no_mangle)]
    extern "C" fn _start() -> ! {
        arch::serial::init();

        if !BASE_REVISION.is_supported() {
            println!("kiln: boot loader does not support protocol revision 6");
            arch::exit_emulator(ExitStatus::Fail);
        }

        let cmdline = CMDLINE.response().map_or("", |r| r.as_str());
        // Lets the test suite check that a failing core is reported as a
        // failure, not as a pass or a hang.
        if cmdline::has_word(cmdline, "selftest=panic") {
            panic!("deliberate panic requested by selftest=panic");
        }
        match cmdline::mode(cmdline) {
            Mode::Run => println!("kiln: core started"),
            Mode::Test => {
                // The in-core test runner arrives in Milestone 1.
                println!("kiln: core started (test mode, no in-core tests yet)");
            }
            Mode::Bench => run_benchmarks(),
        }
        arch::exit_emulator(ExitStatus::Pass)
    }

    /// Benchmarks print one line each: `bench: <name> <value> <unit>`.
    fn run_benchmarks() {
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
        println!("bench: done");
    }

    #[panic_handler]
    fn panic(info: &PanicInfo) -> ! {
        println!("kiln: PANIC: {info}");
        arch::exit_emulator(ExitStatus::Fail)
    }
}
