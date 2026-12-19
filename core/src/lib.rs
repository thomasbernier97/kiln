//! Kiln's trusted core.
//!
//! This crate is `no_std`. Parts that do not touch hardware also compile on
//! the build machine so they can be unit-tested there.

#![no_std]

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[path = "../arch/x86_64/mod.rs"]
pub mod arch;

pub mod cmdline;
#[cfg(target_os = "none")]
pub mod console;
pub mod limine;
