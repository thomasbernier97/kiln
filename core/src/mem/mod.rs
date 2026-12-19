//! Memory management.

pub mod frame;
pub mod heap;
pub mod pool;
pub mod ranges;

#[cfg(target_os = "none")]
mod core_heap;
#[cfg(target_os = "none")]
mod physical;
#[cfg(target_os = "none")]
mod space;
#[cfg(target_os = "none")]
pub mod stacks;
#[cfg(target_os = "none")]
pub use core_heap::heap_stats;
#[cfg(target_os = "none")]
pub use physical::*;
#[cfg(target_os = "none")]
pub use space::*;
