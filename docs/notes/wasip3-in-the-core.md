# An ordinary `wasm32-wasip3` program inside Kiln

Date: 2026-12-19. Step 0b of Phase B: "the largest unknown".

**It runs.** A plain Rust program using the standard library, built for
`wasm32-wasip3` with no Kiln-specific code, is precompiled by `kiln-build`
and runs inside the core. No patches to Wasmtime, no nightly Rust.

**It is not on the main branch yet.** Building Wasmtime with component
support makes every import call dearer, which breaks a benchmark gate.
See "What it costs" below and `docs/status.md`.

The test is `an_ordinary_wasip3_program_runs_and_prints` (in-core). The
program is `apps/hello`. It was checked by changing the expected output:
the test then fails.

## What this exercises

- A real component, not a plain module: `rustc` produces one directly for
  this target (it ships its own component linker).
- **An asynchronous function**: the entry point of every WASI 0.3 command
  is `wasi:cli/run@0.3.0#run`, declared `async`. Kiln calls it through
  Wasmtime's concurrent-call interface and drives it to completion.
- **A stream and a future**: `println!` goes through
  `wasi:cli/stdout@0.3.0#write-via-stream`, which takes a `stream<u8>` and
  returns a `future`. Kiln reads the stream and resolves the future when
  the program closes it.
- Wasmtime's `component-model` and `component-model-async` features in a
  build without the standard library. Wasmtime's documentation still does
  not list the second as supported there; in 51.0.2 it works.

## What it took

- Two Wasmtime features added in `rt/Cargo.toml`, and two settings
  (`wasm_component_model`, `wasm_component_model_async`).
- `wasm32-wasip3` added to the pinned toolchain's targets.
- `kiln-build` recognises a component by its header and precompiles it as
  one. `cargo xtask build` builds any folder in `apps/` that has a
  `Cargo.toml`.
- Nothing new from the platform interface. On x86-64 Wasmtime switches
  stacks with its own built-in code, so the `custom-fiber` hooks listed in
  `upstream-2026-12.md` are not needed.

## What an ordinary hello-world imports

Read from the built component. All are WASI 0.3.0:

`wasi:cli/environment`, `exit`, `stdin`, `stdout`, `stderr`,
`terminal-input`, `terminal-output`, `terminal-stdin`, `terminal-stdout`,
`terminal-stderr`, `types`; `wasi:clocks/monotonic-clock`, `system-clock`,
`types`; `wasi:filesystem/types`.

Only `stdout` is implemented so far. Every other import is defined as
"stop the program if called". The hello-world calls none of them on its
way to printing and returning. Milestone 5 implements them properly.

## Known gaps, to close in Milestone 4

- **The stacks asynchronous code runs on have no guard zone.** Wasmtime
  runs such code on separate stacks ("fibers"). Without the standard
  library it takes them from the heap, 2 MiB each. Compiled programs still
  check their own stack use (512 KiB limit), so a program cannot overflow
  one; but core code running on one (a host function) is not protected the
  way it is on Kiln's own task stacks. Wasmtime has a hook for the
  embedder to supply the stacks (`Config::with_host_stack`); Kiln should
  supply guarded ones.
- **Waiting is a polling loop.** When the program cannot continue, Kiln
  lets other tasks run and then asks again. It should sleep until
  something wakes it. This is the "mapped onto Kiln tasks" work.
- A new dependency, `simdutf8`, prints a "will be rejected by a future
  version of Rust" warning. It comes in through Wasmtime's component
  support. Harmless today; to watch when Rust is next upgraded.

## What it costs

Instruction counts, exact, from QEMU's instruction-counting mode.

| What | Count |
| --- | --- |
| Import call from a plain module, Wasmtime built without component support | 31 |
| The same, built with `async` only | 31 |
| The same, built with `component-model` | 49 |
| The same, built with `component-model` and `component-model-async` | 53 |
| Import call from a component through a typed interface | 895 |
| Call from the core into a component function that does nothing | 12,604 |
| Start an instance of a small component and end it | 361,487 |

- The 18 extra instructions on a plain module's call are a check Wasmtime
  adds to every return from the embedder to a program when component
  support is compiled in (`store.component_trapped()` in
  `vm/traphandlers.rs`). It is there whether or not any component is
  loaded, and no setting turns it off.
- A component's import call goes through `component/func/host.rs`. Each
  call creates and deletes a host-task record (`host_task_create`,
  `host_task_delete`), builds contexts for lifting parameters and lowering
  results, and checks the instance's flags.
- Every call into a component goes through Wasmtime's event loop
  (`run_concurrent`), because a store whose component has any
  asynchronous import refuses plain calls ("store configuration requires
  that `*_async` functions are used instead"). An ordinary WASI 0.3
  program always has such imports.

Trusted core: 4,773 lines of non-test code with Step 0b alone (was 4,490).
The core file on disk, including debugging line tables, grows from 10.4 MB
to 19.8 MB, because Wasmtime's component support is now linked in.

## Two things Wasmtime does not allow, found while building wrappers

- A function of the embedder that implements a plain (not `async`) import
  cannot call into another component in the same store while the event
  loop is running: "Recursive `StoreContextMut::run_concurrent` calls not
  supported". Kiln therefore runs each wrapper in a store of its own.
- A plain import cannot be satisfied by one of Wasmtime's "concurrent"
  host functions, only an `async` one can.
