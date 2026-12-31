<!-- The documentation of ox-sqlite's root, its page on docs.rs:
core/crate.sh fills the @NAME@ fields (core/repo.py facts: versions, and
counts from the committed measurement lists) and gives it to the translator,
which writes it into src/lib.rs; its example runs as a doctest. In oxlift's own
gates it is the package's README too; in the ox-sqlite repository that is
README.md, written there, and begins with the same facts. It is the first thing
a new user reads: plain, short, and each number checked.
-->

SQLite @SQLITE_VERSION@ in safe Rust, with SQLite's own API: SQLite's own code,
translated to Rust by a program; not a rewrite. No C compiler, no `unsafe` code
in the crate, nor in any crate it depends on by default. For the API of
rusqlite @RUSQLITE_API@ over the same engine take [ox-rusqlite](https://docs.rs/ox-rusqlite).
A translation of SQLite, not made or endorsed by the SQLite developers.

**Use it when** you want SQLite in a program that builds without a C compiler
(also for musl, as on Alpine, for static builds and when cross-compiling; the
linker Rust needs is enough), or where an error in the database engine must not corrupt your
program's memory: at worst it ends the program, with a panic as a rule, or
spoils the engine's own data, the database included. This crate, not
ox-rusqlite, is for code written against SQLite's C functions, by their names,
or that needs one rusqlite's API does not have.

**Do not use it when**

- other programs, processes or containers use the database file while yours
  does. One process uses a file at a time by default, and a database in WAL mode
  cannot be shared between processes at all
  ([how to share a file](@REPO_URL@/blob/main/docs/limitations.md#other-processes-and-other-sqlite-programs)).
- you need C's speed. It takes about 1.6 times as long as SQLite in C on
  SQLite's own benchmark (speedtest1), and about 3 to 8 times where many rows, or
  calls of functions written in your program, cross between the engine and your
  code, or where connections are opened and closed all the time.
- you need extensions written in C, encryption, or raw pointers.

**To check it yourself.** `#![forbid(unsafe_code)]` stands in both crates, neither
has a build script, and no C source is among the default dependencies. They do not
contain `libsqlite3-sys`, so an advisory of `cargo audit` for that crate is not
about them; a CVE of SQLite itself can be, and they hold SQLite @SQLITE_VERSION@. They are not
related to `oxisqlite`, a crate over another engine.

**Install.** `cargo add ox-sqlite`.

A debug build of the engine is about ten times slower. These lines in your
`Cargo.toml` keep `cargo test` and `cargo run` fast:

```toml
[profile.dev.package.ox-sqlite]
opt-level = 3
```

The first build takes longer with them (115 s where it was 32 s, measured once), the
next ones do not: Cargo keeps the engine built.

**What proves it.** It gives the same results as SQLite in C on the 5.9 million
statements and queries of sqllogictest, each run with the optimizer on and off,
and on 46,391 cases of SQLite's fuzz corpus, and with ox-rusqlite over it passes
the @RUSQLITE_PASS@ of rusqlite's own tests that can be run against it. The own tests of 68
open-source projects ran over ox-rusqlite on 31 December 2026:
39,408 tests, 38,800 with the same result as on C; most of the others open one
file from two processes or read the files beside an open database. AI agents
write the translator; a change is accepted only when the tests against C pass.

**All limits**, and what to do about each:
[docs/limitations.md](@REPO_URL@/blob/main/docs/limitations.md).

# Example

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

The root of the crate is SQLite's C API with the same names and arguments, but
safe types: handles instead of pointers, slices instead of buffers, closures
instead of function pointers. A [`Library`] is one instance of SQLite with its own
memory, and SQLite's functions are its methods: @API_TYPED@ of them, every
function of `sqlite3.h` that this configuration builds. More examples:
[examples/ox-sqlite](@REPO_URL@/tree/main/examples/ox-sqlite).

It needs Rust @RUST_MIN@ or newer, and runs on 64-bit Linux (glibc and musl), macOS
on ARM, and Windows. If something does not work as with SQLite, please
[report it](@REPO_URL@/issues).
