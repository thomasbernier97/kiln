//! Counts the lines of Rust in the trusted core and enforces the budget.
//!
//! A line counts if it is not blank and is not only a `//` comment.

use std::fs;
use std::path::Path;

use crate::{Result, workspace_root};

/// The most Rust the trusted core may contain.
pub const BUDGET: usize = 25_000;

/// The folders that make up the trusted core.
pub const TRUSTED: &[&str] = &["core", "rt"];

pub fn count_text(text: &str) -> usize {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("//"))
        .count()
}

fn count_dir(dir: &Path) -> Result<usize> {
    let mut total = 0;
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
    pub per_dir: Vec<(&'static str, usize)>,
    pub total: usize,
}

pub fn count() -> Result<Count> {
    let root = workspace_root();
    let mut per_dir = Vec::new();
    for dir in TRUSTED {
        per_dir.push((*dir, count_dir(&root.join(dir))?));
    }
    let total = per_dir.iter().map(|(_, n)| n).sum();
    Ok(Count { per_dir, total })
}

pub fn within_budget(total: usize) -> bool {
    total <= BUDGET
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_and_comments_do_not_count() {
        let text = "// comment\n\nfn main() {\n    //! doc\n    let x = 1; // trailing\n}\n   \n";
        assert_eq!(count_text(text), 3);
    }

    #[test]
    fn budget_is_inclusive() {
        assert!(within_budget(BUDGET));
        assert!(!within_budget(BUDGET + 1));
    }
}
