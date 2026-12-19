//! The legacy PC interval timer (the "PIT", an 8254 chip). The core uses it
//! for one thing: as a known-rate reference when calibrating the clock.

use super::port;

const CHANNEL_2_DATA: u16 = 0x42;
const COMMAND: u16 = 0x43;
/// Bit 0 gates channel 2, bit 1 connects it to the speaker, bit 5 reads the
/// channel's output.
const CONTROL: u16 = 0x61;

/// Returns how many time-stamp counter ticks pass while the timer chip
/// counts `pit_ticks` ticks (at 1,193,182 per second).
pub fn timestamp_ticks_during(pit_ticks: u16) -> u64 {
    // SAFETY: these are the documented ports of the PC timer chip and its
    // gate. Channel 2 drives only the speaker, which is switched off here,
    // so reprogramming it disturbs nothing.
    unsafe {
        let control = port::read_u8(CONTROL);
        port::write_u8(CONTROL, (control & !0x02) | 0x01);
        // Channel 2, two-byte count, mode 0: output goes high at zero.
        port::write_u8(COMMAND, 0b1011_0000);
        port::write_u8(CHANNEL_2_DATA, pit_ticks as u8);
        port::write_u8(CHANNEL_2_DATA, (pit_ticks >> 8) as u8);
        let start = super::timestamp();
        while port::read_u8(CONTROL) & 0x20 == 0 {
            core::hint::spin_loop();
        }
        let end = super::timestamp();
        port::write_u8(CONTROL, control & !0x03);
        end - start
    }
}
