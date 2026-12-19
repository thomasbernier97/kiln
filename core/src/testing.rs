//! Tests that run inside the booted core.
//!
//! A test is declared with [`core_test!`] anywhere in the core. The linker
//! gathers them into one list (see `core/linker.ld`), and booting with
//! `mode=test` runs them all. A test fails by panicking; the panic handler
//! reports which test was running and ends the run as a failure.

/// One in-core test.
#[repr(C)]
pub struct TestCase {
    pub name: &'static str,
    pub run: fn(),
}

/// Declares a test that runs inside the booted core:
///
/// ```ignore
/// core_test! {
///     fn adds_up() {
///         assert_eq!(1 + 1, 2);
///     }
/// }
/// ```
///
/// On the build machine it expands to nothing.
#[macro_export]
macro_rules! core_test {
    ($(#[$attr:meta])* fn $name:ident() $body:block) => {
        #[cfg(target_os = "none")]
        $(#[$attr])*
        fn $name() $body

        #[cfg(target_os = "none")]
        const _: () = {
            #[used]
            #[unsafe(link_section = ".kiln_tests")]
            static CASE: $crate::testing::TestCase = $crate::testing::TestCase {
                name: concat!(module_path!(), "::", stringify!($name)),
                run: $name,
            };
        };
    };
}

#[cfg(target_os = "none")]
mod runner {
    use core::sync::atomic::{AtomicUsize, Ordering};

    use super::TestCase;
    use crate::{print, println};

    unsafe extern "C" {
        static __kiln_tests_start: u8;
        static __kiln_tests_end: u8;
    }

    const NONE: usize = usize::MAX;
    static RUNNING: AtomicUsize = AtomicUsize::new(NONE);

    /// Every test in the core.
    pub fn all() -> &'static [TestCase] {
        // SAFETY: the linker script places every `TestCase` (and nothing
        // else) between these two symbols, aligned for `TestCase`, in
        // read-only memory that lives as long as the core.
        unsafe {
            let start = (&raw const __kiln_tests_start).cast::<TestCase>();
            let end = (&raw const __kiln_tests_end).cast::<TestCase>();
            core::slice::from_raw_parts(start, end.offset_from_unsigned(start))
        }
    }

    /// Runs every test and returns how many there were. Does not return if
    /// one fails.
    pub fn run_all() -> usize {
        let tests = all();
        println!("kiln: running {} in-core tests", tests.len());
        for (index, test) in tests.iter().enumerate() {
            print!("test {} ... ", test.name);
            RUNNING.store(index, Ordering::Relaxed);
            (test.run)();
            RUNNING.store(NONE, Ordering::Relaxed);
            println!("ok");
        }
        println!("kiln: test result: ok. {} passed", tests.len());
        tests.len()
    }

    /// The name of the test that is running now, if any.
    pub fn running() -> Option<&'static str> {
        all()
            .get(RUNNING.load(Ordering::Relaxed))
            .map(|test| test.name)
    }
}

#[cfg(target_os = "none")]
pub use runner::{all, run_all, running};

core_test! {
    fn the_test_runner_runs_tests() {
        assert!(running().is_some_and(|name| name.ends_with("the_test_runner_runs_tests")));
        assert!(!all().is_empty());
    }
}
