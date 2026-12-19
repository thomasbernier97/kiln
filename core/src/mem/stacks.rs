//! Stacks with guard zones, for the core itself and for every task.
//!
//! Each stack has its own 2 MiB slot of address space: the lower half is
//! never mapped (the guard zone) and the upper half is the stack. A stack
//! grows downwards, so running off its end lands in the guard zone and
//! faults instead of silently overwriting other memory.

use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use super::frame::FRAME_SIZE;
use super::physical::alloc_frames;
use super::space::with_core_space;
use crate::arch::paging::Access;
use crate::sync::SpinLock;

const REGION: u64 = 0xffff_d000_0000_0000;
const SLOT_SIZE: u64 = 2 * 1024 * 1024;
const GUARD_SIZE: u64 = 1024 * 1024;
const STACK_ORDER: usize = 8; // 2^8 frames = 1 MiB
pub const STACK_SIZE: u64 = FRAME_SIZE << STACK_ORDER;
/// Enough slots for 512 GiB of address space; far more than memory allows.
const MAX_SLOTS: u64 = 1 << 18;

/// A mapped stack. It stays mapped for ever and is reused.
#[derive(Debug)]
pub struct Stack {
    bottom: u64,
}

impl Stack {
    /// The lowest address of the stack; the guard zone is just below.
    pub fn bottom(&self) -> u64 {
        self.bottom
    }

    /// One past the highest address: where the stack pointer starts.
    pub fn top(&self) -> u64 {
        self.bottom + STACK_SIZE
    }

    pub fn contains(&self, address: u64) -> bool {
        (self.bottom..self.top()).contains(&address)
    }
}

static NEXT_SLOT: AtomicU64 = AtomicU64::new(0);
static SPARE: SpinLock<Vec<Stack>> = SpinLock::new(Vec::new());

/// Returns a stack: a spare one if there is one, otherwise a new one.
pub fn alloc() -> Option<Stack> {
    if let Some(stack) = SPARE.lock().pop() {
        return Some(stack);
    }
    alloc_new()
}

/// Maps and returns a brand-new stack.
pub fn alloc_new() -> Option<Stack> {
    let slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
    if slot >= MAX_SLOTS {
        return None;
    }
    let bottom = REGION + slot * SLOT_SIZE + GUARD_SIZE;
    let phys = alloc_frames(STACK_ORDER)?;
    // SAFETY: the frames were just allocated and the slot's addresses are
    // used for nothing else, so the mapping aliases nothing in use.
    let mapped = unsafe {
        with_core_space(|space, mem| space.map(mem, bottom, phys, STACK_SIZE, Access::READ_WRITE))
    };
    mapped.ok().map(|()| Stack { bottom })
}

/// Gives a stack back for reuse.
///
/// # Safety
/// Nothing may be running on the stack or hold a pointer into it.
pub unsafe fn free(stack: Stack) {
    SPARE.lock().push(stack);
}

/// True if `address` is in the guard zone of any stack slot handed out so
/// far, which means a stack overflowed.
pub fn in_guard(address: u64) -> bool {
    let end = REGION + NEXT_SLOT.load(Ordering::Relaxed).min(MAX_SLOTS) * SLOT_SIZE;
    (REGION..end).contains(&address) && (address - REGION) % SLOT_SIZE < GUARD_SIZE
}
