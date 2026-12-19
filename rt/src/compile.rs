//! Ahead-of-time compilation. Runs on the build machine only.

extern crate std;

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use wasmtime::{Config, Engine};

use crate::settings;

/// Compiles a WebAssembly module (binary or text format) to native code for
/// the Kiln core.
pub fn precompile(wasm: &[u8]) -> Result<Vec<u8>, String> {
    let mut config = Config::new();
    config.target(settings::TARGET).map_err(|e| e.to_string())?;
    settings::apply(&mut config);
    for (_, flag) in settings::CPU_FEATURES {
        // SAFETY: telling the compiler it may use a CPU feature is only
        // unsafe if the code later runs on a CPU without it. The runtime
        // checks every one of these features on the real CPU before it
        // accepts the compiled code (see `runtime`).
        unsafe { config.cranelift_flag_enable(flag) };
    }
    let engine = Engine::new(&config).map_err(|e| e.to_string())?;
    engine
        .precompile_module(wasm)
        .map_err(|e| std::format!("{e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_text_and_rejects_garbage() {
        let code =
            precompile(b"(module (func (export \"f\") (result i32) (i32.const 7)))").unwrap();
        // The result is an ELF file holding native code.
        assert_eq!(&code[..4], b"\x7fELF");
        assert!(precompile(b"this is not WebAssembly").is_err());
    }

    #[test]
    fn rejects_invalid_modules() {
        // Type error: adds an i32 to nothing.
        assert!(precompile(b"(module (func (result i32) (i32.add (i32.const 1))))").is_err());
    }
}
