//! What Wasmtime needs from the system underneath it.
//!
//! Wasmtime's bare-metal build expects the embedder to define a set of C
//! functions named `wasmtime_*` (see `sys/custom/capi.rs` in its source).
//! This module defines them and forwards the ones that need the core to a
//! [`Platform`] the core installs at start-up.

use alloc::boxed::Box;
use core::ptr::{self, NonNull};
use core::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

/// What may be done with a range of memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reserved address space; any access faults.
    None,
    Read,
    ReadWrite,
    ReadExecute,
}

impl Access {
    /// Converts Wasmtime's protection bits (read 1, write 2, execute 4).
    /// Writable and executable together is refused.
    fn from_flags(flags: u32) -> Option<Access> {
        match flags {
            0 => Some(Access::None),
            1 => Some(Access::Read),
            2 | 3 => Some(Access::ReadWrite),
            4 | 5 => Some(Access::ReadExecute),
            _ => None,
        }
    }
}

/// Memory services the core provides to the runtime. They follow the
/// behaviour of `mmap`, `mprotect` and `munmap` on Linux, which is what
/// Wasmtime's interface is modelled on.
///
/// # Safety
/// An implementation must hand out address ranges nothing else uses, must
/// make memory read as zero when it first becomes accessible, and must
/// enforce the requested access.
pub unsafe trait Platform: Sync {
    /// The size of a page in bytes.
    fn page_size(&self) -> usize;

    /// Reserves `size` bytes of address space with [`Access::None`].
    fn reserve(&self, size: usize) -> Option<NonNull<u8>>;

    /// Changes the access of part of a reservation. Memory that becomes
    /// accessible for the first time reads as zero; memory that was already
    /// accessible keeps its contents.
    ///
    /// # Safety
    /// The range must lie inside a reservation made by `reserve`, and no
    /// running code may rely on the access being taken away.
    unsafe fn protect(&self, base: *mut u8, size: usize, access: Access) -> bool;

    /// Throws away the contents of part of a reservation and gives it the
    /// stated access; it reads as zero afterwards.
    ///
    /// # Safety
    /// As for `protect`, and nothing may still need the contents.
    unsafe fn reset(&self, base: *mut u8, size: usize, access: Access) -> bool;

    /// Reads one of the runtime's two per-thread values (`slot` is 0 or 1)
    /// for whatever is running on this CPU core now. The core keeps a pair
    /// per CPU core and swaps them when it switches tasks, so each task
    /// sees its own. They start as null.
    fn runtime_slot(&self, slot: usize) -> *mut u8;

    /// Sets one of the runtime's per-thread values.
    fn set_runtime_slot(&self, slot: usize, value: *mut u8);

    /// Gives back a reservation, or part of one, with everything in it.
    ///
    /// # Safety
    /// Nothing may use the range afterwards.
    unsafe fn release(&self, base: *mut u8, size: usize) -> bool;
}

static PLATFORM: AtomicPtr<&'static dyn Platform> = AtomicPtr::new(ptr::null_mut());

/// Installs the core's platform services. Call once, before any other use
/// of this crate.
pub fn install(platform: &'static dyn Platform) {
    let slot = Box::leak(Box::new(platform));
    PLATFORM.store(slot, Ordering::Release);
}

fn platform() -> &'static dyn Platform {
    let slot = PLATFORM.load(Ordering::Acquire);
    assert!(!slot.is_null(), "kiln-rt: no platform installed");
    // SAFETY: a non-null pointer was stored by `install` from a leaked box,
    // so it is valid for ever.
    unsafe { *slot }
}

const OK: i32 = 0;
const FAILED: i32 = -1;

fn status(ok: bool) -> i32 {
    if ok { OK } else { FAILED }
}

// ---- Virtual memory -------------------------------------------------------

#[unsafe(no_mangle)]
extern "C" fn wasmtime_page_size() -> usize {
    platform().page_size()
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_mmap_new(size: usize, prot_flags: u32, ret: &mut *mut u8) -> i32 {
    let Some(access) = Access::from_flags(prot_flags) else {
        return FAILED;
    };
    let Some(base) = platform().reserve(size) else {
        return FAILED;
    };
    // SAFETY: the range was reserved just now and is not in use yet.
    if access != Access::None && !unsafe { platform().protect(base.as_ptr(), size, access) } {
        // SAFETY: as above; nothing has been given the range.
        unsafe { platform().release(base.as_ptr(), size) };
        return FAILED;
    }
    *ret = base.as_ptr();
    OK
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_mmap_remap(addr: *mut u8, size: usize, prot_flags: u32) -> i32 {
    let Some(access) = Access::from_flags(prot_flags) else {
        return FAILED;
    };
    // SAFETY: Wasmtime calls this only for ranges it obtained from
    // `wasmtime_mmap_new` and whose contents it is discarding.
    status(unsafe { platform().reset(addr, size, access) })
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_munmap(ptr: *mut u8, size: usize) -> i32 {
    // SAFETY: Wasmtime calls this only for ranges it obtained from
    // `wasmtime_mmap_new` and no longer uses.
    status(unsafe { platform().release(ptr, size) })
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_mprotect(ptr: *mut u8, size: usize, prot_flags: u32) -> i32 {
    let Some(access) = Access::from_flags(prot_flags) else {
        return FAILED;
    };
    // SAFETY: Wasmtime calls this only for ranges it obtained from
    // `wasmtime_mmap_new`.
    status(unsafe { platform().protect(ptr, size, access) })
}

// "Memory images" let a system map a module's initial memory contents
// copy-on-write. Kiln does not have that yet. Storing a null image is the
// documented way to say so; Wasmtime then copies initial contents instead.

#[unsafe(no_mangle)]
extern "C" fn wasmtime_memory_image_new(_ptr: *const u8, _len: usize, ret: &mut *mut u8) -> i32 {
    *ret = ptr::null_mut();
    OK
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_memory_image_map_at(_image: *mut u8, _addr: *mut u8, _len: usize) -> i32 {
    // Never called, because no image is ever created.
    FAILED
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_memory_image_free(_image: *mut u8) {}

// ---- Traps ----------------------------------------------------------------

/// Wasmtime's trap handler: `(ip, fp, has_faulting_addr, faulting_addr)`.
type TrapHandler = extern "C" fn(usize, usize, bool, usize);

static TRAP_HANDLER: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
extern "C" fn wasmtime_init_traps(handler: TrapHandler) -> i32 {
    TRAP_HANDLER.store(handler as usize, Ordering::Release);
    OK
}

/// Tells the runtime about a CPU fault. The core calls this from its
/// exception handler with the address of the faulting instruction, the
/// frame pointer at that moment, and for a page fault the address that was
/// accessed.
///
/// If the fault happened in compiled WebAssembly code, this function **does
/// not return**: the runtime abandons the faulting code and continues in
/// the core function that called into the program, which sees the call end
/// with a trap. If the fault was not the program's, it returns, and the
/// fault is the core's own.
///
/// # Safety
/// Must be called on the stack the fault happened on (not an emergency
/// stack), since execution continues further up that same stack.
pub unsafe fn handle_fault(ip: usize, fp: usize, fault_address: Option<usize>) {
    let handler = TRAP_HANDLER.load(Ordering::Acquire);
    if handler == 0 {
        return;
    }
    // SAFETY: a non-zero value was stored by `wasmtime_init_traps` from a
    // function pointer of exactly this type.
    let handler: TrapHandler = unsafe { core::mem::transmute(handler) };
    handler(ip, fp, fault_address.is_some(), fault_address.unwrap_or(0));
}

// ---- Per-thread storage ---------------------------------------------------

// Wasmtime keeps one pointer per thread of execution (slot 0), and a second
// for component-model async (slot 1). The core stores them per CPU core and
// swaps them on every task switch.

#[unsafe(no_mangle)]
extern "C" fn wasmtime_tls_get(slot: usize) -> *mut u8 {
    platform().runtime_slot(slot)
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_tls_set(slot: usize, ptr: *mut u8) {
    platform().set_runtime_slot(slot, ptr);
}

// ---- Locks ----------------------------------------------------------------

// Wasmtime gives each lock one machine word, initially zero, to use as the
// embedder likes. These are spin locks: the core never switches tasks while
// a lock is held.

/// # Safety
/// `lock` must point to a live lock word, as Wasmtime guarantees.
unsafe fn word<'a>(lock: *mut usize) -> &'a AtomicUsize {
    // SAFETY: per this function's contract the pointer is valid; a `usize`
    // and an `AtomicUsize` have the same layout.
    unsafe { AtomicUsize::from_ptr(lock) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wasmtime_sync_lock_acquire(lock: *mut usize) {
    // SAFETY: Wasmtime passes a valid lock word.
    let word = unsafe { word(lock) };
    while word
        .compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wasmtime_sync_lock_release(lock: *mut usize) {
    // SAFETY: Wasmtime passes a valid lock word that it holds.
    unsafe { word(lock) }.store(0, Ordering::Release);
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_sync_lock_free(_lock: *mut usize) {}

/// Reader/writer lock word: the number of readers, or this value while a
/// writer holds it.
const WRITER: usize = usize::MAX;

#[unsafe(no_mangle)]
unsafe extern "C" fn wasmtime_sync_rwlock_read(lock: *mut usize) {
    // SAFETY: Wasmtime passes a valid lock word.
    let word = unsafe { word(lock) };
    loop {
        let readers = word.load(Ordering::Relaxed);
        if readers < WRITER - 1
            && word
                .compare_exchange_weak(readers, readers + 1, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        {
            return;
        }
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wasmtime_sync_rwlock_read_release(lock: *mut usize) {
    // SAFETY: Wasmtime passes a valid lock word it holds for reading.
    unsafe { word(lock) }.fetch_sub(1, Ordering::Release);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wasmtime_sync_rwlock_write(lock: *mut usize) {
    // SAFETY: Wasmtime passes a valid lock word.
    let word = unsafe { word(lock) };
    while word
        .compare_exchange_weak(0, WRITER, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wasmtime_sync_rwlock_write_release(lock: *mut usize) {
    // SAFETY: Wasmtime passes a valid lock word it holds for writing.
    unsafe { word(lock) }.store(0, Ordering::Release);
}

#[unsafe(no_mangle)]
extern "C" fn wasmtime_sync_rwlock_free(_lock: *mut usize) {}
