//! The few Limine boot protocol structures the core uses, written out here
//! instead of depending on a crate.
//!
//! The core places "requests" in its own image. The boot loader finds them by
//! their magic numbers and fills in a pointer to a "response" before it jumps
//! to the core. Constants are copied from the protocol specification
//! (base revision 6).

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};

const COMMON_MAGIC: [u64; 2] = [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b];

/// Marks where the requests begin.
#[repr(C, align(8))]
pub struct RequestsStartMarker([u64; 4]);

impl RequestsStartMarker {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self([
            0xf6b8f4b39de7d1ae,
            0xfab91a6940fcb9cf,
            0x785c6ed015d3e316,
            0x181e920a7852b9d9,
        ])
    }
}

/// Marks where the requests end.
#[repr(C, align(8))]
pub struct RequestsEndMarker([u64; 2]);

impl RequestsEndMarker {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self([0xadc0e0531bb10d03, 0x9572709f31764c62])
    }
}

/// Tells the boot loader which revision of the protocol the core expects.
#[repr(C, align(8))]
pub struct BaseRevision(UnsafeCell<[u64; 3]>);

// SAFETY: the contents are written only by the boot loader, before any core
// code runs. After that they are only read.
unsafe impl Sync for BaseRevision {}

impl BaseRevision {
    pub const fn new(revision: u64) -> Self {
        Self(UnsafeCell::new([
            0xf9562b2d5c95a6c8,
            0x6a7b384944536bdc,
            revision,
        ]))
    }

    /// True if the boot loader accepted the requested revision. It signals
    /// this by overwriting the third word with zero.
    pub fn is_supported(&self) -> bool {
        // SAFETY: the pointer comes from a live static. The read is volatile
        // because the boot loader changed the value behind the compiler's
        // back; nothing writes it once the core is running.
        unsafe { self.0.get().read_volatile()[2] == 0 }
    }
}

/// A request with no extra fields.
#[repr(C, align(8))]
pub struct Request<T: 'static> {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const T>,
}

// SAFETY: as for `BaseRevision`: written only by the boot loader before the
// core starts, read-only afterwards.
unsafe impl<T> Sync for Request<T> {}

impl<T> Request<T> {
    pub const fn new(id: [u64; 2]) -> Self {
        Self {
            id: [COMMON_MAGIC[0], COMMON_MAGIC[1], id[0], id[1]],
            revision: 0,
            response: UnsafeCell::new(core::ptr::null()),
        }
    }

    /// The boot loader's answer, or `None` if it did not give one.
    pub fn response(&self) -> Option<&'static T> {
        // SAFETY: the pointer is either still null or was set by the boot
        // loader to a response of type `T` in memory the protocol reserves
        // for the core ("bootloader reclaimable"), which the core never
        // reuses. The read is volatile because the write happened outside
        // the compiler's view.
        unsafe { self.response.get().read_volatile().as_ref() }
    }
}

/// Request ID: the command line from the boot loader's configuration file.
pub const CMDLINE: [u64; 2] = [0x4b161536e598651e, 0xb390ad4a2f1f303a];

#[repr(C)]
pub struct CmdlineResponse {
    revision: u64,
    cmdline: *const c_char,
}

impl CmdlineResponse {
    /// The command line, or an empty string if it is missing or not UTF-8.
    pub fn as_str(&self) -> &'static str {
        if self.cmdline.is_null() {
            return "";
        }
        // SAFETY: the protocol says this points to a zero-terminated string
        // in memory that stays valid (see `Request::response`).
        let text = unsafe { CStr::from_ptr(self.cmdline) };
        text.to_str().unwrap_or("")
    }
}

/// Request ID: the offset of the "direct map", where the boot loader has
/// mapped physical memory into the upper half of the address space.
pub const DIRECT_MAP: [u64; 2] = [0x48dcf1cb8ad2b852, 0x63984e959a98244b];

#[repr(C)]
pub struct DirectMapResponse {
    revision: u64,
    /// Physical address `p` is readable at virtual address `offset + p`.
    pub offset: u64,
}

/// Request ID: the map of physical memory.
pub const MEMORY_MAP: [u64; 2] = [0x67cf3d9d378a806f, 0xe304acdfc50c3c62];

#[repr(C)]
pub struct MemoryMapResponse {
    revision: u64,
    entry_count: u64,
    entries: *const *const MemoryMapEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct MemoryMapEntry {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

impl MemoryMapEntry {
    /// Free memory the core may use.
    pub const USABLE: u64 = 0;
    pub const RESERVED: u64 = 1;
    pub const ACPI_RECLAIMABLE: u64 = 2;
    pub const ACPI_NVS: u64 = 3;
    pub const BAD_MEMORY: u64 = 4;
    /// Holds the boot loader's responses and the boot stack.
    pub const BOOTLOADER_RECLAIMABLE: u64 = 5;
    /// Holds the core itself.
    pub const EXECUTABLE_AND_MODULES: u64 = 6;
    pub const FRAMEBUFFER: u64 = 7;
    pub const RESERVED_MAPPED: u64 = 8;

    pub const fn end(&self) -> u64 {
        self.base + self.length
    }
}

impl MemoryMapResponse {
    /// The entries, sorted by base address.
    pub fn entries(&self) -> impl Iterator<Item = &'static MemoryMapEntry> + Clone {
        // SAFETY: the protocol says `entries` points to `entry_count` valid
        // pointers to entries, all in memory that stays valid (see
        // `Request::response`).
        let pointers =
            unsafe { core::slice::from_raw_parts(self.entries, self.entry_count as usize) };
        // SAFETY: as above, each pointer is to a valid entry.
        pointers.iter().map(|entry| unsafe { &**entry })
    }
}

/// Request ID: where the core was loaded.
pub const EXECUTABLE_ADDRESS: [u64; 2] = [0x71ba76863cc55f63, 0xb2644a48c516a487];

#[repr(C)]
pub struct ExecutableAddressResponse {
    revision: u64,
    pub physical_base: u64,
    pub virtual_base: u64,
}

/// Request ID: the boot loader's own timings.
pub const BOOTLOADER_PERFORMANCE: [u64; 2] = [0x6b50ad9bf36d13ad, 0xdc4c7e88fc759e17];

/// Times in microseconds, all measured from the same arbitrary starting
/// point.
#[repr(C)]
pub struct BootloaderPerformanceResponse {
    revision: u64,
    /// When the machine was reset.
    pub reset_usec: u64,
    /// When the boot loader started.
    pub init_usec: u64,
    /// When the boot loader handed over to the core.
    pub exec_usec: u64,
}

/// Request ID: the boot loader's estimate of the time-stamp counter's rate.
pub const TSC_FREQUENCY: [u64; 2] = [0x10f2ee1d87d195e4, 0xf747a2b78f6ddb31];

#[repr(C)]
pub struct TscFrequencyResponse {
    revision: u64,
    /// Ticks per second.
    pub frequency: u64,
}

/// Asks the boot loader for a boot stack of at least `stack_size` bytes.
#[repr(C, align(8))]
pub struct StackSizeRequest {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const u64>,
    stack_size: u64,
}

// SAFETY: as for `Request`.
unsafe impl Sync for StackSizeRequest {}

impl StackSizeRequest {
    pub const fn new(stack_size: u64) -> Self {
        Self {
            id: [
                COMMON_MAGIC[0],
                COMMON_MAGIC[1],
                0x224ef0460a8e8926,
                0xe1cb0fc25f46ea3d,
            ],
            revision: 0,
            response: UnsafeCell::new(core::ptr::null()),
            stack_size,
        }
    }

    /// True if the boot loader honoured the request.
    pub fn granted(&self) -> bool {
        // SAFETY: as for `Request::response`; only the pointer is read.
        unsafe { !self.response.get().read_volatile().is_null() }
    }
}

/// Asks the boot loader for the extra files ("modules") listed in its
/// configuration. Kiln uses them to carry precompiled programs.
#[repr(C, align(8))]
pub struct ModuleRequest {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const ModuleResponse>,
    internal_module_count: u64,
    internal_modules: *const u8,
}

// SAFETY: as for `Request`.
unsafe impl Sync for ModuleRequest {}

impl ModuleRequest {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            id: [
                COMMON_MAGIC[0],
                COMMON_MAGIC[1],
                0x3e7e279702be32af,
                0xca1c4f3bd1280cee,
            ],
            revision: 0,
            response: UnsafeCell::new(core::ptr::null()),
            internal_module_count: 0,
            internal_modules: core::ptr::null(),
        }
    }

    /// The modules the boot loader loaded.
    pub fn modules(&self) -> impl Iterator<Item = BootFile> {
        // SAFETY: as for `Request::response`.
        let response = unsafe { self.response.get().read_volatile().as_ref() };
        let files: &'static [*const File] = match response {
            // SAFETY: the protocol says `modules` points to `module_count`
            // valid pointers, in memory that stays valid.
            Some(r) => unsafe { core::slice::from_raw_parts(r.modules, r.module_count as usize) },
            None => &[],
        };
        // SAFETY: each pointer is to a valid file record whose `address`,
        // `size` and `path` describe memory the boot loader loaded and that
        // the memory map marks as holding the core and its modules, which
        // the core never reuses.
        files.iter().map(|file| unsafe {
            let file = &**file;
            BootFile {
                path: CStr::from_ptr(file.path).to_str().unwrap_or(""),
                contents: core::slice::from_raw_parts(file.address, file.size as usize),
            }
        })
    }
}

#[repr(C)]
struct ModuleResponse {
    revision: u64,
    module_count: u64,
    modules: *const *const File,
}

/// The start of the protocol's file record; later fields are not used.
#[repr(C)]
struct File {
    revision: u64,
    address: *const u8,
    size: u64,
    path: *const c_char,
}

/// A file the boot loader loaded into memory.
#[derive(Clone, Copy)]
pub struct BootFile {
    pub path: &'static str,
    pub contents: &'static [u8],
}

/// Asks the boot loader to start the machine's other CPU cores and park
/// them until the core gives each somewhere to go.
#[repr(C, align(8))]
pub struct MpRequest {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const MpResponse>,
    flags: u64,
}

// SAFETY: as for `Request`.
unsafe impl Sync for MpRequest {}

impl MpRequest {
    /// Flag: leave the interrupt controllers in x2APIC mode.
    const X2APIC: u64 = 1;

    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            id: [
                COMMON_MAGIC[0],
                COMMON_MAGIC[1],
                0x95a67b819a1b857e,
                0xa0b61b723b6a73e0,
            ],
            revision: 0,
            response: UnsafeCell::new(core::ptr::null()),
            flags: Self::X2APIC,
        }
    }

    pub fn response(&self) -> Option<&'static MpResponse> {
        // SAFETY: as for `Request::response`.
        unsafe { self.response.get().read_volatile().as_ref() }
    }
}

#[repr(C)]
pub struct MpResponse {
    revision: u64,
    flags: u32,
    /// The hardware identifier of the core that booted the machine.
    pub boot_core_apic_id: u32,
    cpu_count: u64,
    cpus: *const *const MpCpu,
}

impl MpResponse {
    /// Every CPU core, including the one that booted the machine.
    pub fn cpus(&self) -> impl Iterator<Item = &'static MpCpu> {
        // SAFETY: the protocol says `cpus` points to `cpu_count` valid
        // pointers, each to a record that stays valid.
        let pointers = unsafe { core::slice::from_raw_parts(self.cpus, self.cpu_count as usize) };
        // SAFETY: as above.
        pointers.iter().map(|cpu| unsafe { &**cpu })
    }
}

/// One CPU core as the boot loader describes it.
#[repr(C)]
pub struct MpCpu {
    processor_id: u32,
    /// The hardware identifier of this core.
    pub apic_id: u32,
    reserved: u64,
    goto_address: core::sync::atomic::AtomicU64,
    extra_argument: core::sync::atomic::AtomicU64,
}

impl MpCpu {
    /// Releases a parked core: it jumps to `entry`, on a stack the boot
    /// loader provides, with a pointer to this record as its argument.
    /// `argument` can be read back with [`MpCpu::argument`].
    ///
    /// # Safety
    /// The core must be one the boot loader parked and that has not been
    /// started yet, and `entry` must be prepared to run on it.
    pub unsafe fn start(&self, entry: extern "C" fn(&'static MpCpu) -> !, argument: u64) {
        use core::sync::atomic::Ordering;
        self.extra_argument.store(argument, Ordering::SeqCst);
        // The parked core watches this field; the write releases it.
        self.goto_address
            .store(entry as usize as u64, Ordering::SeqCst);
    }

    pub fn argument(&self) -> u64 {
        self.extra_argument
            .load(core::sync::atomic::Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, size_of};

    #[test]
    fn layouts_match_the_protocol() {
        assert_eq!(size_of::<RequestsStartMarker>(), 32);
        assert_eq!(size_of::<RequestsEndMarker>(), 16);
        assert_eq!(size_of::<BaseRevision>(), 24);
        assert_eq!(size_of::<Request<CmdlineResponse>>(), 48);
        assert_eq!(align_of::<Request<CmdlineResponse>>(), 8);
        assert_eq!(size_of::<CmdlineResponse>(), 16);
        assert_eq!(size_of::<DirectMapResponse>(), 16);
        assert_eq!(size_of::<MemoryMapResponse>(), 24);
        assert_eq!(size_of::<MemoryMapEntry>(), 24);
        assert_eq!(size_of::<ExecutableAddressResponse>(), 24);
        assert_eq!(size_of::<BootloaderPerformanceResponse>(), 32);
        assert_eq!(size_of::<TscFrequencyResponse>(), 16);
        assert_eq!(size_of::<StackSizeRequest>(), 56);
        assert_eq!(size_of::<ModuleRequest>(), 64);
        assert_eq!(size_of::<MpRequest>(), 56);
        assert_eq!(size_of::<MpResponse>(), 32);
        assert_eq!(size_of::<MpCpu>(), 32);
        assert!(ModuleRequest::new().modules().next().is_none());
    }

    #[test]
    fn untouched_request_has_no_response() {
        let request: Request<CmdlineResponse> = Request::new(CMDLINE);
        assert!(request.response().is_none());
        assert_eq!(request.id[0], 0xc7b1dd30df4c8b88);
        assert_eq!(request.id[2], CMDLINE[0]);
    }

    #[test]
    fn base_revision_reports_acceptance() {
        let revision = BaseRevision::new(6);
        assert!(!revision.is_supported());
        // What the boot loader does when it accepts the revision.
        unsafe { (*revision.0.get())[2] = 0 };
        assert!(revision.is_supported());
    }
}
