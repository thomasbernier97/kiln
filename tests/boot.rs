//! Milestone 0: the disk image boots in QEMU, prints one line on the serial
//! port and exits cleanly.

use xtask::build::{self, Mode};
use xtask::qemu::{self, Outcome};

#[test]
fn boots_prints_one_line_and_exits_cleanly() {
    let image = build::image(Mode::Run).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!(
        "--- serial output ({:.1} s) ---\n{}---",
        run.elapsed.as_secs_f64(),
        run.serial
    );
    assert_eq!(run.outcome, Outcome::Pass, "the core did not exit cleanly");

    let ours: Vec<&str> = run
        .serial
        .lines()
        .filter(|l| l.starts_with("kiln: "))
        .collect();
    assert_eq!(
        ours,
        ["kiln: core started"],
        "expected exactly one line from the core"
    );
}

/// The launcher must tell a failing core apart from a passing one.
#[test]
fn a_panicking_core_is_reported_as_a_failure() {
    let image = build::image_with_cmdline("selftest-panic", "mode=run selftest=panic")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!(
        "--- serial output ({:.1} s) ---\n{}---",
        run.elapsed.as_secs_f64(),
        run.serial
    );
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(
        run.serial.contains("kiln: PANIC: "),
        "the panic message should be printed"
    );
    assert!(
        run.serial
            .contains("deliberate panic requested by selftest=panic")
    );
}

/// Milestone 1: the core's own tests pass inside QEMU.
#[test]
fn in_core_tests_pass() {
    let image = build::image(Mode::Test).expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!(
        "--- serial output ({:.1} s) ---\n{}---",
        run.elapsed.as_secs_f64(),
        run.serial
    );
    assert_eq!(run.outcome, Outcome::Pass, "the in-core tests did not pass");

    let ok = run
        .serial
        .lines()
        .filter(|l| l.starts_with("test ") && l.ends_with(" ... ok"))
        .count();
    let summary = format!("kiln: test result: ok. {ok} passed");
    assert!(
        run.serial.contains(&summary),
        "summary should match the {ok} tests seen"
    );
    assert!(ok >= 4, "expected at least 4 in-core tests, saw {ok}");
}

/// Milestone 1: a deliberate bad memory access prints a diagnosis instead of
/// resetting the machine.
#[test]
fn a_bad_memory_access_prints_a_diagnosis() {
    let image = build::image_with_cmdline("selftest-badaccess", "mode=run selftest=badaccess")
        .expect("building the disk image");
    let run = qemu::run(&image, &qemu::Options::default()).expect("starting QEMU");

    println!(
        "--- serial output ({:.1} s) ---\n{}---",
        run.elapsed.as_secs_f64(),
        run.serial
    );
    // `Fail` means the core itself stopped the machine and reported failure.
    // A reset or a hang would be `Unexpected` or `Timeout`.
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(
        run.serial
            .contains("kiln: CRASH: page fault (exception 14)")
    );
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

    println!(
        "--- serial output ({:.1} s) ---\n{}---",
        run.elapsed.as_secs_f64(),
        run.serial
    );
    assert_eq!(run.outcome, Outcome::Fail);
    assert!(
        run.serial
            .contains("kiln: CRASH: page fault (exception 14)")
    );
    assert!(
        run.serial
            .contains("supervisor-mode code tried to write to address 0xffffffff8")
    );
    assert!(
        run.serial
            .contains("which is mapped but does not allow that")
    );
    assert!(!run.serial.contains("the write did not fault"));
}
