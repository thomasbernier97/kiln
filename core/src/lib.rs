//! Kiln's trusted core.
//!
//! This crate is `no_std`. Parts that do not touch hardware also compile on
//! the build machine so they can be unit-tested there; parts that do are
//! only built for the bare-metal target (`target_os = "none"`).

#![no_std]

extern crate alloc;

#[cfg(target_arch = "x86_64")]
#[path = "../arch/x86_64/mod.rs"]
pub mod arch;

#[cfg(target_os = "none")]
pub mod benchmarks;
#[cfg(target_os = "none")]
pub mod boot;
#[cfg(target_os = "none")]
pub mod bounce;
pub mod clock;
pub mod cmdline;
#[cfg(target_os = "none")]
pub mod console;
pub mod limine;
#[cfg(target_os = "none")]
pub mod mail;
pub mod mem;
#[cfg(target_os = "none")]
pub mod memstress;
#[cfg(target_os = "none")]
pub mod percore;
#[cfg(target_os = "none")]
pub mod smp;
pub mod sync;
#[cfg(target_os = "none")]
pub mod task;
pub mod testing;
#[cfg(target_os = "none")]
pub mod wasm;
