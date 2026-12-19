//! Fetches the pinned Limine boot loader release.
//!
//! The download is checked against a recorded SHA-256 before anything in it
//! is used. See docs/decisions/0001-limine-binary-release.md.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Result, run};

/// The Limine release Kiln boots with. Changing it is its own commit.
pub const VERSION: &str = "12.12.0";
const SHA256: &str = "112c67884dcd7c9d3c2305fa039776915ac1bd7d3eb971cb3e744ebb9218ad30";

fn url() -> String {
    format!(
        "https://github.com/limine-bootloader/limine/releases/download/v{VERSION}/limine-binary.tar.xz"
    )
}

/// Returns the path of Limine's x86-64 UEFI program, downloading the pinned
/// release into `cache_dir` the first time.
pub fn uefi_loader(cache_dir: &Path) -> Result<PathBuf> {
    let dir = cache_dir.join(format!("limine-{VERSION}"));
    let loader = dir.join("BOOTX64.EFI");
    if loader.is_file() {
        return Ok(loader);
    }

    fs::create_dir_all(cache_dir)?;
    let archive = cache_dir.join(format!("limine-{VERSION}.tar.xz"));
    eprintln!("kiln-build: downloading Limine {VERSION}");
    run(Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--retry", "3", "--output"])
        .arg(&archive)
        .arg(url()))?;

    let actual = sha256(&archive)?;
    if actual != SHA256 {
        let _ = fs::remove_file(&archive);
        return Err(format!(
            "Limine {VERSION} download has the wrong checksum.\n  expected {SHA256}\n  got      {actual}"
        )
        .into());
    }

    // Unpack beside the final place, then rename, so a half-finished unpack
    // is never mistaken for a complete one.
    let unpack = cache_dir.join(format!("limine-{VERSION}.partial"));
    let _ = fs::remove_dir_all(&unpack);
    fs::create_dir_all(&unpack)?;
    run(Command::new("tar")
        .arg("--extract")
        .arg("--xz")
        .arg("--strip-components=1")
        .arg("--file")
        .arg(&archive)
        .arg("--directory")
        .arg(&unpack))?;
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&unpack, &dir)?;
    let _ = fs::remove_file(&archive);

    if !loader.is_file() {
        return Err(format!("Limine {VERSION} archive has no BOOTX64.EFI").into());
    }
    Ok(loader)
}

fn sha256(path: &Path) -> Result<String> {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|e| format!("could not run `sha256sum`: {e}"))?;
    if !output.status.success() {
        return Err("`sha256sum` failed".into());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.split_whitespace().next().unwrap_or("").to_string())
}
