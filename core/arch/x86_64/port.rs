//! Legacy I/O ports.

use core::arch::asm;

/// # Safety
/// Writing to an I/O port can change device state. The caller must know what
/// device is at `port` and that the write is acceptable.
pub unsafe fn write_u8(port: u16, value: u8) {
    // SAFETY: the instruction touches no memory; the caller vouches for the
    // effect on the device.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags))
    };
}

/// # Safety
/// As for [`write_u8`].
pub unsafe fn write_u32(port: u16, value: u32) {
    // SAFETY: as for `write_u8`.
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags))
    };
}

/// # Safety
/// Reading an I/O port can have side effects on a device. The caller must
/// know what device is at `port`.
pub unsafe fn read_u8(port: u16) -> u8 {
    let value: u8;
    // SAFETY: the instruction touches no memory; the caller vouches for the
    // effect on the device.
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags))
    };
    value
}
