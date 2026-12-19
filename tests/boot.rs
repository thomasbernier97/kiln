//! Milestone 0: the disk image boots in QEMU, prints one line on the serial
//! port and exits cleanly.

use xtask::build::{self, Mode};
use xtask::qemu::{self, Outcome};

#[test]
fn boots_prints_one_line_and_exits_cleanly() {
    let image = build::image(Mode::Run).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Pass, "the core did not exit cleanly");

    let ours: Vec<&str> = run.serial.lines().filter(|l| l.starts_with("kiln: ")).collect();
    assert_eq!(ours, ["kiln: core started"], "expected exactly one line from the core");
}

/// The launcher must tell a failing core apart from a passing one.
#[test]
fn a_panicking_core_is_reported_as_a_failure() {
    let image = build::image_with_cmdline("selftest-panic", "mode=run selftest=panic")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(run.serial.contains("kiln: PANIC: "), "the panic message should be printed");
    assert!(run.serial.contains("deliberate panic requested by selftest=panic"));
}

/// Milestone 1: the core's own tests pass inside QEMU.
#[test]
fn in_core_tests_pass() {
    let image = build::image(Mode::Test).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Pass, "the in-core tests did not pass");

    // A passing test prints `test <name> ... ok`, sometimes with a note in
    // brackets before the `ok`.
    let ok = run
        .serial
        .lines()
        .filter(|l| l.starts_with("test ") && l.contains(" ... ") && l.ends_with("ok"))
        .count();
    let summary = format!("kiln: test result: ok. {ok} passed");
    assert!(run.serial.contains(&summary), "summary should match the {ok} tests seen");
    // Tests are gathered by the linker; this catches them silently going missing.
    assert!(ok >= 41, "expected at least 41 in-core tests, saw {ok}");
}

/// Milestone 1: a deliberate bad memory access prints a diagnosis instead of
/// resetting the machine.
#[test]
fn a_bad_memory_access_prints_a_diagnosis() {
    let image = build::image_with_cmdline("selftest-badaccess", "mode=run selftest=badaccess")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    // `Fail` means the core itself stopped the machine and reported failure.
    // A reset or a hang would be `Unexpected` or `Timeout`.
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(run.serial.contains("kiln: CRASH: page fault (exception 14)"));
    assert!(run.serial.contains(
        "supervisor-mode code tried to write to address 0x0000123456789000, which is not mapped"
    ));
    assert!(run.serial.contains("inside the core's code"));
    assert!(run.serial.contains("cr2=0000123456789000"));
    assert!(!run.serial.contains("the write did not fault"));
}

/// The core's page tables protect its constants: writing to one is caught
/// and explained.
#[test]
fn a_write_to_read_only_memory_prints_a_diagnosis() {
    let image = build::image_with_cmdline("selftest-writeconst", "mode=run selftest=writeconst")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(run.serial.contains("kiln: CRASH: page fault (exception 14)"));
    assert!(run.serial.contains("supervisor-mode code tried to write to address 0xffffffff8"));
    assert!(run.serial.contains("which is mapped but does not allow that"));
    assert!(!run.serial.contains("the write did not fault"));
}

/// Milestone 1: the time from firmware hand-off to the core's main function
/// is measured. (`cargo xtask bench` reports it; docs/status.md records it.)
#[test]
fn boot_time_is_measured() {
    let image = build::image(Mode::Bench).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Pass);
    let (results, done) = xtask::bench::parse_results(&run.serial).expect("benchmark output");
    assert!(done);
    let usec = |name: &str| {
        let found = results.iter().find(|r| r.name == name);
        let found = found.unwrap_or_else(|| panic!("no `{name}` measurement"));
        assert_eq!(found.unit, "usec");
        found.value
    };
    let core = usec("boot_core_entry_to_main");
    let loader = usec("boot_loader");
    let total = usec("boot_handoff_to_main");
    assert_eq!(total, loader + core);
    // Sanity: not zero, and not longer than the whole run took.
    let whole_run = run.elapsed.as_micros() as u64;
    assert!(core > 0 && core < whole_run, "core part: {core} usec");
    assert!(loader > 0 && loader < whole_run, "boot loader part: {loader} usec");
}

/// The core's calibrated clock agrees with this machine's clock: a
/// one-second wait inside the core takes about one second outside it.
#[test]
fn the_calibrated_clock_keeps_real_time() {
    let image = build::image_with_cmdline("selftest-sleep", "mode=run selftest=sleep")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Pass);
    let start = run.arrival_of("kiln: sleep start").expect("start marker");
    let end = run.arrival_of("kiln: sleep end").expect("end marker");
    let waited = (end - start).as_secs_f64();
    println!("the core's one-second wait took {waited:.3} s on this machine's clock");
    // A clock that ran fast would finish early; that can never be explained
    // by this machine being busy, so the lower limit is tight. The upper
    // limit allows for delays in output reaching this test.
    assert!(waited > 0.98, "the core's clock runs fast: 1 s took {waited:.3} s");
    assert!(waited < 1.30, "the core's clock runs slow: 1 s took {waited:.3} s");
}

/// The core's stack has a guard zone: runaway recursion is caught as a
/// double fault, handled on its emergency stack, and explained.
#[test]
fn a_stack_overflow_in_the_core_prints_a_diagnosis() {
    let image =
        build::image_with_cmdline("selftest-stackoverflow", "mode=run selftest=stackoverflow")
            .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(run.serial.contains("kiln: CRASH: double fault (exception 8)"));
    assert!(run.serial.contains("a stack in the core overflowed"));
    assert!(run.serial.contains("inside the core's code"));
    assert!(!run.serial.contains("the recursion ended"));
}

/// Milestone 2: a precompiled WebAssembly module, running in supervisor
/// mode inside the core, prints through its import.
#[test]
fn first_program_prints_through_its_import() {
    let image = build::image_with_cmdline("demo-first", "mode=run demo=first")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!("--- serial output ({:.1} s) ---\n{}---", run.elapsed.as_secs_f64(), run.serial);
    assert_eq!(run.outcome, Outcome::Pass);
    let lines: Vec<&str> = run.serial.lines().collect();
    let hello = lines.iter().position(|l| *l == "hello from WebAssembly");
    let finished = lines.iter().position(|l| *l == "kiln: the program finished");
    assert!(hello.is_some(), "the program's line should appear on the console");
    assert!(hello < finished, "the core should carry on after the program");
}

/// Milestone 2: an out-of-bounds memory access, a division by zero and a
/// stack overflow each end the program and leave the core running. The
/// checks themselves are in-core tests; this makes sure each one ran and
/// passed, by name.
#[test]
fn misbehaving_programs_are_stopped_and_the_core_keeps_running() {
    let image = build::image(Mode::Test).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    assert_eq!(run.outcome, Outcome::Pass, "serial output:\n{}", run.serial);
    for test in [
        "out_of_bounds_memory_access_ends_the_program_not_the_core",
        "division_by_zero_ends_the_program_not_the_core",
        "stack_overflow_ends_the_program_not_the_core",
    ] {
        let line = format!("test kiln_core::wasm::tests::{test} ... ok");
        assert!(run.serial.contains(&line), "missing: {line}\n{}", run.serial);
    }
    assert!(!run.serial.contains("CRASH"));
}

/// Milestone 3, on one core: two programs stuck in endless loops share the
/// core fairly, and two tasks doing floating-point work both get correct
/// results while being switched between. The checks are in-core tests;
/// this makes sure each ran and passed, by name.
#[test]
fn tasks_share_a_core_fairly_and_keep_their_floating_point_state() {
    let image = build::image(Mode::Test).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    assert_eq!(run.outcome, Outcome::Pass, "serial output:\n{}", run.serial);
    for test in [
        "wasm::tests::two_endless_programs_share_one_core_fairly",
        "wasm::tests::floating_point_work_survives_task_switches",
        "task::tests::floating_point_control_settings_are_per_task",
        "task::tests::each_task_has_its_own_guarded_stack",
    ] {
        let passed = run
            .serial
            .lines()
            .any(|l| l.starts_with(&format!("test kiln_core::{test} ... ")) && l.ends_with("ok"));
        assert!(passed, "missing or failed: {test}\n{}", run.serial);
    }
}

/// Milestone 3, short version: messages bounce between all four cores for
/// a minute and none is lost, repeated or reordered. The hour-long version
/// is `cargo xtask soak`, run by hand.
#[test]
fn messages_bounce_between_all_cores_with_none_lost() {
    let summary = xtask::soak::run(60, 4, "", false).expect("the short soak test");
    println!("{summary:?}");
    assert_eq!(summary.cores, 4);
    assert!(summary.seconds >= 60);
    assert!(summary.messages > 100_000, "only {} messages in a minute", summary.messages);
    assert!(summary.wake_ups > 0, "sleeping cores should have been woken at least once");
}

/// Program memory is mapped, used and freed on four cores at once for
/// fifteen seconds; memory must read back correctly throughout. The long
/// version is `cargo xtask stress`.
#[test]
fn program_memory_survives_being_recycled_on_all_cores_at_once() {
    let summary = xtask::soak::run_stress(15, 4, false).expect("the short memory stress test");
    println!("{summary:?}");
    assert_eq!(summary.cores, 4);
    assert!(summary.programs > 1000, "only {} programs in 15 s", summary.programs);
    assert!(summary.frames_lost < 4096, "{} frames lost", summary.frames_lost);
}
