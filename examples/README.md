# Examples

Small C programs and what oxlift makes of them. Each `NAME.c` is a whole
program; `NAME.rs` is its functions in Rust, exactly as the translator
wrote them, and `NAME.out` is what the built Rust program prints. Read a
pair side by side to see how the translation works.

| Example | The C | What to look at in the Rust |
| --- | --- | --- |
| [hello](hello.c) → [hello.rs](hello.rs) | hello, world | a string in the program's memory (`g::str`), a call of the C library |
| [list](list.c) → [list.rs](list.rs) | a linked list built from the arguments, and its sum | pointers, a struct's fields (`node::next`), `malloc`, a `while` loop |
| [wc](wc.c) → [wc.rs](wc.rs) | K&R's word count | plain local variables, `getchar`, `printf` with several arguments |
| [primes](primes.c) → [primes.rs](primes.rs) | the sieve of Eratosthenes | an array on the heap, read and written by index |
| [reverse](reverse.c) → [reverse.rs](reverse.rs) | each argument reversed in place | bytes of a string, a function clang puts inside `main` |
| [sort](sort.c) → [sort.rs](sort.rs) | `qsort` with a comparison function | a function pointer (`Ptr::func(f::by_value)`) |
| [longest](longest.c) → [longest.rs](longest.rs) | K&R's longest line | arrays that are locals (`frame`), three functions folded into one |
| [bug](bug.c) → [bug.rs](bug.rs) | a write through a null pointer | what a memory error does: a panic, where C is killed by the system |

## Running them

```sh
examples/run.sh            # all of them
examples/run.sh list wc    # some
```

For each example this translates the C, builds the Rust, builds the same
C with clang, runs both with the arguments and the input the C file's
first lines name (`// args:`, `// stdin:`), and checks that they print the
same and end with the same code. It also checks that the Rust is the
committed `NAME.rs`: the same input always gives byte-identical Rust.
The translator has to be built first (`./oxlift setup`,
[docs/development.md](../docs/development.md)).

The whole generated program is left in `build/examples/NAME`: a cargo
package (`src/main.rs`, `src/fns/f0.rs`) with the binary beside it.

```console
$ build/examples/list/list 3 4 5
12
$ build/examples/bug/bug no-colon-here
thread 'main' panicked at src/main.rs:49:5:
access of 4096 bytes at NULL + 0: outside the memory
```

After a change of the translator, `examples/run.sh --write` writes the
`.rs` and `.out` files again. The gate `examples` runs the check.

To translate a program of your own:

```sh
./oxlift c hello.c -o build/hello     # more sources: more arguments; flags after --
build/hello/hello
```

## Reading the Rust

**The program's memory is one array of bytes.** Every function takes it
as `mem: &mut [u8]`. A C pointer is a `Ptr`: an address in that array,
not a Rust reference. So nothing the C program does with its pointers
can reach anything outside the array, and the Rust needs no `unsafe`.

```rust
let value: u32 = mem.read(n, node::value);     // n->value
mem.write(n, node::next, list);                // n->next = list
let v: u8 = mem.read(from + (i as i64), 0);    // from[i]
```

`mem.read(p, c)` is the value at `p` plus `c` bytes; `mem.write(p, c, v)`
puts one there. Where the C names a struct's field, so does the Rust:
`node::value` and `node::next` are the field's offsets (0 and 8), in a
module the translator makes for each struct (`pub mod node` in
`main.rs`). `p + n` moves a pointer by `n` bytes, so `argv[i]` is
`argv + i * 8`.

**Each access is checked.** `read` and `write` check that the 4096 bytes
at the pointer are inside the memory, and panic if they are not
([bug.rs](bug.rs): a null pointer). The runtime keeps more than that free
around its objects, so a pointer to a real object always passes, and all
the accesses through one pointer make the same check, which the compiler
then makes once. What is not caught: an access that misses its object
and lands on another one inside the memory does what it does in C.

**`rt: &mut Runtime` is the program's state beside its memory**: where its
stack and its heap are, its open files. A function gets it if it needs
it, to allocate, to call the C library or to call through a pointer.
`sum` in [list.rs](list.rs) needs none and takes only `mem`.

**The C library is the runtime's.** `crt::c::malloc(mem, rt, 16)`,
`crt::c::strlen(mem, rt, s)`: safe Rust in the crate `crt`, working on
the same memory. `.cv()` is C's conversion between integer types where
the runtime's function has another width. A call with variable arguments
is a `va_call`: the arguments are listed (`Va::U` an integer, `Va::P` a
pointer, `Va::F` a double), put on the program's stack, and the callee
reads them as C's `va_list`:

```rust
va_call(mem, rt, &[Va::U(s as u64)], |mem, rt, va__| crt::c::printf(mem, rt, Ptr::global(g::_str), va__));
```

**Globals and strings are in the memory too.** `Ptr::global(g::_str)` is
the address of the string `"%d\n"`; `main.rs` lists every global with
its bytes (`GLOBALS`), and they are copied into the memory when the
program starts.

**Locals are Rust variables**, unless the C takes their address: those
live in the memory, on the program's stack. [longest.rs](longest.rs):
the two arrays of `main` are one frame (`rt.alloca(mem, 2008)`), `mod
frame` says where each is in it, and `rt.framed` gives the frame back
when the function returns.

**A function pointer is a number.** `Ptr::func(f::by_value)` in
[sort.rs](sort.rs) is the function's index; a call through a pointer
goes to `call::SIGNATURE` in `main.rs`, which looks the index up among
the functions of that signature. A pointer that is not such a function
panics.

**Integers are unsigned and wrap.** C's `int` is `u32`, `long` is `u64`,
`char` is `u8`; arithmetic is `wrapping_add` and the like, which is what
the C build's machine code does. Where C's operation is signed, the Rust
casts for it: `(argc as i32) <= 1`. So `-1` reads as `4294967295`
([wc.rs](wc.rs): `EOF`).

**The Rust has the shape of the optimized program.** oxlift reads the
program after clang's optimizer (`-O2`), because that is what makes the
Rust fast. So:

- small functions are inside their callers: in [list.rs](list.rs) `sum`
  is there as a function, and again inside `c_main`, where the label
  `'sum_exit` marks its end;
- library calls are the ones clang chose: `atoi` is `strtol`, a `printf`
  of a plain string is `puts`;
- a loop's test is often at its end, with one test before the loop
  (`loop { ... if done { break } }`); where the two tests are the same
  one, the Rust says `while`;
- C's `if`/`else` and `break` come out as labelled blocks: `'name: { ...
  break 'name; ... }` leaves the block, like a `goto` to its end;
- loop counters are widened to 64 bits (`wide`, `indvars`).

Names are C's: functions, parameters, variables and fields keep their
names; a second value of the same variable is `i_2`; a value C has no
name for takes the compiler's (`call_`, `arrayidx`) or `v`. The comment
over each function is where it is in the C.

**`main.rs` is the rest of the program**: the helpers every program gets
(`Access`: `read` and `write`; `va_call`), the globals (`g`, `GLOBALS`),
the functions whose address is taken (`f`), the structs' fields, the
calls through pointers (`call`), and `main`, which makes the memory,
copies the arguments into it and calls C's `main` (`c_main`).

A library is translated the same way, and gets a typed API on top:
[docs/safe.md](../docs/safe.md), [docs/api.md](../docs/api.md).
