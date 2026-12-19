# Does Cranelift itself build as a WebAssembly program?

Date: 2026-12-19. Milestone 2 host-side experiment.

**Yes. It builds, and the result runs and compiles correctly.**

## Why this matters

Kiln's idea is that the system compiles every program itself. Today the
compiler (Cranelift, used through Wasmtime) runs on the build machine. For
Kiln to compile programs on its own, the compiler has to run inside Kiln,
and everything that runs inside Kiln is a WebAssembly program. So the
compiler must itself be buildable as WebAssembly.

## What was done

The experiment is in `experiments/cranelift-as-wasm/`. It is separate from
Kiln's workspace and is not built by CI.

- A small program uses Wasmtime 51.0.2 with only the compiler enabled (no
  runtime). It compiles a 41-byte WebAssembly module to native code for
  `x86_64-unknown-none`, with the same kind of settings Kiln uses.
- That program was built for three WebAssembly targets with stable Rust
  1.100.1.
- The `wasm32-wasip1` build was then run on the build machine under
  Wasmtime (the `runner/` folder), three times.

## Results

| Target | Builds | Size | Ran |
| --- | --- | --- | --- |
| `wasm32-wasip1` | yes | 15.4 MB | yes, correct output |
| `wasm32-wasip2` | yes | 16.0 MB | not run |
| `wasm32-wasip3` | yes | 16.1 MB | not run |

Output of the run:

```
runner: loaded the compiler (1.1 s to compile it natively)
compiled 41 bytes of WebAssembly to 9728 bytes of native code
runner: the compiler ran as WebAssembly in 0.001 s
```

## What went wrong on the way

The first build (8.4 MB) compiled but failed when run: "Support for this
target is disabled". By default Cranelift includes only the backend for the
machine it is built for, and there is no backend for WebAssembly itself, so
the compiler contained no x86-64 backend at all. Turning on Wasmtime's
`all-arch` feature fixed it, at the cost of including every backend (x86-64,
ARM, RISC-V, s390x), which roughly doubles the size.

## What this does not show

- **It ran under a full WebAssembly runtime with WASI, not inside Kiln.**
  The program uses Rust's standard library, which on these targets expects
  WASI system interfaces. Kiln does not provide those yet.
- Only a trivial module was compiled. Compile speed and memory use for real
  programs were not measured.
- The `wasip2` and `wasip3` builds are components; they were built but not
  run, because the runner here only handles the simpler `wasip1` format.
- Building with only the x86-64 backend, to halve the size, was not tried.

## To reproduce

```
cd experiments/cranelift-as-wasm
cargo build --release --target wasm32-wasip1
cargo build --release --manifest-path runner/Cargo.toml
runner/target/release/cranelift-as-wasm-runner target/wasm32-wasip1/release/cranelift-as-wasm.wasm
```
