//! The first PC serial port (COM1), a 16550 UART.

use super::port;

const COM1: u16 = 0x3f8;

/// Sets the port to 115200 baud, 8 data bits, no parity, one stop bit.
pub fn init() {
    // SAFETY: these are the standard set-up writes for a 16550 UART at the
    // standard COM1 address. On a machine without one they are ignored.
    unsafe {
        port::write_u8(COM1 + 1, 0x00); // no interrupts
        port::write_u8(COM1 + 3, 0x80); // open the speed setting
        port::write_u8(COM1, 0x01); // divisor low byte: 115200 baud
        port::write_u8(COM1 + 1, 0x00); // divisor high byte
        port::write_u8(COM1 + 3, 0x03); // 8 bits, no parity, 1 stop bit
        port::write_u8(COM1 + 2, 0xc7); // enable and clear the buffers
        port::write_u8(COM1 + 4, 0x0b); // ready to send
    }
}

/// Sends one byte, waiting briefly if the port is busy.
pub fn write_byte(byte: u8) {
    // SAFETY: reads the UART's status register and writes its data register,
    // both at the standard COM1 address; neither affects memory.
    unsafe {
        // Give up waiting after a while so a missing port cannot hang the core.
        for _ in 0..100_000 {
            if port::read_u8(COM1 + 5) & 0x20 != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        port::write_u8(COM1, byte);
    }
}
