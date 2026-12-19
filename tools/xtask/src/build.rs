//! Builds the core and assembles a bootable disk image.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use kiln_build::{image, limine};

use crate::{Result, cargo, output_dir, workspace_root};

const CORE_TARGET: &str = "x86_64-unknown-none";

/// What the booted core should do. Passed to it on its command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Run,
    Test,
    Bench,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Run => "run",
            Mode::Test => "test",
            Mode::Bench => "bench",
        }
    }
}

// One build at a time within a process; cargo itself guards across processes.
static BUILD_LOCK: Mutex<()> = Mutex::new(());

/// Compiles the core and returns the path of the resulting ELF file.
pub fn core() -> Result<PathBuf> {
    let root = workspace_root();
    let status = Command::new(cargo())
        .current_dir(&root)
        .args([
            "build",
            "--release",
            "--package",
            "kiln-core",
            "--bin",
            "kiln",
        ])
        .args(["--target", CORE_TARGET])
        .status()
        .map_err(|e| format!("could not run cargo: {e}"))?;
    if !status.success() {
        return Err("building the core failed".into());
    }
    Ok(root
        .join("target")
        .join(CORE_TARGET)
        .join("release")
        .join("kiln"))
}

/// Precompiles every program in `apps/` and returns (file name, path) for
/// each.
pub fn programs() -> Result<Vec<(String, PathBuf)>> {
    let source_dir = workspace_root().join("apps");
    let out_dir = output_dir().join("apps");
    let mut sources: Vec<PathBuf> = std::fs::read_dir(&source_dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.extension().is_some_and(|e| e == "wat" || e == "wasm"))
        .collect();
    sources.sort();
    let mut programs = Vec::new();
    for source in sources {
        let stem = source
            .file_stem()
            .expect("a file has a name")
            .to_string_lossy();
        let name = format!("{stem}.cwasm");
        let output = out_dir.join(&name);
        kiln_build::precompile::file(&source, &output)?;
        programs.push((name, output));
    }
    Ok(programs)
}

/// Builds everything and returns the path of a disk image for `mode`.
pub fn image(mode: Mode) -> Result<PathBuf> {
    image_with_cmdline(mode.name(), &format!("mode={}", mode.name()))
}

/// Like [`image`], with an arbitrary core command line. `tag` names the
/// image file so that different images do not overwrite each other.
pub fn image_with_cmdline(tag: &str, cmdline: &str) -> Result<PathBuf> {
    let _guard = BUILD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let core = core()?;
    let programs = programs()?;
    let out = output_dir();
    let uefi_loader = limine::uefi_loader(&out.join("cache"))?;
    let output = out.join(format!("kiln-{tag}.img"));
    image::build(&image::ImageSpec {
        core: &core,
        uefi_loader: &uefi_loader,
        cmdline,
        programs: &programs,
        output: &output,
    })?;
    Ok(output)
}
