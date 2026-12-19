//! Compiles a tiny WebAssembly module to x86-64 native code for the Kiln
//! core. The point of the experiment is that *this program* is itself built
//! as WebAssembly and run under a WebAssembly runtime.

use wasmtime::{Config, Engine};

/// (module (func (export "add") (param i32 i32) (result i32)
///   local.get 0 local.get 1 i32.add))
const MODULE: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic, version
    0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // type: (i32, i32) -> i32
    0x03, 0x02, 0x01, 0x00, // one function of type 0
    0x07, 0x07, 0x01, 0x03, b'a', b'd', b'd', 0x00, 0x00, // export "add"
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b, // body
];

fn main() {
    let mut config = Config::new();
    config.target("x86_64-unknown-none").expect("target");
    config.signals_based_traps(true);
    config.memory_init_cow(false);
    let engine = Engine::new(&config).expect("engine");
    let code = engine.precompile_module(MODULE).expect("compile");
    assert_eq!(&code[..4], b"\x7fELF");
    println!("compiled {} bytes of WebAssembly to {} bytes of native code", MODULE.len(), code.len());
}
