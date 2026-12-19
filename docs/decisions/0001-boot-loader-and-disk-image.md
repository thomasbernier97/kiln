# 0001: How the boot loader is obtained and the disk image is built

Date: 2026-12-19. Milestone 0.

## What

- `kiln-build` downloads the official Limine binary release (version
  12.12.0) from Limine's GitHub releases into `target/kiln/cache/`, and
  checks it against a SHA-256 recorded in `tools/kiln-build/src/limine.rs`
  before using it.
- The disk image is a single 64 MiB FAT32 volume with no partition table,
  built with `mtools`. It holds `EFI/BOOT/BOOTX64.EFI` (Limine),
  `limine.conf` and `boot/kiln` (the core).
- The Limine protocol structures the core needs are written in
  `core/src/limine.rs`. The `limine` crate is not used.

## Why

- A fresh clone must build with one command on the owner's machine and on
  GitHub's machines. Arch packages Limine (12.11.3 today) but Ubuntu does
  not, and package versions drift. A pinned download with a checksum gives
  the same boot loader everywhere.
- UEFI firmware boots a plain FAT volume, so a partition table adds nothing
  yet. `mtools` needs no root access and no loop devices.
- Kiln uses a handful of request structures. Writing them out is about 100
  lines, keeps the core free of dependencies, and avoids relying on a crate
  whose stable-toolchain support could not be confirmed.

## Rejected

- Using the system's Limine package: different versions on different
  machines, and none on the CI machines.
- Committing Limine's binaries to the repository: binary files in history,
  and their licence text would need to travel with them.
- Building Limine from source: needs extra tools and time for no benefit.
- An ISO image built with `xorriso`: needed for BIOS and optical boot, which
  Kiln does not target. `xorriso` is therefore not used yet.
- A GPT-partitioned image: would need another tool (`sgdisk` or similar).
  Worth revisiting when Kiln boots on real hardware.

## Consequence

The first build on a machine needs network access. After that the boot
loader is read from `target/kiln/cache/`.
