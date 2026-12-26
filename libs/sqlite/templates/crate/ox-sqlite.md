<!-- The README of ox-sqlite, SQLite translated to safe Rust:
core/crate.sh fills the @NAME@ fields (core/repo.py facts:
versions, and counts from the committed measurement lists) and copies it
into the crate as README.md, also the crate's documentation, so its
examples run as doctests. Numbers marked (measured DATE) come from the
gates. Keep it plain: it is the first thing a new user reads.
-->

# ox-sqlite

SQLite @SQLITE_VERSION@, translated to safe Rust, with SQLite's own API. The
database engine and its C API are Rust code, and the crate's root says
`#![forbid(unsafe_code)]`: no `unsafe` anywhere in it, nor in what it
depends on. The operating system is reached through `std`.

For rusqlite's API over the same engine, use
[ox-rusqlite](@REPO_URL@/blob/main/docs/ox-rusqlite.md), which is built on
this crate.

```toml
[dependencies]
ox-sqlite = { git = "@REPO_URL@" }
```

This is an unofficial translation of [SQLite](https://sqlite.org). It is not
affiliated with or endorsed by the SQLite developers. It is not on
crates.io yet.

SQLite is the source of truth. The translation adds no features and fixes
no bugs of its own; SQL behaves as SQLite's documentation says. Where this
crate behaves differently from SQLite, other than in the limits below, the
translation is wrong.

## A first example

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

## Limits, in short

All of them, with what to do about each, are in
[docs/limitations.md](@REPO_URL@/blob/main/docs/limitations.md).

- **Slower than SQLite's C**: about 1.5 times its time on SQLite's
  speedtest1, more where many rows or callbacks cross the API
  ([speed](@REPO_URL@/blob/main/docs/limitations.md#speed)).
- **One process uses a database file at a time.** Another process with this
  crate gets `SQLITE_BUSY`, unless both open it with `vfs=unix`. A WAL
  database cannot be shared between processes
  ([how to share a file](@REPO_URL@/blob/main/docs/limitations.md#other-processes-and-other-sqlite-programs)).
- **Other SQLite programs are kept out** (the `sqlite3` tool, Python) while
  your program uses a database. On [Linux](@REPO_URL@/blob/main/docs/limitations.md#linux) they get "disk I/O
  error", and a folder `app.db-journal` can stay behind if your program is
  killed. On [Windows](@REPO_URL@/blob/main/docs/limitations.md#windows) nothing else can read or copy the file.
- **If other SQLite programs write to the same database, or containers share
  it, turn on the feature [`byte_range_locks`](@REPO_URL@/blob/main/docs/limitations.md#the-feature-byte_range_locks).**
  All then see each other's locks. It brings in crates that have `unsafe` code:
  `nix` (Linux), `file-guard` with `winapi` (Windows).
- **Each `Library` has its own memory**: at most 4 GiB, set aside as address
  space; on Windows it starts small ([memory](@REPO_URL@/blob/main/docs/limitations.md#memory)). Any number of
  them can use one file, and each has three files open in WAL mode
  ([connections](@REPO_URL@/blob/main/docs/limitations.md#connections-of-one-process)).
- **A WAL database has one name while it is open**: no hard link, no rename
  ([files](@REPO_URL@/blob/main/docs/limitations.md#files)).
- **Open a database after `fork`**, not before
  ([`fork` and crashes](@REPO_URL@/blob/main/docs/limitations.md#fork-and-crashes)).
- **Very deep SQL can overflow the stack**: nested expressions in a debug
  build, `LIKE` patterns with thousands of wildcards in any
  ([more](@REPO_URL@/blob/main/docs/limitations.md#deep-sql-and-the-stack)).
- **64-bit little-endian targets only**: Linux, macOS and Windows
  ([platforms](@REPO_URL@/blob/main/docs/limitations.md#platforms-and-builds)).
- **Not available:** extensions in C, encryption, memory-mapped I/O
  ([more](@REPO_URL@/blob/main/docs/limitations.md#what-is-not-available)).

## Examples

The common tasks through SQLite's own API, each as short as the same
task in C:

- [open a file in WAL mode with a busy timeout](@REPO_URL@/blob/main/examples/ox-sqlite/wal_busy_timeout.rs)
- [parameters by position and by name](@REPO_URL@/blob/main/examples/ox-sqlite/parameters.rs)
- [rows into structs](@REPO_URL@/blob/main/examples/ox-sqlite/rows_into_structs.rs)
- [a transaction](@REPO_URL@/blob/main/examples/ox-sqlite/transaction.rs)
- [connections across threads](@REPO_URL@/blob/main/examples/ox-sqlite/threads.rs)
- [a function written in Rust, called from SQL](@REPO_URL@/blob/main/examples/ox-sqlite/user_function.rs)
- [a blob read and written in place](@REPO_URL@/blob/main/examples/ox-sqlite/blob.rs)
- [a backup](@REPO_URL@/blob/main/examples/ox-sqlite/backup.rs)
- [a database as bytes, and back](@REPO_URL@/blob/main/examples/ox-sqlite/serialize.rs)

How to run them: [examples/](@REPO_URL@/tree/main/examples).

## What makes it different

SQLite is written in C. Every other way to use it from Rust links that C
code, which is fast and well tested but shares your program's memory: a
bug or a misuse somewhere in the engine can corrupt it.

This crate is the same SQLite, translated into safe Rust by oxlift. The
engine works in a memory of its own, one array of bytes for each instance,
and every read and write is kept inside it: whatever the engine does, it
cannot touch your program's memory. A null pointer, an access outside that
memory and a handle used after its object was freed stop with a panic; a
bug that stays inside the engine's memory can spoil the engine's own data,
as it would in C, and nothing else. Nothing in the crate is written by
hand. A new SQLite release is a new run of the translator.

## SQLite's own API

**The crate's root** is SQLite's C API, function by function, with the
same names and arguments but safe types: handles instead of pointers,
slices instead of buffers, closures instead of function pointers. A
`Library` is one instance of SQLite, with its own memory; its functions are
its methods. It covers @API_TYPED@ functions, every function of `sqlite3.h`
that this configuration builds, and each one is called by a test. Use it
when you are porting C code, or need what rusqlite's API does not offer.

## Tested

The safe engine gives the same results as the C build of the same
sources on:

| Suite | Size |
| --- | --- |
| sqllogictest | 11,879,758 queries |
| SQLite's fuzzcheck corpus | 46,391 cases |
| the SQLite shell's test scripts | 44 scripts |

The crate's own tests cover its API, including a virtual table, a VFS,
an FTS5 tokenizer and a page cache written in safe Rust. All of it runs on
Linux x86-64. On Linux ARM64, macOS ARM64 and Windows x86-64 the crate's
own tests, rusqlite's suite and a part of sqllogictest run; on Linux with
musl the crate's own tests.

## Features and dependencies

- No feature is on by default, and then the crate has one dependency, on
  Windows alone: `jiff-tzdb`, the time zones' data, which has no `unsafe`
  either.
- `byte_range_locks` turns SQLite's own file locks on
  ([what it changes](@REPO_URL@/blob/main/docs/limitations.md#the-feature-byte_range_locks)). It brings in `nix`
  on Linux, and `file-guard` with `winapi` on Windows, which have
  `unsafe` code.
- SQLite is translated once with a fixed set of options: rusqlite's bundled
  options plus FTS5, R-Tree, sessions, the pre-update hook, snapshots,
  `carray`, normalized SQL and the math functions. Cargo features cannot
  change them, because they would need a new translation.

## Building

- `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, the same two
  with `musl` (Alpine, static programs), `aarch64-apple-darwin`,
  `x86_64-pc-windows-msvc` (all checked in CI), and
  `aarch64-pc-windows-msvc` (the same code as Windows x86-64; not run in
  CI). Other targets are refused at compile time with `compile_error!`.
- Requires Rust @RUST_MIN@ or newer (`rust-version = "@RUST_MIN@"`).
- The engine is about 23 MB of Rust, in one crate. A first release build
  of a project that uses it takes under a minute on 8 cores and about
  2.3 GB of memory (measured 2026-12-20); later builds reuse it. The
  package is about 3 MB.
- Self-contained: the safe runtime (`crt`) is inside the crate, in
  `src/crt/`. No C compiler is needed.

## Attribution

The code is free for any use, commercial and closed-source included, under
the licence below. Nothing in this section is a condition; it is what we
ask:

- keep `NOTICE` and the first line of each generated file
  (`@generated by oxlift ...`) where you copy the code;
- say "Translated with oxlift" where you name what your work is built on;
- in a publication, cite the project by the repository's
  [CITATION.cff](@REPO_URL@/blob/main/CITATION.cff).

## Licence

The translation and its runtime: MIT OR Apache-2.0, at your option. SQLite
is in the public domain; its notice is kept in `NOTICE-SQLITE`.
