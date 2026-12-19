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
