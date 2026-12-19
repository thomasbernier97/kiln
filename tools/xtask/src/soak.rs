//! The cross-core message soak test: boots Kiln with every core bouncing
//! messages for a set time and checks the core's own verdict.

use std::time::Duration;

use crate::Result;
use crate::build;
use crate::qemu::{self, Outcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub cores: u64,
    pub seconds: u64,
    pub messages: u64,
    pub lost: u64,
    pub out_of_order: u64,
    pub mismatched_pairs: u64,
    pub wake_ups: u64,
}

/// Reads the core's final line, `kiln: bounce: done, key=value ...`.
pub fn parse_summary(serial: &str) -> Option<Summary> {
    let line = serial.lines().find_map(|l| l.trim().strip_prefix("kiln: bounce: done, "))?;
    let value = |key: &str| -> Option<u64> {
        line.split_whitespace()
            .find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
    };
    Some(Summary {
        cores: value("cores")?,
        seconds: value("seconds")?,
        messages: value("messages")?,
        lost: value("lost")?,
        out_of_order: value("out_of_order")?,
        mismatched_pairs: value("mismatched_pairs")?,
        wake_ups: value("wake_ups")?,
    })
}

/// Runs the test for `seconds` on `cores` cores. Fails unless the core
/// reports success and its summary shows nothing lost or out of order.
/// `extra` is added to the core's command line.
pub fn run(seconds: u64, cores: u32, extra: &str, echo: bool) -> Result<Summary> {
    let image = build::image_with_cmdline(
        &format!("bounce-{seconds}-{cores}"),
        &format!("mode=run selftest=bounce seconds={seconds} {extra}"),
    )?;
    let options = qemu::Options {
        cores,
        timeout: Duration::from_secs(seconds + 120),
        echo,
        ..Default::default()
    };
    let run = qemu::run(&image, &options)?;
    let summary = parse_summary(&run.serial);
    match (run.outcome, summary) {
        (Outcome::Pass, Some(s))
            if s.lost == 0 && s.out_of_order == 0 && s.mismatched_pairs == 0 && s.messages > 0 =>
        {
            Ok(s)
        }
        (outcome, summary) => Err(format!(
            "the message soak test failed: outcome {outcome:?}, summary {summary:?}\n{}",
            run.serial
        )
        .into()),
    }
}

/// What the program-memory stress test reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StressSummary {
    pub cores: u64,
    pub seconds: u64,
    pub programs: u64,
    pub errors: u64,
    pub workers_stuck: u64,
    pub frames_lost: u64,
}

/// Reads the core's final line, `kiln: memstress: done, key=value ...`.
pub fn parse_stress_summary(serial: &str) -> Option<StressSummary> {
    let line = serial.lines().find_map(|l| l.trim().strip_prefix("kiln: memstress: done, "))?;
    let value = |key: &str| -> Option<u64> {
        line.split_whitespace()
            .find_map(|word| word.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
    };
    Some(StressSummary {
        cores: value("cores")?,
        seconds: value("seconds")?,
        programs: value("programs")?,
        errors: value("errors")?,
        workers_stuck: value("workers_stuck")?,
        frames_lost: value("frames_lost")?,
    })
}

/// Runs the program-memory stress test for `seconds` on `cores` cores.
pub fn run_stress(seconds: u64, cores: u32, echo: bool) -> Result<StressSummary> {
    let image = build::image_with_cmdline(
        &format!("memstress-{seconds}-{cores}"),
        &format!("mode=run selftest=memstress seconds={seconds}"),
    )?;
    let options = qemu::Options {
        cores,
        timeout: Duration::from_secs(seconds + 120),
        echo,
        ..Default::default()
    };
    let run = qemu::run(&image, &options)?;
    let summary = parse_stress_summary(&run.serial);
    match (run.outcome, summary) {
        (Outcome::Pass, Some(s)) if s.errors == 0 && s.workers_stuck == 0 && s.programs > 0 => {
            Ok(s)
        }
        (outcome, summary) => Err(format!(
            "the memory stress test failed: outcome {outcome:?}, summary {summary:?}\n{}",
            run.serial
        )
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_cores_summary_line() {
        let serial = "kiln: bounce: starting, cores=4 tokens=4 seconds=60\n\
            kiln: bounce: core 0 received 10\n\
            kiln: bounce: done, cores=4 seconds=60 messages=1234 lost=0 out_of_order=0 mismatched_pairs=0 wake_ups=77\n";
        assert_eq!(
            parse_summary(serial),
            Some(Summary {
                cores: 4,
                seconds: 60,
                messages: 1234,
                lost: 0,
                out_of_order: 0,
                mismatched_pairs: 0,
                wake_ups: 77
            })
        );
        assert_eq!(parse_summary("kiln: bounce: starting, cores=4"), None);
        assert_eq!(parse_summary("kiln: bounce: done, cores=4 seconds=60"), None);
    }

    #[test]
    fn parses_the_stress_summary_line() {
        let serial = "kiln: memstress: done, cores=4 seconds=15 programs=999 errors=0 workers_stuck=0 frames_lost=3\n";
        assert_eq!(
            parse_stress_summary(serial),
            Some(StressSummary {
                cores: 4,
                seconds: 15,
                programs: 999,
                errors: 0,
                workers_stuck: 0,
                frames_lost: 3
            })
        );
        assert_eq!(parse_stress_summary("kiln: memstress: starting, cores=4"), None);
    }
}
