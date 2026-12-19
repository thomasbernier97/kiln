use std::time::Instant;

use wasmtime::{Engine, Linker, Module, Store};
use wasmtime_wasi::WasiCtxBuilder;
use wasmtime_wasi::p1::{self, WasiP1Ctx};

fn main() -> wasmtime::Result<()> {
    let path = std::env::args().nth(1).expect("usage: runner <compiler.wasm>");
    let engine = Engine::default();

    let started = Instant::now();
    let module = Module::from_file(&engine, &path)?;
    println!("runner: loaded the compiler ({:.1} s to compile it natively)", started.elapsed().as_secs_f64());

    let mut linker: Linker<WasiP1Ctx> = Linker::new(&engine);
    p1::add_to_linker_sync(&mut linker, |ctx| ctx)?;
    let mut store = Store::new(&engine, WasiCtxBuilder::new().inherit_stdio().build_p1());
    let instance = linker.instantiate(&mut store, &module)?;

    let started = Instant::now();
    instance.get_typed_func::<(), ()>(&mut store, "_start")?.call(&mut store, ())?;
    println!("runner: the compiler ran as WebAssembly in {:.3} s", started.elapsed().as_secs_f64());
    Ok(())
}
