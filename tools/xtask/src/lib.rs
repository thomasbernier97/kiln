//! The machinery behind `cargo xtask`. It is a library so that the tests in
//! `tests/` can build images and boot them too.

pub mod bench;
pub mod build;
pub mod loc;
pub mod qemu;
pub mod soak;

pub use kiln_build::{Error, Result};

use std::path::PathBuf;

/// The top folder of the repository.
pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("xtask lives two folders below the workspace root")
        .to_path_buf()
}

/// Where Kiln's own build products go.
pub fn output_dir() -> PathBuf {
    workspace_root().join("target").join("kiln")
}

/// The `cargo` to use for nested builds.
pub fn cargo() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string())
}
