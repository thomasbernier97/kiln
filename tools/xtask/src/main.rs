//! `cargo xtask <command>`: see `USAGE`.

use std::fs;
use std::process::{Command, ExitCode};
use std::time::Duration;

use xtask::build::Mode;
use xtask::qemu::{self, Outcome};
use xtask::{Result, bench, build, cargo, loc, output_dir, workspace_root};

const USAGE: &str = "\
usage: cargo xtask <command>

  build   build the core and the disk image
  run     build, then boot the image in QEMU and show its serial output
  test    run every test: on this machine, then inside QEMU
  bench   boot the benchmarks in QEMU and compare with bench/budgets.toml
  loc     count trusted-core lines; non-test code must stay under 25,000
  soak [seconds] [cores]
          bounce messages between all cores for an hour (or the given
          number of seconds) and check that none is lost
  stress [seconds] [cores]
          start, use and end programs on every core at once for five
          minutes (or the given number of seconds) and check their memory
";

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    let result = match command.as_str() {
        "build" => cmd_build(),
        "run" => cmd_run(),
        "test" => cmd_test(),
        "bench" => cmd_bench(),
        "loc" => cmd_loc(),
        "soak" => cmd_soak(),
        "stress" => cmd_stress(),
        _ => {
            eprint!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_build() -> Result<()> {
    let image = build::image(Mode::Run)?;
    println!("disk image: {}", image.display());
    Ok(())
}

fn cmd_run() -> Result<()> {
    let image = build::image(Mode::Run)?;
    let run = qemu::run(&image, &qemu::Options { echo: true, ..Default::default() })?;
    expect_pass(&run)?;
    println!("xtask: the core exited cleanly after {:.1} s", run.elapsed.as_secs_f64());
    Ok(())
}

fn cmd_test() -> Result<()> {
    // Tests that run on this machine, and the tests in `tests/` that boot
    // Kiln in QEMU.
    let status = Command::new(cargo())
        .current_dir(workspace_root())
        .args(["test", "--workspace"])
        .status()?;
    if !status.success() {
        return Err("tests failed".into());
    }
    cmd_loc()
}

fn cmd_bench() -> Result<()> {
    let budgets_path = workspace_root().join("bench").join("budgets.toml");
    let budgets = bench::parse_budgets(&fs::read_to_string(&budgets_path)?)?;

    // Timings, with hardware virtualisation.
    let image = build::image(Mode::Bench)?;
    let mut results = run_benchmarks(&image, qemu::Cpu::Hardware)?;

    // Instruction counts, with QEMU's emulator in counting mode.
    let image = build::image_with_cmdline("bench-count", "mode=bench count=instructions")?;
    results.extend(run_benchmarks(&image, qemu::Cpu::CountInstructions)?);

    let rows = bench::compare(&results, &budgets);
    let table = bench::render(&rows);
    println!("benchmarks (timings: QEMU with KVM; instruction counts: QEMU emulator):\n\n{table}");
    fs::write(output_dir().join("bench-latest.txt"), &table)?;
    if rows.iter().any(bench::Row::fails) {
        return Err("benchmarks failed".into());
    }
    Ok(())
}

fn run_benchmarks(image: &std::path::Path, cpu: qemu::Cpu) -> Result<Vec<bench::Measurement>> {
    let options = qemu::Options { cpu, timeout: Duration::from_secs(180), ..Default::default() };
    let run = qemu::run(image, &options)?;
    expect_pass(&run)?;
    let (results, done) = bench::parse_results(&run.serial)?;
    if !done {
        return Err("the core did not report that its benchmarks finished".into());
    }
    Ok(results)
}

fn cmd_loc() -> Result<()> {
    let count = loc::count()?;
    println!("{:<8} {:>8} {:>8}", "", "code", "tests");
    for (dir, lines) in &count.per_dir {
        println!("{:<8} {:>8} {:>8}", format!("{dir}/"), lines.code, lines.tests);
    }
    println!(
        "trusted core: {} of {} lines of non-test code (plus {} lines of tests, not limited)",
        count.total.code,
        loc::BUDGET,
        count.total.tests
    );
    if !loc::within_budget(count.total) {
        return Err("the trusted core is over its line budget".into());
    }
    Ok(())
}

fn number_argument<T: std::str::FromStr>(position: usize, default: T) -> Result<T> {
    match std::env::args().nth(position) {
        Some(text) => text.parse().map_err(|_| format!("`{text}` is not a number").into()),
        None => Ok(default),
    }
}

/// The long version of the cross-core message test. Not part of the normal
/// checks; run it by hand.
fn cmd_soak() -> Result<()> {
    let seconds: u64 = number_argument(2, 3600)?;
    let cores: u32 = number_argument(3, 4)?;
    let extra = std::env::args().nth(4).unwrap_or_default();
    let run = xtask::soak::run(seconds, cores, &extra, true)?;
    println!(
        "xtask: soak passed: {} messages in {} s on {} cores, none lost, {} wake-ups",
        run.messages, run.seconds, run.cores, run.wake_ups
    );
    Ok(())
}

/// The long version of the program-memory stress test. Run it by hand.
fn cmd_stress() -> Result<()> {
    let seconds: u64 = number_argument(2, 300)?;
    let cores: u32 = number_argument(3, 4)?;
    let run = xtask::soak::run_stress(seconds, cores, true)?;
    println!(
        "xtask: stress passed: {} programs in {} s on {} cores, no errors, {} frames lost",
        run.programs, run.seconds, run.cores, run.frames_lost
    );
    Ok(())
}

fn expect_pass(run: &qemu::Run) -> Result<()> {
    match run.outcome {
        Outcome::Pass => Ok(()),
        Outcome::Fail => Err("the core reported failure".into()),
        Outcome::Timeout => Err("QEMU was still running at the time limit".into()),
        Outcome::Unexpected(code) => Err(format!(
            "QEMU ended unexpectedly (exit code {code:?}); serial output:\n{}",
            run.serial
        )
        .into()),
    }
}
