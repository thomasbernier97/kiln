//! The instruction-counting test, in a test program of its own.
//!
//! Cargo runs test programs one after another, so this never runs at the
//! same time as the QEMU tests in `boot.rs`. It once timed out when run
//! alongside them, for a reason not yet found (see docs/status.md).

use xtask::build;
use xtask::qemu::{self, Outcome};

/// The instruction-count gate rests on QEMU's counting mode really counting
/// instructions. A loop of exactly 2000 instructions must measure as 2000
/// plus only the handful needed to read the counter.
#[test]
fn instruction_counting_mode_counts_instructions() {
    let image = build::image_with_cmdline("bench-count", "mode=bench count=instructions")
        .expect("building the disk image");
    let options = qemu::Options {
        cpu: qemu::Cpu::CountInstructions,
        timeout: std::time::Duration::from_secs(180),
        ..Default::default()
    };
    let run = qemu::run(&image, &options).expect("starting QEMU");

    assert_eq!(run.outcome, Outcome::Pass, "serial output:\n{}", run.serial);
    let (results, done) = xtask::bench::parse_results(&run.serial).expect("benchmark output");
    assert!(done);
    let value = |name: &str| {
        let found = results.iter().find(|r| r.name == name);
        let found = found.unwrap_or_else(|| panic!("no `{name}` measurement"));
        assert_eq!(found.unit, "instructions");
        found.value
    };
    let counted = value("counted_loop_2000");
    assert!(
        (2000..=2010).contains(&counted),
        "a 2000-instruction loop measured {counted}"
    );
    // A call into the core costs something, but not hundreds of instructions.
    let per_call = value("import_call_instructions_x1000") / 1000;
    assert!(
        (1..200).contains(&per_call),
        "{per_call} instructions per import call"
    );
}
