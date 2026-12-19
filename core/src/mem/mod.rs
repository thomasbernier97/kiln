//! Memory management.

pub mod frame;

#[cfg(target_os = "none")]
mod physical;
#[cfg(target_os = "none")]
mod space;
#[cfg(target_os = "none")]
pub use physical::*;
#[cfg(target_os = "none")]
pub use space::*;
