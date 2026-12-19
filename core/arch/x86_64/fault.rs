//! Names and decoding for processor exceptions. Pure logic, no hardware.

use core::fmt;

/// The plain name of a processor exception.
pub fn exception_name(vector: u8) -> &'static str {
    match vector {
        0 => "divide error",
        1 => "debug exception",
        2 => "non-maskable interrupt",
        3 => "breakpoint",
        4 => "overflow",
        5 => "bound range exceeded",
        6 => "invalid instruction",
        7 => "floating point not available",
        8 => "double fault",
        9 => "coprocessor segment overrun",
        10 => "invalid task state segment",
        11 => "segment not present",
        12 => "stack segment fault",
        13 => "general protection fault",
        14 => "page fault",
        16 => "x87 floating-point error",
        17 => "alignment check",
        18 => "machine check",
        19 => "SIMD floating-point error",
        20 => "virtualization exception",
        21 => "control protection exception",
        28 => "hypervisor injection exception",
        29 => "VMM communication exception",
        30 => "security exception",
        15 | 22..=27 | 31 => "reserved exception",
        _ => "unexpected interrupt",
    }
}

/// True if the CPU pushes an error code for this exception.
pub const fn has_error_code(vector: u8) -> bool {
    matches!(vector, 8 | 10..=14 | 17 | 21 | 29 | 30)
}

/// What a page fault's error code says about the access that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFault {
    /// The page was mapped but the access was not allowed. If false, nothing
    /// was mapped there.
    pub protection: bool,
    pub write: bool,
    pub user_mode: bool,
    /// A page-table entry had a reserved bit set: the tables are corrupt.
    pub reserved_bit: bool,
    /// The CPU was fetching an instruction, not reading or writing data.
    pub execute: bool,
}

impl PageFault {
    pub const fn from_error_code(code: u64) -> Self {
        Self {
            protection: code & 1 != 0,
            write: code & 2 != 0,
            user_mode: code & 4 != 0,
            reserved_bit: code & 8 != 0,
            execute: code & 16 != 0,
        }
    }

    /// One sentence saying what went wrong at `address`.
    pub fn describe(self, address: u64) -> PageFaultSentence {
        PageFaultSentence {
            fault: self,
            address,
        }
    }
}

pub struct PageFaultSentence {
    fault: PageFault,
    address: u64,
}

impl fmt::Display for PageFaultSentence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let who = if self.fault.user_mode {
            "user-mode code"
        } else {
            "supervisor-mode code"
        };
        let action = if self.fault.execute {
            "run code at"
        } else if self.fault.write {
            "write to"
        } else {
            "read from"
        };
        write!(
            f,
            "{who} tried to {action} address {:#018x}, ",
            self.address
        )?;
        if self.fault.reserved_bit {
            f.write_str("and the page tables for it are corrupt (reserved bit set)")
        } else if self.fault.protection {
            f.write_str("which is mapped but does not allow that")
        } else if self.address < 0x1000 {
            f.write_str("which is not mapped (a null pointer)")
        } else {
            f.write_str("which is not mapped")
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::ToString;

    #[test]
    fn names_cover_the_important_exceptions() {
        assert_eq!(exception_name(0), "divide error");
        assert_eq!(exception_name(6), "invalid instruction");
        assert_eq!(exception_name(8), "double fault");
        assert_eq!(exception_name(13), "general protection fault");
        assert_eq!(exception_name(14), "page fault");
        assert_eq!(exception_name(15), "reserved exception");
        assert_eq!(exception_name(32), "unexpected interrupt");
        assert_eq!(exception_name(255), "unexpected interrupt");
    }

    #[test]
    fn error_code_vectors_match_the_cpu_manual() {
        let with: std::vec::Vec<u8> = (0..=255).filter(|v| has_error_code(*v)).collect();
        assert_eq!(with, [8, 10, 11, 12, 13, 14, 17, 21, 29, 30]);
    }

    #[test]
    fn decodes_page_fault_error_codes() {
        let f = PageFault::from_error_code(0b00010);
        assert!(f.write && !f.protection && !f.user_mode && !f.execute && !f.reserved_bit);
        let f = PageFault::from_error_code(0b10001);
        assert!(f.execute && f.protection && !f.write);
    }

    #[test]
    fn describes_page_faults_in_plain_words() {
        assert_eq!(
            PageFault::from_error_code(2)
                .describe(0x1234_5678_9000)
                .to_string(),
            "supervisor-mode code tried to write to address 0x0000123456789000, which is not mapped"
        );
        assert_eq!(
            PageFault::from_error_code(0).describe(8).to_string(),
            "supervisor-mode code tried to read from address 0x0000000000000008, \
             which is not mapped (a null pointer)"
        );
        assert_eq!(
            PageFault::from_error_code(0b10001)
                .describe(0xffff_8000_0000_0000)
                .to_string(),
            "supervisor-mode code tried to run code at address 0xffff800000000000, \
             which is mapped but does not allow that"
        );
        assert!(
            PageFault::from_error_code(0b1001)
                .describe(0x5000)
                .to_string()
                .contains("corrupt")
        );
    }
}
