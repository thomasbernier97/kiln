//! The message soak test: tokens bounce between all cores for a set time,
//! and afterwards every message must be accounted for.
//!
//! Run with `selftest=bounce seconds=N` on the core's command line. The
//! short version is part of the normal tests; `cargo xtask soak` runs it
//! for an hour.
//!
//! How loss is detected: every message from core S to core D carries a
//! sequence number counted separately for that pair. The receiver checks
//! that it sees 0, 1, 2, ... with no gap, repeat or swap. At the end all
//! tokens are collected, so nothing is in flight, and the number sent on
//! each pair must equal the number received.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::mail::{self, Message};
use crate::percore::{self, MAX_CORES};
use crate::{clock, println, task};

type Counters = [[AtomicU64; MAX_CORES]; MAX_CORES];

/// `SENT[s][d]`: messages core `s` has sent to core `d`.
static SENT: Counters = [const { [const { AtomicU64::new(0) }; MAX_CORES] }; MAX_CORES];
/// `RECEIVED[s][d]`: messages core `d` has received from core `s`.
static RECEIVED: Counters = [const { [const { AtomicU64::new(0) }; MAX_CORES] }; MAX_CORES];
static OUT_OF_ORDER: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static TOKENS_COLLECTED: AtomicU64 = AtomicU64::new(0);

/// Runs on the receiving core for every token.
fn receive(from: usize, sequence: u64, token: u64) {
    let me = percore::current().index;
    let expected = RECEIVED[from][me].fetch_add(1, Ordering::Relaxed);
    if sequence != expected {
        OUT_OF_ORDER.fetch_add(1, Ordering::Relaxed);
    }
    if STOP.load(Ordering::Acquire) {
        TOKENS_COLLECTED.fetch_add(1, Ordering::Release);
    } else {
        send_on(me, token);
    }
}

/// Sends a token from core `me` to another core chosen by the token itself.
fn send_on(me: usize, token: u64) {
    let cores = percore::online_count();
    // A simple pseudo-random step, so tokens wander over all pairs of cores.
    let next = token.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let to = if cores == 1 { me } else { (me + 1 + (next >> 33) as usize % (cores - 1)) % cores };
    let sequence = SENT[me][to].fetch_add(1, Ordering::Relaxed);
    // There are far fewer tokens than a queue holds, so it cannot be full.
    mail::post(to, Message { handler: receive, a: sequence, b: next }).expect("posting a token");
}

fn total(counters: &Counters) -> u64 {
    counters.iter().flatten().map(|c| c.load(Ordering::Relaxed)).sum()
}

/// Runs the test for `seconds` and returns true if no message was lost,
/// repeated or reordered and every core took part.
pub fn run(seconds: u64) -> bool {
    let cores = percore::online_count();
    let tokens = cores as u64;
    println!("kiln: bounce: starting, cores={cores} tokens={tokens} seconds={seconds}");

    let me = percore::current().index;
    let wake_ups_before = mail::wake_ups_sent();
    let started = clock::now_ns();
    for token in 0..tokens {
        send_on(me, token);
    }

    let end = started + seconds * 1_000_000_000;
    let mut next_report = started + 300_000_000_000;
    while clock::now_ns() < end {
        task::idle_once();
        if clock::now_ns() >= next_report {
            let elapsed = (clock::now_ns() - started) / 1_000_000_000;
            println!("kiln: bounce: {elapsed} s, {} messages so far", total(&RECEIVED));
            next_report += 300_000_000_000;
        }
    }

    // Stop, and wait for every token to come to rest somewhere.
    STOP.store(true, Ordering::Release);
    let deadline = clock::now_ns() + 10_000_000_000;
    while TOKENS_COLLECTED.load(Ordering::Acquire) < tokens && clock::now_ns() < deadline {
        task::idle_once();
    }
    let collected = TOKENS_COLLECTED.load(Ordering::Acquire);

    let (sent, received) = (total(&SENT), total(&RECEIVED));
    let mut mismatched_pairs = 0;
    let mut cores_taking_part = 0;
    for d in 0..cores {
        let into: u64 = (0..cores).map(|s| RECEIVED[s][d].load(Ordering::Relaxed)).sum();
        println!("kiln: bounce: core {d} received {into}");
        cores_taking_part += usize::from(into > 0);
        for s in 0..cores {
            if SENT[s][d].load(Ordering::Relaxed) != RECEIVED[s][d].load(Ordering::Relaxed) {
                mismatched_pairs += 1;
            }
        }
    }
    let lost = sent.saturating_sub(received) + (tokens - collected);
    let out_of_order = OUT_OF_ORDER.load(Ordering::Relaxed);
    let wake_ups = mail::wake_ups_sent() - wake_ups_before;
    let elapsed = (clock::now_ns() - started) / 1_000_000_000;
    println!(
        "kiln: bounce: done, cores={cores} seconds={elapsed} messages={received} lost={lost} \
         out_of_order={out_of_order} mismatched_pairs={mismatched_pairs} wake_ups={wake_ups}"
    );
    lost == 0
        && out_of_order == 0
        && mismatched_pairs == 0
        && cores_taking_part == cores
        && received > 0
}
