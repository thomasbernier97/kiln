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
