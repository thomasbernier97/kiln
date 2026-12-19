# Working rules for Kiln

Kiln is an original operating system, built as a hobby project with no
deadline. The project owner is not a programmer. Claude writes all code, tests
and docs. The owner runs commands, watches results and decides direction.

Read `docs/architecture.md`, `docs/plan.md` and `docs/status.md` before
starting work. Keep `docs/status.md` current.

## Talking to the owner

- Explain what was done in plain language.
- Never say something works unless it was run and seen to work.
- Stop at the end of each milestone with: what was built, the test output, the
  benchmark numbers, the core line count, anything surprising, and a
  recommendation. Wait for the go-ahead before the next milestone.

## Ask first

Ask the owner before:

- running `sudo` (give the exact command and wait)
- changing anything in the "Decisions already made" table in
  `docs/architecture.md`
- switching to a nightly Rust toolchain (stop and say why)
- adding a large dependency to the trusted core
- doing anything outside this folder and its GitHub repository

## Rules for the work

- Risk first, always bootable. The main branch boots and passes its tests
  after every commit. Small commits with clear messages. Push after each step.
- Never push a commit until the GitHub check on the previous push is green.
- Any test that is heavy enough to disturb timing-sensitive tests runs alone.
- Every "Done when" item is an automated test in the repository, not a manual
  check.
- Logic that can run on the host (allocators, queues, scheduler data
  structures) is a plain library, unit-tested on the host first and then
  inside QEMU.
- Timings: CI gates on instruction counts or relative regressions, because
  nanosecond timings on shared machines are noise. Absolute timings are
  recorded from the owner's machine with KVM. A target is "on track" or "off
  track", never "met"; that verdict waits for bare metal.
- Every `unsafe` block in the core carries a comment saying why it is sound.
- Wasmtime is reached only through the `rt` module.
- Upgrading Rust or Wasmtime is its own commit, never mixed with feature work.
- A choice the original brief did not decide gets a short decision record in
  `docs/decisions/` (what, why, what was rejected).
- Do not weaken, skip or delete a test to make it pass. If a target is missed
  or something does not work, say so plainly and record it in
  `docs/status.md`.
- The trusted core stays under 25,000 lines of non-test Rust, counted by CI.
  Test lines are reported separately and not limited (decision 0004).

## Before using a dependency

Read its current documentation first. Versions move fast. Trust what the
documentation says over older notes, and tell the owner about any conflict.
Findings are kept in `docs/notes/`.
