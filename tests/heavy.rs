//! The tests that keep every virtual CPU core busy for a long time, in a
//! test program of their own.
//!
//! Cargo runs test programs one after another, so these never run at the
//! same time as the QEMU tests in `boot.rs`; and the lock below makes them
//! take turns with each other. Run alongside other virtual machines on a
//! machine with few CPUs, they starve them: on GitHub's 4-CPU machines the
//! clock-calibration and timer-tick tests then failed, correctly, because
//! their virtual machines were not getting enough CPU to keep time.

use std::sync::Mutex;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Milestone 3, short version: messages bounce between all four cores for
/// a minute and none is lost, repeated or reordered. The hour-long version
/// is `cargo xtask soak`, run by hand.
#[test]
fn messages_bounce_between_all_cores_with_none_lost() {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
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
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let summary = xtask::soak::run_stress(15, 4, false).expect("the short memory stress test");
    println!("{summary:?}");
    assert_eq!(summary.cores, 4);
    assert!(summary.programs > 1000, "only {} programs in 15 s", summary.programs);
    assert!(summary.frames_lost < 4096, "{} frames lost", summary.frames_lost);
}
