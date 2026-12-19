//! The bootable Kiln core. Everything of substance is in the library; this
//! file only provides the entry point the boot loader jumps to.
//!
//! On the build machine this file compiles to an empty program so that
//! `cargo test` and `cargo clippy` work across the whole workspace.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

/// Where the boot loader jumps to. It provides a stack and has interrupts
/// switched off.
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
extern "C" fn _start() -> ! {
    kiln_core::boot::entry()
}
