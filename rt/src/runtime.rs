//! Loading and running precompiled programs.

use alloc::format;
use alloc::string::String;
use core::marker::PhantomData;

use wasmtime::{Caller, Config, Engine, Linker, Module, Store, Trap, TypedFunc, UpdateDeadline};
use wasmtime::{WasmParams, WasmResults};

use crate::settings;

/// What a running program can ask of the core. The core implements this.
pub trait Host: 'static {
    /// Writes text to the console.
    fn print(&mut self, text: &[u8]);

    /// Called when the program's time slice is over (the compiled code
    /// noticed the tick counter advance). The core normally lets another
    /// task run here and returns when it is this program's turn again.
    /// Returning `false` stops the program with [`TrapKind::Stopped`].
    fn time_slice_ended(&mut self) -> bool {
        true
    }
}

/// Why a program was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrapKind {
    MemoryOutOfBounds,
    DivisionByZero,
    StackOverflow,
    Unreachable,
    /// The core asked the program to stop at the end of a time slice.
    Stopped,
    /// Any other reason; see the message.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The runtime could not be set up on this CPU.
    Setup(String),
    /// The precompiled code was refused.
    Load(String),
    /// The program could not be started.
    Start(String),
    /// The program has no such function, or it has a different signature.
    NoSuchFunction(String),
    /// The program was stopped. The core keeps running.
    Trap(TrapKind, String),
}

fn trap_error(error: wasmtime::Error) -> Error {
    let kind = match error.downcast_ref::<Trap>() {
        Some(Trap::MemoryOutOfBounds) => TrapKind::MemoryOutOfBounds,
        Some(Trap::IntegerDivisionByZero) => TrapKind::DivisionByZero,
        Some(Trap::StackOverflow) => TrapKind::StackOverflow,
        Some(Trap::UnreachableCodeReached) => TrapKind::Unreachable,
        Some(Trap::Interrupt) => TrapKind::Stopped,
        _ => TrapKind::Other,
    };
    Error::Trap(kind, format!("{error}"))
}

/// Says whether the CPU has a feature the compiled code may use. Wasmtime
/// refuses to load code that needs a feature this reports as missing.
#[cfg(all(target_os = "none", target_arch = "x86_64"))]
fn detect_cpu_feature(name: &str) -> Option<bool> {
    let ecx = core::arch::x86_64::__cpuid(1).ecx;
    let bit = |n: u32| Some(ecx & (1 << n) != 0);
    match name {
        "sse3" => bit(0),
        "ssse3" => bit(9),
        "sse4.1" => bit(19),
        "sse4.2" => bit(20),
        "popcnt" => bit(23),
        // The core does not manage the extra CPU state these need, so they
        // are reported as missing whatever the CPU says.
        "avx" | "avx2" | "fma" | "avx512f" | "avx512dq" | "avx512vl" | "avx512vbmi"
        | "avx512bitalg" => Some(false),
        "bmi1" | "bmi2" | "lzcnt" => Some(false),
        _ => None,
    }
}

/// The runtime: create one and keep it.
pub struct Runtime {
    engine: Engine,
}

impl Runtime {
    pub fn new() -> Result<Self, Error> {
        let mut config = Config::new();
        settings::apply(&mut config);
        #[cfg(all(target_os = "none", target_arch = "x86_64"))]
        // SAFETY: `x86_float_abi_ok` is sound because the compiler is told
        // to use SSE4.1 and the one feature needing a floating-point helper
        // without FMA is disabled (see `settings`), so compiled code never
        // passes a float to the core's own (float-free) functions; values
        // cross the boundary in memory or integer registers.
        // `detect_host_feature` is sound because `detect_cpu_feature` asks
        // the CPU itself and never claims a feature the CPU lacks.
        unsafe {
            config.x86_float_abi_ok(true);
            config.detect_host_feature(detect_cpu_feature);
        }
        let engine = Engine::new(&config).map_err(|e| Error::Setup(format!("{e:?}")))?;
        Ok(Self { engine })
    }

    /// Advances the counter that running programs watch. Safe to call from
    /// an interrupt handler: it is a single atomic addition.
    pub fn tick(&self) {
        self.engine.increment_epoch();
    }

    /// Loads native code produced by `kiln-build`.
    ///
    /// # Safety
    /// `precompiled` must be the unmodified output of Kiln's own compile
    /// step. Wasmtime checks that the code was built with matching
    /// settings, but it cannot check that the machine code itself is safe.
    pub unsafe fn load(&self, precompiled: &[u8]) -> Result<Program, Error> {
        // SAFETY: passed on from the caller.
        let module = unsafe { Module::deserialize(&self.engine, precompiled) }
            .map_err(|e| Error::Load(format!("{e:?}")))?;
        Ok(Program {
            engine: self.engine.clone(),
            module,
        })
    }
}

/// Loaded code, ready to be started any number of times.
pub struct Program {
    engine: Engine,
    module: Module,
}

impl Program {
    /// Creates a running instance with its own memory and its own `host`.
    pub fn start<H: Host>(&self, host: H) -> Result<Instance<H>, Error> {
        let start_error = |e: wasmtime::Error| Error::Start(format!("{e:?}"));
        let mut linker = Linker::<H>::new(&self.engine);
        linker
            .func_wrap(
                "kiln",
                "print",
                |mut caller: Caller<'_, H>, ptr: u32, len: u32| {
                    let memory = caller.get_export("memory").and_then(|e| e.into_memory());
                    let Some(memory) = memory else {
                        wasmtime::bail!("kiln.print: the program exports no memory");
                    };
                    let (data, host) = memory.data_and_store_mut(&mut caller);
                    let range = ptr as usize..(ptr as usize).saturating_add(len as usize);
                    let Some(text) = data.get(range) else {
                        wasmtime::bail!("kiln.print: text is outside the program's memory");
                    };
                    host.print(text);
                    Ok(())
                },
            )
            .map_err(start_error)?;
        linker
            .func_wrap("kiln", "nop", || {})
            .map_err(start_error)?;

        let mut store = Store::new(&self.engine, host);
        // Call back at the first tick after the program starts running,
        // and after that one tick at a time.
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(|mut context| {
            Ok(if context.data_mut().time_slice_ended() {
                UpdateDeadline::Continue(1)
            } else {
                UpdateDeadline::Interrupt
            })
        });
        let instance = linker.instantiate(&mut store, &self.module).map_err(|e| {
            if e.is::<Trap>() {
                trap_error(e)
            } else {
                start_error(e)
            }
        })?;
        Ok(Instance { store, instance })
    }
}

/// A running program.
pub struct Instance<H: Host> {
    store: Store<H>,
    instance: wasmtime::Instance,
}

impl<H: Host> Instance<H> {
    pub fn host(&mut self) -> &mut H {
        self.store.data_mut()
    }

    /// Looks up one of the program's functions. `P` and `R` are its
    /// parameter and result types, for example `(u32, u32)` and `u32`.
    pub fn function<P, R>(&mut self, name: &str) -> Result<Function<P, R>, Error>
    where
        P: WasmParams,
        R: WasmResults,
    {
        let function = self
            .instance
            .get_typed_func::<P, R>(&mut self.store, name)
            .map_err(|e| Error::NoSuchFunction(format!("{name}: {e}")))?;
        Ok(Function {
            function,
            _types: PhantomData,
        })
    }

    /// Looks up a function and calls it.
    pub fn call<P, R>(&mut self, name: &str, params: P) -> Result<R, Error>
    where
        P: WasmParams,
        R: WasmResults,
    {
        self.function::<P, R>(name)?.call(self, params)
    }
}

/// One of a program's functions, ready to call repeatedly.
pub struct Function<P, R> {
    function: TypedFunc<P, R>,
    _types: PhantomData<fn(P) -> R>,
}

impl<P: WasmParams, R: WasmResults> Function<P, R> {
    /// Calls the function. If the program misbehaves, it is stopped and
    /// this returns [`Error::Trap`]; the instance can still be used.
    pub fn call<H: Host>(&self, instance: &mut Instance<H>, params: P) -> Result<R, Error> {
        self.function
            .call(&mut instance.store, params)
            .map_err(trap_error)
    }
}
