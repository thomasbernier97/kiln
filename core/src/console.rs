//! Text output from the core. For now it goes to the first serial port.

use core::fmt::{self, Write};

use crate::arch;

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                arch::serial::write_byte(b'\r');
            }
            arch::serial::write_byte(byte);
        }
        Ok(())
    }
}

/// Writes fixed text with no formatting. For use where as little as
/// possible should be able to go wrong, such as a fault inside a fault.
pub fn write_str(text: &str) {
    let _ = Console.write_str(text);
}

/// Used by the `print!` and `println!` macros.
///
/// There is no lock yet: the core runs on one CPU with interrupts off.
#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    let _ = Console.write_fmt(args);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::console::_print(format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => { $crate::console::_print(format_args!("{}\n", format_args!($($arg)*))) };
}
