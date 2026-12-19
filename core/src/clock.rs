//! The core's clock.
//!
//! Time comes from the CPU's time-stamp counter, which counts at a fixed
//! but unknown rate. At start-up the core measures that rate against a
//! timer chip whose rate is known ("calibration"). After that, reading the
//! time is a single cheap instruction plus a multiplication.

/// Converts between counter ticks and nanoseconds for a given tick rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickRate {
    hz: u64,
    /// Nanoseconds per tick, as a fixed-point number with 32 fraction bits.
    ns_per_tick: u64,
    /// Ticks per nanosecond, likewise.
    ticks_per_ns: u64,
}

impl TickRate {
    /// `hz` is ticks per second. Rates below 1 kHz or above 1 THz are
    /// refused: no time-stamp counter is that slow or fast, and the limits
    /// keep the fixed-point numbers in range.
    pub const fn new(hz: u64) -> Option<Self> {
        if hz < 1_000 || hz > 1_000_000_000_000 {
            return None;
        }
        Some(Self {
            hz,
            ns_per_tick: ((1_000_000_000u128 << 32) / hz as u128) as u64,
            ticks_per_ns: (((hz as u128) << 32) / 1_000_000_000) as u64,
        })
    }

    pub const fn hz(&self) -> u64 {
        self.hz
    }

    pub const fn ticks_to_ns(&self, ticks: u64) -> u64 {
        ((ticks as u128 * self.ns_per_tick as u128) >> 32) as u64
    }

    pub const fn ns_to_ticks(&self, ns: u64) -> u64 {
        ((ns as u128 * self.ticks_per_ns as u128) >> 32) as u64
    }
}

/// The rate of the legacy PC timer chip (the "PIT"), in ticks per second.
pub const PIT_HZ: u64 = 1_193_182;

/// The counter rate implied by seeing `counter_ticks` go by during
/// `pit_ticks` ticks of the timer chip.
pub const fn rate_from_sample(counter_ticks: u64, pit_ticks: u64) -> u64 {
    (counter_ticks as u128 * PIT_HZ as u128 / pit_ticks as u128) as u64
}

#[cfg(target_os = "none")]
mod running {
    use core::sync::atomic::{AtomicU64, Ordering};

    use super::{TickRate, rate_from_sample};
    use crate::arch;

    static HZ: AtomicU64 = AtomicU64::new(0);

    /// Timer-chip ticks per calibration sample: about 5 milliseconds.
    const SAMPLE_PIT_TICKS: u16 = 5966;
    const SAMPLES: usize = 3;

    /// Measures the counter's rate once more and returns it.
    pub fn measure_hz(pit_ticks: u16, samples: usize) -> u64 {
        // Anything that delays the measurement (the virtual machine being
        // paused, say) makes a sample too long, never too short, so the
        // shortest sample is the most accurate.
        let shortest = (0..samples)
            .map(|_| arch::timestamp_ticks_during(pit_ticks))
            .min()
            .unwrap_or(0);
        rate_from_sample(shortest, u64::from(pit_ticks))
    }

    /// Calibrates the clock. Called once at start-up; takes about 15 ms.
    pub fn init() {
        let hz = measure_hz(SAMPLE_PIT_TICKS, SAMPLES);
        assert!(
            TickRate::new(hz).is_some(),
            "implausible time-stamp counter rate: {hz} Hz"
        );
        HZ.store(hz, Ordering::Relaxed);
    }

    /// The calibrated rate of the time-stamp counter.
    pub fn rate() -> TickRate {
        TickRate::new(HZ.load(Ordering::Relaxed)).expect("the clock is not calibrated")
    }

    /// Nanoseconds since the boot loader handed over to the core.
    pub fn now_ns() -> u64 {
        rate().ticks_to_ns(arch::timestamp() - crate::boot::entry_timestamp())
    }

    /// Waits for `ns` nanoseconds by spinning.
    pub fn spin_for_ns(ns: u64) {
        let end = arch::timestamp() + rate().ns_to_ticks(ns);
        while arch::timestamp() < end {
            core::hint::spin_loop();
        }
    }

    crate::core_test! {
        fn clock_moves_forward() {
            let mut last = now_ns();
            for _ in 0..10_000 {
                let now = now_ns();
                assert!(now >= last);
                last = now;
            }
            assert!(last > 0);
        }
    }

    crate::core_test! {
        fn calibration_is_plausible_and_repeatable() {
            let hz = rate().hz();
            // Real CPUs' counters run between a few hundred MHz and ~6 GHz.
            assert!((200_000_000..10_000_000_000).contains(&hz), "{hz} Hz");
            // A fresh measurement over a different, longer interval agrees
            // with the start-up calibration to within 0.5%.
            let again = measure_hz(23_864, 3); // about 20 ms
            let difference = hz.abs_diff(again);
            assert!(difference * 200 < hz, "calibrated {hz} Hz, measured again {again} Hz");
        }
    }

    crate::core_test! {
        fn calibration_agrees_with_the_boot_loader() {
            // The boot loader makes its own estimate by its own method. It
            // may decline to give one; then there is nothing to compare.
            let Some(theirs) = crate::boot::boot_loader_tsc_hz() else {
                crate::print!("(no boot loader estimate) ");
                return;
            };
            let ours = rate().hz();
            assert!(ours.abs_diff(theirs) * 100 < ours, "core {ours} Hz, boot loader {theirs} Hz");
        }
    }

    crate::core_test! {
        fn spinning_waits_at_least_as_long_as_asked() {
            let before = now_ns();
            spin_for_ns(2_000_000);
            let waited = now_ns() - before;
            assert!((2_000_000..3_000_000).contains(&waited), "waited {waited} ns");
        }
    }
}

#[cfg(target_os = "none")]
pub use running::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_ticks_to_time() {
        let rate = TickRate::new(3_000_000_000).unwrap();
        assert_eq!(rate.hz(), 3_000_000_000);
        assert_eq!(rate.ticks_to_ns(0), 0);
        assert!(rate.ticks_to_ns(3_000_000_000).abs_diff(1_000_000_000) <= 1);
        assert!(rate.ticks_to_ns(3).abs_diff(1) <= 1);
        assert!(rate.ns_to_ticks(1_000_000_000).abs_diff(3_000_000_000) <= 3);
    }

    #[test]
    fn stays_accurate_over_a_year_of_uptime() {
        for hz in [
            1_000_000_000u64,
            2_496_000_000,
            3_792_873_000,
            5_700_000_000,
        ] {
            let rate = TickRate::new(hz).unwrap();
            let year_s = 365 * 24 * 3600;
            let ns = rate.ticks_to_ns(hz * year_s);
            let exact = year_s * 1_000_000_000;
            // Within one part in a hundred million: a third of a second a year.
            assert!(
                ns.abs_diff(exact) < exact / 100_000_000,
                "{hz} Hz: {ns} vs {exact}"
            );
            let ticks = rate.ns_to_ticks(exact);
            assert!(ticks.abs_diff(hz * year_s) < hz * year_s / 100_000_000);
        }
    }

    #[test]
    fn refuses_absurd_rates() {
        assert!(TickRate::new(0).is_none());
        assert!(TickRate::new(999).is_none());
        assert!(TickRate::new(u64::MAX).is_none());
        assert!(TickRate::new(1_000).is_some());
    }

    #[test]
    fn derives_rate_from_a_sample() {
        // 3 GHz counter observed for exactly 1/100 s of timer ticks.
        let pit_ticks = PIT_HZ / 100;
        let counter_ticks = 3_000_000_000 * pit_ticks / PIT_HZ;
        assert!(rate_from_sample(counter_ticks, pit_ticks).abs_diff(3_000_000_000) < 1_000);
        // No overflow with a long sample of a fast counter.
        assert!(rate_from_sample(6_000_000_000 * 60, PIT_HZ * 60).abs_diff(6_000_000_000) < 10);
    }
}
