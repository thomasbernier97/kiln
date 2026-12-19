# Kiln

An operating system that compiles every program itself. Programs are
WebAssembly components; Kiln compiles them ahead of time to native code with
the safety checks built in and runs everything in one address space.

Kiln is a hobby project at a very early stage. See
[docs/status.md](docs/status.md) for where it is,
[docs/architecture.md](docs/architecture.md) for the design and
[docs/plan.md](docs/plan.md) for the plan.

## Try it

You need Linux on x86-64 with KVM, plus `rustup`, `qemu-system-x86_64`, OVMF
firmware, `mtools`, `curl`, `tar` and `xz`.

```
cargo xtask run
```

This builds the core and a disk image, boots it in QEMU and shows what the
core prints. The first run downloads the pinned Rust toolchain and the Limine
boot loader.

| Command | What it does |
| --- | --- |
| `cargo xtask build` | Build the core and the disk image |
| `cargo xtask run` | Build, then boot in QEMU |
| `cargo xtask test` | Run every test, on this machine and inside QEMU |
| `cargo xtask bench` | Run the benchmarks and compare with `bench/budgets.toml` |
| `cargo xtask loc` | Count trusted-core lines against the 25,000 line budget |

## Licence

Kiln is licensed under either of the [MIT licence](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.

The Limine boot loader, which the build downloads, is a separate project
under its own licence and is not part of this repository.
