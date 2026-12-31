<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/oxlift-shift-lockup-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/oxlift-shift-lockup-light.svg">
  <img alt="oxlift" src="docs/assets/oxlift-shift-lockup-light.svg" width="220">
</picture>

oxlift turns C libraries into safe Rust crates. It is one application
with one command, `oxlift`, and a library is a directory of data that says
what to translate and how to check the result. It reads the C program
as clang's optimizer leaves it (LLVM IR) and writes its functions as
Rust source that cargo builds; a library's API it reads through ClangIR,
clang's MLIR-based representation, which keeps C's types.
It is developed on one large, demanding codebase: SQLite, which becomes
the crates `ox-sqlite` and `ox-rusqlite`.

The output has no `unsafe`: every crate it makes says
`#![forbid(unsafe_code)]`. The C program's memory is one array of bytes in
the runtime crate `crt`, an instance's own, and every access is kept
inside it: whatever the C code does, it cannot touch the rest of the
program. A null pointer, an access outside that memory, a double free and
a handle used after its object was freed stop with a panic; an error that
stays inside the memory does what it does in C. Otherwise the Rust
behaves as the C build does, on every test in this repository, and the same
input always gives byte-identical Rust.

The project is a work in progress. SQLite, translated by it, is on crates.io:
[ox-rusqlite](https://crates.io/crates/ox-rusqlite) with rusqlite's API and
[ox-sqlite](https://crates.io/crates/ox-sqlite) with SQLite's own.

## A whole program

A linked list built from the command line, and the sum of its values
([examples/list.c](examples/list.c)):

```c
#include <stdio.h>
#include <stdlib.h>

struct node {
    int value;
    struct node *next;
};

int sum(const struct node *n) {
    int s = 0;
    while (n) {
        s += n->value;
        n = n->next;
    }
    return s;
}

int main(int argc, char **argv) {
    struct node *list = NULL;
    for (int i = 1; i < argc; i++) {
        struct node *n = malloc(sizeof *n);
        n->value = atoi(argv[i]);
        n->next = list;
        list = n;
    }
    printf("%d\n", sum(list));
    return 0;
}
```

What oxlift writes for it ([examples/list.rs](examples/list.rs), not
edited):

```rust
/// list.c:11
pub fn sum(mem: &mut [u8], mut n: Ptr) -> u32 {
    let mut s: u32 = 0;
    while !n.is_null() {
        let value: u32 = mem.read(n, node::value);
        s = value.wrapping_add(s);
        n = mem.read(n, node::next);
    }
    return s;
}

/// list.c:20
pub fn c_main(mem: &mut [u8], rt: &mut Runtime, argc: u32, argv: Ptr) -> u32 {
    rt.framed(|rt| {
        let mut s: u32;
        let mut i: u64;
        let mut list: Ptr;
        let mut n: Ptr;
        'sum_exit: {
            if (argc as i32) <= 1 {
                s = 0;
                break 'sum_exit;
            }
            let wide: u64 = argc as u64;
            i = 1;
            list = Ptr::NULL;
            loop {
                n = crt::c::malloc(mem, rt, 16);
                let __nptr: Ptr = mem.read(argv + (i as i64).wrapping_mul(8), 0);
                let call_: u64 = crt::c::strtol(mem, rt, __nptr, Ptr::NULL, 10).cv();
                mem.write(n, node::value, call_ as u32);
                mem.write(n, node::next, list);
                i = i.wrapping_add(1);
                if i != wide {
                    list = n;
                    continue;
                }
                s = 0;
                loop {
                    let value: u32 = mem.read(n, node::value);
                    s = value.wrapping_add(s);
                    n = mem.read(n, node::next);
                    if n.is_null() {
                        break 'sum_exit;
                    }
                }
            }
        }
        va_call(mem, rt, &[Va::U(s as u64)], |mem, rt, va__| crt::c::printf(mem, rt, Ptr::global(g::_str), va__));
        return 0;
    })
}
```

```console
$ build/examples/list/list 3 4 5
12
```

How to read it:

- **`mem` is the program's memory**, one array of bytes, and a `Ptr` is
  an address in it, not a Rust reference. `mem.read(n, node::next)` is
  C's `n->next`: it reads the field after checking that the node is
  inside the memory, and panics if it is not (a null pointer, say). The
  two reads of one node make the same check, so the compiled code checks
  each node once. No `unsafe` is needed, and whatever the C does with its
  pointers stays inside that array.
- **`rt` is the program's state beside its memory** (where its stack and
  heap are, its open files). A function takes it only if it needs it:
  `main` allocates and prints; `sum` takes only the memory.
- **`sum` reads as the C does.** Names are C's (`n`, `s`, `value`,
  `next`), and the comment says where the function is in the source.
  Integers are unsigned and wrap, as the C build's machine code does;
  where C's operation is signed the Rust casts for it
  (`(argc as i32) <= 1`).
- **`c_main` shows that the Rust is the optimized program.** oxlift
  reads the C after clang's optimizer, which is what makes the Rust
  fast. clang put `sum` inside `main` (the label `'sum_exit` marks where
  it ends), turned `atoi` into `strtol`, widened the counter to 64 bits
  (`wide`) and moved each loop's test to its end. `'sum_exit: { ...
  break 'sum_exit; ... }` is a block that can be left from inside, the
  form C's `if`/`else` and `break` take.
- **The C library is the runtime's**, safe Rust on the same memory:
  `crt::c::malloc(mem, rt, 16)`. `va_call` passes `printf` its variable
  arguments.

[examples/](examples) has more programs like this one (K&R's word count
and longest line, a sieve, `qsort` with a callback, a null-pointer bug
and what it does), a script that translates, builds and checks them
against their C builds, and a longer guide to reading the Rust.

## How far it gets on SQLite

SQLite 3.55.0 is about 277,000 lines of C, plus 42,000 for its shell. All
of it is translated and checked against the C build compiled by clang:

| Test | Result |
| --- | --- |
| sqllogictest (5.9 million statements and queries, each run with the optimizer on and off), on the library and through ox-rusqlite | same results as C |
| fuzzcheck (46,391 SQL test cases) | same output as C |
| SQLite's shell on its own test scripts | same output as C |
| rusqlite's own test suite against ox-rusqlite | all 304 that can be run against it pass |
| processes and threads on one database, crashes, fuzzing (gate `safe_ext`) | pass |
| speedtest1 against C at `-O2` | about 1.6× the time (an application: about 1.5×) |
| many rows, or calls of the program's functions, that cross between the engine and the program; connections opened and closed all the time | about 3 to 8× the time |
| a handle used after its object was freed; a pointer before an object | caught, as a panic; compared as in C |

## The crates

The translation of SQLite is made into two crates. Every file in them is
generated; nothing specific to SQLite is written by hand except small,
checked rule files.

**ox-sqlite** is SQLite with its own API: its root follows the C API
function by function (the same names, arguments and return codes), with
Rust types. Pointers become checked handles, buffers become slices,
callbacks become closures. All 358 functions that apply are covered, and
each is called by a test. Its runtime is safe too, and the operating
system is reached through `std` alone; its one dependency, on Windows,
is `jiff-tzdb` (the time zones' data), which has no `unsafe` either. An
optional feature, `byte_range_locks`, brings SQLite's own file locks and
with them crates that have `unsafe`.

**ox-rusqlite** has the API of [rusqlite](https://github.com/rusqlite/rusqlite)
0.44 over ox-sqlite from its version 0.2 on (0.1 has the API of rusqlite 0.43).
A project that uses that rusqlite itself, not through another crate, moves by one
line of its `Cargo.toml`, if the limits below do not stand in the way. It is generated from one pattern bound to
SQLite's API. It is measured by compiling rusqlite's own tests against it:
all 304 that can be run against it pass; the others use `unsafe` or what is
private in rusqlite.

The crates are kept in a repository of their own,
[ox-sqlite](https://github.com/timur-shaikhulin/ox-sqlite). One file
there, `oxlift.toml`, names the SQLite release and the version of oxlift;
its CI translates again and fails if the crates differ from the
translation by one byte ([docs/library-repo.md](docs/library-repo.md)).

Do not use them when

- other programs, processes or containers use the database file while yours
  does. One process uses a file at a time by default, and a database in WAL
  mode cannot be shared between processes at all;
- you need C's speed. They take about 1.6 times as long as SQLite in C on
  SQLite's own benchmark (speedtest1), and about 3 to 8 times where many rows,
  or calls of functions written in your program, cross between the engine and
  your code, or where connections are opened and closed all the time;
- you need extensions written in C, encryption, or raw pointers.

All limits, and what to do about each:
[docs/limitations.md](https://github.com/timur-shaikhulin/ox-sqlite/blob/main/docs/limitations.md).

```rust
use ox_rusqlite::{params, Connection, Result};

fn main() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE fruit(name TEXT, n INTEGER)")?;
    db.execute("INSERT INTO fruit VALUES (?1, ?2)", params!["apple", 3])?;
    db.execute("INSERT INTO fruit VALUES (?1, ?2)", params!["pear", 4])?;
    let total: i64 = db.query_row("SELECT sum(n) FROM fruit", [], |row| row.get(0))?;
    assert_eq!(total, 7);
    Ok(())
}
```

The same through ox-sqlite, SQLite's own API:

```rust
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    let (stmt, _rest) = lib.sqlite3_prepare_v2(db, Some(b"SELECT 6 * 7"))?;
    let stmt = stmt.expect("a statement");
    assert_eq!(lib.sqlite3_step(stmt)?, Step::Row);
    assert_eq!(lib.sqlite3_column_int(stmt, 0), 42);
    lib.sqlite3_finalize(stmt)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
```

## How it works

```
C sources ──clang -O2──────> LLVM IR ──ir-rust───> the functions ─┐
C sources ──clang -fclangir─> ClangIR ──cir-rust──> a library's API ┴─> safe Rust ──cargo──> program or crate
```

1. clang compiles each C file twice: to LLVM IR with its optimizations,
   and (for a library) to ClangIR. A patch to clang records in ClangIR
   what it does not keep (names, typedefs, enum constants, macros) and
   facts about pointers that the API needs.
2. `ir-rust` translates the optimized program: every function and global,
   as safe Rust over the runtime's memory. The code has the optimized
   program's shape (C's small functions inlined, its loops as the
   optimizer left them), not the source's, which is where its speed
   comes from; it carries C's names, which clang keeps beside the
   optimized program.
3. For a library, `cir-rust`, which knows C's types, writes the API over
   those functions: SQLite's own functions as typed methods, and
   rusqlite's shape over them. Both translators know every operation
   they accept and stop with an error on anything else, or on what has
   no safe Rust (a call to `setjmp`, inline assembly), rather than guess.
4. cargo builds the result with the runtime `crt` (`lang/c/crt`): the
   checked memory and the C library written in safe Rust.

The translator lives on top of LLVM, because it is built from clang's
libraries: `lang/c/llvm/oxlift-clang.patch` is its whole source, one diff
against the LLVM commit named in `toolchain.lock` (the translators are in
`clang/tools/ir-rust` and `clang/lib/CIR/Rust` there). `./oxlift setup`
fetches that commit of LLVM, applies the patch and builds it.

## Trying it

It needs Ubuntu 24.04 on x86-64. The first step builds LLVM and clang
from source, which takes a while and about 9 GB of disk.

```sh
./oxlift setup           # packages, Rust, LLVM with the translator, SQLite and the test data
./oxlift doctor          # the machine checked against toolchain.lock
```

Translate a C program and run it:

```sh
./oxlift c -o build/hello examples/hello.c
build/hello/hello
```

The examples, each translated, built and compared with its C build:

```sh
examples/run.sh
```

`./oxlift c` also takes a whole project through its compilation
database (`-p compile_commands.json`) and can make a library crate
(`--lib`) whose API is its header's functions in safe Rust.
`./oxlift c --help` lists the options.

The SQLite crates and every test:

```sh
./oxlift crate           # ox-sqlite and ox-rusqlite, with their tests
./oxlift --lib tinyhash crate   # a second, tiny library: one directory of data
./oxlift test            # every gate (about 20 minutes on 8 cores)
```

`./oxlift --help` lists every subcommand.

## Limitations

- C only. The translator host is Ubuntu 24.04 on x86-64, and the output
  relies on 64-bit little-endian guest ABI behaviour. The generated crates
  are CI-verified on Linux x86-64 (`x86_64-unknown-linux-gnu`), Linux ARM64
  (`aarch64-unknown-linux-gnu`), both also with musl, macOS ARM64 (`aarch64-apple-darwin`), and
  Windows x86-64 (`x86_64-pc-windows-msvc`), with Windows ARM64
  (`aarch64-pc-windows-msvc`) also admitted by the target guard; 32-bit and
  big-endian targets are rejected at compile time.
- About 1.6 times C's time (an application about 1.5 times), and 3 to 8 times where many
  rows or calls cross between SQLite and the program; where the rest goes:
  [docs/safe.md](docs/safe.md), "Speed".
- Only SQLite, tinyhash, the programs in `examples/` and the test programs
  in `lang/c/tests/` are known to translate. Other C code may use something the translator refuses: `setjmp`,
  inline assembly other than `rdtsc`, vector types, some atomics, `long double`
  (`lang/c/refusals.py` has a case of each kind).
- The limits of the SQLite crates are in their repository:
  [docs/limitations.md](https://github.com/timur-shaikhulin/ox-sqlite/blob/main/docs/limitations.md).

## Repository layout

| Path | What is there |
| --- | --- |
| `oxlift` | the command |
| `core/` | the shared part: settings, the gates, a library's crates and its repository's parts, setup |
| `lang/c/` | the C module: the driver, the runtime `crt` (checked memory and the C library in safe Rust), the core rules, the C tests, the LLVM branch's patch |
| `libs/sqlite/` | SQLite: its data (versions, options, rules), its suites and their tests, the documentation of its crates' roots |
| `libs/tinyhash/` | a second, tiny library: its data, its C and its test |
| `examples/` | small C programs beside their Rust, and a guide to reading it |
| `docs/` | how it works, how it is developed and measured, and the website (`docs/site`) |
| `NOTICE`, `CITATION.cff`, `CONTRIBUTING.md` | who made this, how to cite it, how to contribute |

## Documentation

| Document | What it covers |
| --- | --- |
| [examples/README.md](examples/README.md) | small programs and their translations; how to read the Rust |
| [docs/oxlift-design.md](docs/oxlift-design.md) | the application: its command, its layout, the C module, a library |
| [docs/development.md](docs/development.md) | working on oxlift: commands, gates, determinism, the LLVM branch |
| [docs/safe.md](docs/safe.md) | how the translation works: memory, pointers, the functions from the optimized program, a library's API |
| [docs/api.md](docs/api.md) | the two APIs and how they are generated |
| [docs/bench.md](docs/bench.md) | the speed against C, and how it is measured |
| [docs/library-repo.md](docs/library-repo.md) | a library's repository: one input, the generated zones, the images, the shared CI |
| [docs/gates-design.md](docs/gates-design.md), [ci-gates.md](docs/ci-gates.md) | the gates: here, and in the ox-sqlite repository's CI |

## How this project is made

The owner sets the direction and takes the decisions, AI agents (Claude,
Google Antigravity) write the code, and the gates carry correctness: a
change is done when every gate passes and the translation is
byte-identical on two runs. Founded and led by Timur Shaikhulin.
Contributors and partners are welcome: [CONTRIBUTING.md](CONTRIBUTING.md)
says what can be contributed and on what terms.

"oxlift" and the crate names "ox-<library>" refer to this project. If you
fork it, please use another name. This is a request: no trademark is
claimed or registered.

## Attribution

The code is free for any use, commercial and closed-source included, under
the licence below. Nothing in this section is a condition; it is what we
ask:

- keep [NOTICE](NOTICE) and the first line of each generated file
  (`@generated by oxlift ...`) where you copy the code;
- say "Translated with oxlift" where you name what your work is built on;
- in a publication, cite the project by [CITATION.cff](CITATION.cff).

## Licence

The code in this repository and the crates it produces are licensed under
either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
The changes to LLVM (`lang/c/llvm/oxlift-clang.patch`) are under LLVM's
licence, Apache-2.0 WITH LLVM-exception. SQLite is in the public domain; a
crate made from it carries SQLite's notice. A crate made from a library
with another licence takes a licence that satisfies it, and carries that
library's copyright and notice files unchanged.

Code generated by oxlift from your input is not covered by oxlift's
licence; its licence follows from the input's. We ask, but do not require,
that the '@generated by oxlift' header line is kept.
