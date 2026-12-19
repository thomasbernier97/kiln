//! Engine settings shared by the compiler (on the build machine) and the
//! runtime (in the core).

use wasmtime::Config;

/// What the compiler generates code for.
pub const TARGET: &str = "x86_64-unknown-none";

/// The most stack a WebAssembly program may use, in bytes. Compiled code
/// checks this itself at every function entry; going over ends the program.
/// It must leave room on the core's stack for the core's own functions.
pub const MAX_WASM_STACK: usize = 512 * 1024;

/// CPU features compiled programs may use beyond the x86-64 baseline, as
/// (name used by Rust and Wasmtime's runtime check, Cranelift flag).
///
/// Every x86-64 CPU made since about 2009 has these. They matter for
/// safety, not just speed: with SSE4.1, compiled code does floating-point
/// rounding inline instead of calling a helper in the core, and the core is
/// built without floating point, so such a call would pass values wrongly.
///
/// Deliberately absent: AVX and FMA. They need extra CPU state that the
/// core does not manage yet.
pub const CPU_FEATURES: &[(&str, &str)] = &[
    ("sse3", "has_sse3"),
    ("ssse3", "has_ssse3"),
    ("sse4.1", "has_sse41"),
    ("sse4.2", "has_sse42"),
    ("popcnt", "has_popcnt"),
];

/// Applies the settings both sides must share.
pub fn apply(config: &mut Config) {
    // Out-of-bounds memory accesses are caught by the CPU (a page fault),
    // not by a check before every access.
    config.signals_based_traps(true);
    // Start memories by copying their initial contents; the core has no
    // copy-on-write mappings.
    config.memory_init_cow(false);
    config.max_wasm_stack(MAX_WASM_STACK);
    // The one WebAssembly feature whose compiled code would call a
    // floating-point helper in the core (fused multiply-add) without FMA.
    config.wasm_relaxed_simd(false);
    // Compiled code checks a counter at every loop and function entry and
    // calls back into the runtime when it has advanced. This is how a
    // program gives up the CPU when its time slice is over: no interrupt
    // ever switches tasks.
    config.epoch_interruption(true);
}
