<!-- The documentation of ox-rusqlite's root, its page on docs.rs:
core/crate.sh fills the @NAME@ fields (core/repo.py facts: versions, and
counts from the committed measurement lists) and gives it to the translator,
which writes it into src/lib.rs; its example runs as a doctest. In oxlift's own
gates it is the package's README too; in the ox-sqlite repository that is
docs/ox-rusqlite.md, written there, and begins with the same facts. It is the
first thing a new user reads: plain, short, and each number checked.
-->

SQLite @SQLITE_VERSION@ in safe Rust, with the API of rusqlite @RUSQLITE_API@: SQLite's own code,
translated to Rust by a program; not a rewrite. No C compiler, no `unsafe` code
in the crate, nor in any crate it depends on by default. It is made over
[ox-sqlite](https://docs.rs/ox-sqlite), which has SQLite's own API. A
translation of SQLite, not made or endorsed by the SQLite developers, nor by
rusqlite's.

**Use it when** you want SQLite in a program that builds without a C compiler
(also for musl, as on Alpine, for static builds and when cross-compiling; the
linker Rust needs is enough), or where an error in the database engine must not corrupt your
program's memory: at worst it ends the program, with a panic as a rule, or
spoils the engine's own data, the database included.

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

**Install.** `cargo add ox-rusqlite`. A project that uses rusqlite @RUSQLITE_API@ itself,
not through another crate such as r2d2_sqlite, moves by one line of its
`Cargo.toml`, if the three points above do not apply to it:

```toml
rusqlite = { package = "ox-rusqlite", version = "@CRATES_REQ@" }
```

A project on rusqlite 0.43 takes version 0.1 of this crate, or moves to rusqlite's
newer API with 0.2: [From 0.1 to 0.2](@REPO_URL@/blob/main/docs/ox-rusqlite.md#from-01-to-02).

Keep the features the line has. What to do about an error after that, of the
compiler or when the program runs:
[Moving from rusqlite](@REPO_URL@/blob/main/docs/ox-rusqlite.md#moving-from-rusqlite-errors-and-what-to-do).

A debug build of the engine is about ten times slower. These lines in your
`Cargo.toml` keep `cargo test` and `cargo run` fast:

```toml
[profile.dev.package.ox-sqlite]
opt-level = 3
```

The first build takes longer with them (115 s where it was 32 s, measured once), the
next ones do not: Cargo keeps the engine built.

**What proves it.** The engine gives the same results as SQLite in C on the 5.9
million statements and queries of sqllogictest, each run with the optimizer on
and off, and on 46,391 cases of SQLite's fuzz corpus. This crate passes the @RUSQLITE_PASS@
of rusqlite's own tests that can be run against it. The own tests of 68 open-source projects ran
on 31 December 2026: 39,408 tests, 38,800 with the same result as
on C; most of the others open one file from two processes or read the files
beside an open database. AI agents write the translator; a change is accepted
only when the tests against C pass.

**All limits**, and what to do about each:
[docs/limitations.md](@REPO_URL@/blob/main/docs/limitations.md).
What differs in the API itself:
[Differences from rusqlite](@REPO_URL@/blob/main/docs/ox-rusqlite.md#differences-from-rusqlite).

# Example

```rust
use ox_rusqlite::{params, Connection, Result};

fn main() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE fruit(name TEXT, n INTEGER)")?;
    db.execute("INSERT INTO fruit VALUES (?1, ?2)", params!["apple", 3])?;
    db.execute("INSERT INTO fruit VALUES (?1, ?2)", params!["pear", 4])?;

    let mut stmt = db.prepare("SELECT name FROM fruit WHERE n > ?1")?;
    let names: Vec<String> = stmt.query_map([3], |row| row.get(0))?.collect::<Result<_>>()?;
    assert_eq!(names, ["pear"]);
    Ok(())
}
```

Start with [`Connection`]. More examples:
[examples/ox-rusqlite](@REPO_URL@/tree/main/examples/ox-rusqlite).

It needs Rust @RUST_MIN@ or newer, and runs on 64-bit Linux (glibc and musl), macOS
on ARM, and Windows. If something does not work as with rusqlite or SQLite,
please [report it](@REPO_URL@/issues).
