//! Host-side build steps for Kiln: fetching the boot loader and assembling
//! the disk image. Precompiling WebAssembly arrives in Milestone 2.

pub mod image;
pub mod limine;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

use std::process::Command;

/// Runs a command and turns a failure into a readable error.
pub(crate) fn run(command: &mut Command) -> Result<()> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|e| format!("could not run `{program}`: {e}. Is it installed?"))?;
    if !output.status.success() {
        return Err(format!(
            "`{program}` failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(())
}
