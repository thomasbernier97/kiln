//! The runtime boundary: the only code in Kiln that touches Wasmtime.
//!
//! - [`settings`] holds the engine configuration shared by the compiler on
//!   the build machine and the runtime in the core. The two must agree, or
//!   Wasmtime refuses to load the precompiled code.
//! - [`compile`] (build machine only) turns WebAssembly into native code.
//! - [`runtime`] loads and runs that native code.
//! - [`platform`] (core only) is what Wasmtime needs from the system it
//!   runs on: memory it can map and protect, and news of CPU faults. The
//!   core supplies these by implementing [`platform::Platform`].
//!
//! Nothing outside this crate names a Wasmtime type.

#![no_std]

extern crate alloc;

#[cfg(feature = "compile")]
pub mod compile;
#[cfg(target_os = "none")]
pub mod platform;
pub mod runtime;
pub mod settings;
