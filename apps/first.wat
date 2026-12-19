;; Kiln's first program: a hand-written WebAssembly module used to check
;; that precompiled code runs inside the core, can call into the core, and
;; is stopped cleanly when it misbehaves.
(module
  ;; Writes `len` bytes of this module's memory, starting at `ptr`, to the
  ;; console.
  (import "kiln" "print" (func $print (param $ptr i32) (param $len i32)))
  ;; Does nothing. Used to measure the cost of calling into the core.
  (import "kiln" "nop" (func $nop))

  (memory (export "memory") 1)
  (data (i32.const 16) "hello from WebAssembly")

  (func (export "hello")
    (call $print (i32.const 16) (i32.const 22)))

  (func (export "print_range") (param $ptr i32) (param $len i32)
    (call $print (local.get $ptr) (local.get $len)))

  (func (export "add") (param i32 i32) (result i32)
    (i32.add (local.get 0) (local.get 1)))

  ;; Floating point, passed as raw bits so the core never handles a float.
  (func (export "float_average_bits") (param i64 i64) (result i64)
    (i64.reinterpret_f64
      (f64.div
        (f64.add (f64.reinterpret_i64 (local.get 0)) (f64.reinterpret_i64 (local.get 1)))
        (f64.const 2))))

  ;; Rounding needs SSE4.1; without it the compiler would emit a call to a
  ;; helper in the core.
  (func (export "float_floor_bits") (param i64) (result i64)
    (i64.reinterpret_f64 (f64.floor (f64.reinterpret_i64 (local.get 0)))))

  ;; Stores a value in memory and reads it back.
  (func (export "store_and_load") (param $address i32) (param $value i32) (result i32)
    (i32.store (local.get $address) (local.get $value))
    (i32.load (local.get $address)))

  ;; The three ways to misbehave.
  (func (export "read_memory") (param $address i32) (result i32)
    (i32.load (local.get $address)))

  (func (export "divide") (param i32 i32) (result i32)
    (i32.div_u (local.get 0) (local.get 1)))

  (func $recurse (export "recurse_forever") (result i32)
    (i32.add (call $recurse) (i32.const 1)))

  (func (export "unreachable")
    unreachable)

  ;; Never returns on its own: the core has to stop it.
  (func (export "spin_forever")
    (loop $again (br $again)))

  ;; A long floating-point calculation that keeps four values in registers
  ;; from one turn of the loop to the next. Used to check that a program's
  ;; floating-point work survives being switched with another program's.
  (func (export "float_work") (param $seed i64) (param $n i32) (result i64)
    (local $a f64) (local $b f64) (local $c f64) (local $d f64)
    (local.set $a (f64.reinterpret_i64 (local.get $seed)))
    (local.set $b (f64.mul (local.get $a) (f64.const 1.5)))
    (local.set $c (f64.add (local.get $a) (f64.const 2.25)))
    (local.set $d (f64.div (local.get $a) (f64.const 3)))
    (loop $again
      (local.set $a (f64.sqrt (f64.add (f64.mul (local.get $a) (local.get $a)) (local.get $b))))
      (local.set $b (f64.add (f64.mul (local.get $b) (f64.const 0.999999))
                             (f64.div (local.get $c) (f64.add (local.get $d) (f64.const 1)))))
      (local.set $c (f64.add (f64.floor (f64.mul (local.get $c) (f64.const 1.000001))) (f64.const 0.5)))
      (local.set $d (f64.add (f64.mul (local.get $d) (f64.const 0.5)) (f64.mul (local.get $a) (f64.const 1e-9))))
      (local.set $n (i32.sub (local.get $n) (i32.const 1)))
      (br_if $again (local.get $n)))
    (i64.reinterpret_f64
      (f64.add (f64.add (local.get $a) (local.get $b)) (f64.add (local.get $c) (local.get $d)))))

  ;; Benchmarks: a loop that calls into the core `n` times, and the same
  ;; loop without the call.
  (func (export "call_nop") (param $n i32)
    (loop $again
      (call $nop)
      (local.set $n (i32.sub (local.get $n) (i32.const 1)))
      (br_if $again (local.get $n))))

  (func (export "spin") (param $n i32)
    (loop $again
      (local.set $n (i32.sub (local.get $n) (i32.const 1)))
      (br_if $again (local.get $n)))))
