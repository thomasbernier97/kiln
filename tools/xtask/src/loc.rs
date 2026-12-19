//! Counts the lines of Rust in the trusted core and enforces the budget.
//!
//! A line counts if it is not blank and is not only a `//` comment. Lines
//! are split into test code and everything else, and only the "everything
//! else" number is held to the budget. See
//! docs/decisions/0004-line-budget-excludes-tests.md.
//!
//! Test code is recognised by how Kiln writes tests:
//!
//! - a block that follows `#[cfg(test)]` (host unit tests);
//! - a `core_test! { ... }` block (a test that runs inside the booted core);
//! - a `mod tests { ... }` block (a module holding either kind).

use std::fs;
use std::ops::AddAssign;
use std::path::Path;

use crate::{Result, workspace_root};

/// The most non-test Rust the trusted core may contain.
pub const BUDGET: usize = 25_000;

/// The folders that make up the trusted core.
pub const TRUSTED: &[&str] = &["core", "rt"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lines {
    /// Code that is part of the running core.
    pub code: usize,
    /// Tests.
    pub tests: usize,
}

impl AddAssign for Lines {
    fn add_assign(&mut self, other: Lines) {
        self.code += other.code;
        self.tests += other.tests;
    }
}

/// True if `line` (already trimmed) opens a block of test code.
fn starts_test_block(line: &str, after_cfg_test: bool) -> bool {
    after_cfg_test
        || line.starts_with("core_test! {")
        || line.starts_with("crate::core_test! {")
        || line.starts_with("mod tests {")
        || line.starts_with("pub mod tests {")
}

pub fn count_text(text: &str) -> Lines {
    let mut lines = Lines::default();
    // How many `{` are open inside the current test block; 0 means not in one.
    let mut test_depth: usize = 0;
    let mut after_cfg_test = false;

    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let opens = line.matches('{').count();
        let closes = line.matches('}').count();

        if test_depth > 0 {
            lines.tests += 1;
            test_depth = (test_depth + opens).saturating_sub(closes);
            continue;
        }
        if line == "#[cfg(test)]" {
            lines.tests += 1;
            after_cfg_test = true;
            continue;
        }
        if starts_test_block(line, after_cfg_test) {
            lines.tests += 1;
            // Other attributes may sit between `#[cfg(test)]` and the item.
            if !(after_cfg_test && line.starts_with("#[")) {
                after_cfg_test = false;
                test_depth = opens.saturating_sub(closes);
            }
            continue;
        }
        lines.code += 1;
    }
    lines
}

fn count_dir(dir: &Path) -> Result<Lines> {
    let mut total = Lines::default();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            total += count_dir(&path)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            total += count_text(&fs::read_to_string(&path)?);
        }
    }
    Ok(total)
}

pub struct Count {
    pub per_dir: Vec<(&'static str, Lines)>,
    pub total: Lines,
}

pub fn count() -> Result<Count> {
    let root = workspace_root();
    let mut per_dir = Vec::new();
    let mut total = Lines::default();
    for dir in TRUSTED {
        let lines = count_dir(&root.join(dir))?;
        total += lines;
        per_dir.push((*dir, lines));
    }
    Ok(Count { per_dir, total })
}

/// The budget applies to non-test code only.
pub fn within_budget(total: Lines) -> bool {
    total.code <= BUDGET
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(code: usize, tests: usize) -> Lines {
        Lines { code, tests }
    }

    #[test]
    fn blank_lines_and_comments_do_not_count() {
        let text = "// comment\n\nfn main() {\n    //! doc\n    let x = 1; // trailing\n}\n   \n";
        assert_eq!(count_text(text), lines(3, 0));
    }

    #[test]
    fn host_test_modules_count_as_tests() {
        let text = "\
fn real() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks() {
        if true {
            real();
        }
    }
}

fn also_real() {}
";
        assert_eq!(count_text(text), lines(2, 10));
    }

    #[test]
    fn in_core_tests_count_as_tests() {
        let text = "\
fn real() {}
crate::core_test! {
    fn works() {
        assert!(true);
    }
}
core_test! {
    fn also_works() {}
}
fn more() {}
";
        assert_eq!(count_text(text), lines(2, 8));
    }

    #[test]
    fn test_modules_without_cfg_test_count_as_tests() {
        let text = "\
#[cfg(target_os = \"none\")]
mod tests {
    crate::core_test! {
        fn works() {}
    }
}
fn real() {}
";
        // The attribute line above the module is counted as code: one line.
        assert_eq!(count_text(text), lines(2, 5));
    }

    #[test]
    fn cfg_test_on_a_single_item_covers_just_that_item() {
        let text = "\
#[cfg(test)]
#[allow(dead_code)]
fn helper() {
    let _ = 1;
}
fn real() {}
#[cfg(test)]
use std::vec::Vec;
fn real_too() {}
";
        assert_eq!(count_text(text), lines(2, 7));
    }

    #[test]
    fn budget_applies_to_code_only() {
        assert!(within_budget(lines(BUDGET, 1_000_000)));
        assert!(!within_budget(lines(BUDGET + 1, 0)));
    }
}
