# 0004: The line budget covers non-test code only

Date: 2026-12-19. Decided by the project owner. Replaces the counting rule
in decision 0002.

## What

The 25,000-line limit on the trusted core applies to non-test Rust code in
`core/` and `rt/`. `cargo xtask loc` reports test lines separately and
does not limit them. CI fails only if the non-test number goes over.

As before, a line counts if it is not blank and not only a `//` comment.

A line is test code if it is inside:

- a block that follows `#[cfg(test)]` (unit tests that run on the host);
- a `core_test! { ... }` block (a test that runs inside the booted core);
- a `mod tests { ... }` block.

## Why

The budget exists to keep the code that must be trusted small enough to
understand and review. Tests are not trusted code: a wrong test cannot make
the running core unsafe. Counting them would reward writing fewer tests.

## What still counts as code

The deliberate-failure hooks in `core/src/boot.rs` (`selftest=...`), the
in-core test runner and the benchmark code are part of the shipped core
binary, so they count as code.

## Limits of the counter

It recognises tests by the conventions above and by counting braces, not by
parsing Rust. Test code written any other way would be counted as code,
which errs on the safe side. A brace inside a string in test code could
confuse it; the counter has unit tests for the patterns Kiln uses.
