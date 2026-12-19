//! Passes the linker script to the linker when building the bootable core.
//! Host builds (used for unit tests) link normally.

fn main() {
    println!("cargo:rerun-if-changed=linker.ld");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=-T{dir}/linker.ld");
        println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
        println!("cargo:rustc-link-arg-bins=--no-pie");
        // Every section must be placed by the linker script; see linker.ld.
        println!("cargo:rustc-link-arg-bins=--orphan-handling=error");
    }
}
