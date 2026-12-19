# Wasmtime 51.0.2 in the core: what was found

Date: 2026-12-19. Milestone 2. Read from Wasmtime's source
(`crates/wasmtime/src/runtime/vm/sys/custom/`) and confirmed by running.

## Builds on stable, unpatched

Wasmtime 51.0.2 builds for `x86_64-unknown-none` with stable Rust 1.100.1,
no nightly and no patches, with these features: `runtime`,
`custom-virtual-memory`, `custom-native-signals`, `custom-sync-primitives`.

## `component-model-async` without the standard library

**It compiles.** `cargo check` for `x86_64-unknown-none` succeeds with
`runtime`, `component-model`, `async`, `component-model-async` and
`custom-fiber` all enabled together.

This is a compile check only. Nothing using it has been linked into the
core or run. Wasmtime's documentation still does not list the feature as
supported without the standard library, so treat it as "probably works,
unproven". It was the open question behind the `wasm32-wasip3` decision;
the answer so far is encouraging.

## The platform interface, as it really behaves

- The memory functions follow Linux: `wasmtime_mmap_new` is `mmap`,
  `wasmtime_mprotect` is `mprotect`, `wasmtime_mmap_remap` replaces a range
  with fresh zero pages, `wasmtime_munmap` is `munmap`.
- A program's memory is reserved as about 4 GiB of address space with no
  access, plus guard space; only the part in use is then made read+write.
  An out-of-bounds access lands in the reserved part and page-faults.
- `wasmtime_mprotect` is called with lengths that are not whole pages
  (Linux rounds them up). Kiln's first attempt refused those, and loading
  failed with "failed to make memory readonly".
- Code is loaded read+write, filled in, then switched to read+execute.
  Never both at once, so Kiln's rule against writable-and-executable
  mappings holds.
- Traps: Wasmtime hands over one callback. Kiln calls it from its
  exception handler. If the fault was in compiled code the callback does
  not return; it jumps straight to the function in the core that called
  into the program. The exception handler's stack frame is simply
  abandoned.
- Division by zero and stack overflow are checked by the compiled code
  itself, which then executes an invalid instruction on purpose. So they
  arrive as "invalid instruction" exceptions, and an out-of-bounds access
  arrives as a page fault.
- Programs run on the caller's stack: the core's own stack. The compiled
  code checks its stack use against a limit (512 KiB) at every function
  entry.

## Floating point

The core is built without floating point; compiled programs use it. This is
safe only if compiled code never passes a float to one of the core's own
functions. Two settings ensure that: the compiler is told it may use
SSE4.1 (so rounding is done inline), and the "relaxed SIMD" feature is
switched off (its fused multiply-add would otherwise call a helper).
The runtime checks at load time that the CPU has every feature the compiler
was allowed to use.

AVX and FMA are reported to the runtime as missing whatever the CPU says,
because the core does not manage the extra CPU state they need.

## A dependency resolution hiccup

`cargo` once failed to find a version of a Wasmtime dependency
(`addr2line`) that does exist. Its copy of the package index was stale;
`cargo generate-lockfile` refreshed it. Nothing was wrong with Wasmtime.
