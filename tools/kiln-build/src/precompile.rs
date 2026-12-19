//! Compiles WebAssembly programs to native code for the Kiln core.
//!
//! The compiling itself is done by `kiln-rt`, the one crate that talks to
//! Wasmtime, so that the compiler and the core's runtime always use the
//! same version and settings.

use std::fs;
use std::path::Path;

use crate::Result;

/// Compiles the WebAssembly module in `input` (binary `.wasm` or text
/// `.wat`) and writes the native code to `output`.
pub fn file(input: &Path, output: &Path) -> Result<()> {
    let wasm = fs::read(input).map_err(|e| format!("reading {}: {e}", input.display()))?;
    let code = kiln_rt::compile::precompile(&wasm)
        .map_err(|e| format!("compiling {}: {e}", input.display()))?;
    if let Some(dir) = output.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(output, code)?;
    Ok(())
}
