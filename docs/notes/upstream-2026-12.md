# What the upstream documentation said on 2026-12-19

Read before writing any code. Items marked "not verified" were not stated in
the pages read and need a hands-on check.

## Versions

| Thing | Version | Note |
| --- | --- | --- |
| Rust stable | 1.100.1 (2026-11-27) | Installed on this machine |
| Wasmtime | 51.0.2 (2026-12-17) | Needs Rust 1.97.0 or newer. 52.0.0 is at release-candidate stage |
| Limine | 12.12.0 (2026-12-16) | Protocol base revision 6 |
| `limine` Rust crate | 0.6.5 | Base revision 6. Stable-only build not verified |

## Conflicts with the project brief

1. **`wasm32-wasip3` needs a feature Wasmtime does not list for `no_std`.**
   WASIp3 components need the component model's async support. Wasmtime's
   platform page lists the `no_std` features as `runtime`, `gc`,
   `component-model`, `pulley`, `async`, `debug`, `debug-builtins`,
   `demangle`, `anyhow`. `component-model-async` is not in that list. Its
   Cargo definition does not pull in `std` directly, so it may build, but that
   is not verified. Wasmtime's own docs also say WASI "does not work on custom
   targets", so Kiln would supply its own implementations of the interfaces.
   This does not block Phase A: milestones 2 and 3 load plain modules. It
   needs a hands-on check before components are relied on.

2. **Trap delivery is a callback, not a jump.** The brief describes "delivery
   of traps". In Wasmtime 51 the embedder calls `wasmtime_init_traps(handler)`
   once, then calls that handler from its own fault handler with the faulting
   instruction address, frame pointer and fault address. If the handler
   returns, the fault was not Wasmtime's. If it was, the handler does not
   return. There are no `wasmtime_setjmp` or `wasmtime_longjmp` functions in
   the interface. In Kiln the handler will be called from the page-fault and
   invalid-opcode exception handlers, so those handlers must be written so
   that not returning from them is safe.

3. **Wasmtime treats `x86_64-unknown-none` as tier 3.** It is built in
   Wasmtime's CI but not tested there and has no full-time maintainer. The
   platform interface "is not guaranteed to be stable" between versions. This
   is why the version is pinned and why `rt` is the only code touching it.

No conflict was found that forces nightly Rust. Both `x86_64-unknown-none`
and `wasm32-wasip3` are tier 2 targets with prebuilt libraries on stable
(`wasm32-wasip3` since Rust 1.100.0). Wasmtime's min-platform example builds
with plain `cargo`. Whether Wasmtime 51.0.2 builds for `x86_64-unknown-none`
on stable 1.100.1 is not verified until we try it.

## Wasmtime: what the core must provide

From `crates/wasmtime/src/runtime/vm/sys/custom/capi.rs`.

Always:

- `wasmtime_tls_get(slot) -> ptr` and `wasmtime_tls_set(slot, ptr)`. Slot 0
  is the runtime pointer; slot 1 is used by component-model async. Values
  start as null. In Kiln these must be per task, not per core.

With the `custom-virtual-memory` feature:

- `wasmtime_mmap_new`, `wasmtime_mmap_remap`, `wasmtime_munmap`,
  `wasmtime_mprotect`, `wasmtime_page_size`
- `wasmtime_memory_image_new`, `wasmtime_memory_image_map_at`,
  `wasmtime_memory_image_free`
- protection flags: read `1`, write `2`, execute `4`

With the `custom-native-signals` feature:

- `wasmtime_init_traps(handler) -> i32`, where the handler is
  `extern "C" fn(ip, fp, has_faulting_addr, faulting_addr)`

With `custom-sync-primitives` (needed once there is more than one core;
without it Wasmtime's `no_std` locks panic on contention):

- `wasmtime_sync_lock_{acquire,release,free}` and
  `wasmtime_sync_rwlock_{read,read_release,write,write_release,free}`

With `custom-fiber` (only if Wasmtime's `async` feature is used):

- `wasmtime_fiber_init`, `wasmtime_fiber_switch`

Also needed: a global allocator, and `memcpy`, `memmove`, `memset`, `memcmp`.

Other points:

- The runtime's configuration must match the configuration used to
  precompile. `kiln-build` and `rt` must share one source of settings.
- Precompile with `Config::target("x86_64-unknown-none")`.
- Because the target is soft-float, the runtime needs
  `Config::x86_float_abi_ok(true)` (an `unsafe` call), and the embedder must
  check at run time that every CPU feature the compiler was told to use
  (SSE3, SSSE3, SSE4.1, SSE4.2, FMA) is present.
- Loading is `unsafe { Module::deserialize(..) }`. Wasmtime does not fully
  check precompiled code, so `kiln-build` is part of the trusted base.
- Epoch interruption on `no_std`: nothing in the docs says it does or does
  not work. Not verified.

## Limine

- Protocol base revision 6. Request structures are simple and few; they will
  be written in-tree rather than depending on the crate.
- State at entry (revision 5 and later): paging on, interrupts off, no IDT,
  no TSS, all optional control-register bits cleared. So floating point and
  SSE are **not** enabled; the core must enable them itself.
- The core must be linked at or above `0xffffffff80000000`.
- Useful requests: memory map, higher-half direct map offset, executable
  address, RSDP, MP (starts the other cores and parks them until the core
  writes an entry address), stack size, bootloader performance (timings up to
  hand-off, for the milestone 1 boot-time measurement), TSC frequency.
- UEFI disk layout: `BOOTX64.EFI` in `/EFI/BOOT/` on a FAT partition, with
  `limine.conf` beside it or at `/limine.conf`. `limine bios-install` is a
  BIOS step and is not mentioned for UEFI.
- Config uses `timeout: 0`, `serial: yes`, then an entry starting with `/`,
  `protocol: limine`, `path: boot():/...`, and `module_path:` lines.

## Rust targets

- `x86_64-unknown-none`: tier 2, `core` and `alloc` only, kernel code model,
  no red zone, generates no vector or floating-point code by default.
- Turning on SSE for the whole core with compiler flags is an ABI hazard on a
  soft-float target (Rust issue 116344). The core will not do that. It will
  save and restore floating-point state with dedicated instructions instead.
- `wasm32-wasip3`: tier 2, full `std`, on stable since 1.100.0, targets
  WASI 0.3.0. Not tested in Rust's CI. Threads are not supported yet.
- Custom target files need nightly, so Kiln uses the built-in target.
