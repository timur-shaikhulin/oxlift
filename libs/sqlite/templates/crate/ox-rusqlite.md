<!-- The README of ox-rusqlite, rusqlite's API over SQLite translated to
safe Rust: core/crate.sh fills the @NAME@ fields (core/repo.py
facts: versions, and counts from the committed measurement lists) and
copies it into the crate as README.md, also the crate's documentation, so
its examples run as doctests. Numbers marked (measured DATE) come from the
gates. Keep it plain: it is the first thing a new user reads.
-->

# ox-rusqlite

rusqlite's API over SQLite @SQLITE_VERSION@ translated to safe Rust. The
crate's root says `#![forbid(unsafe_code)]`, and so does the engine's,
[ox-sqlite](@REPO_URL@): no `unsafe` in either, and no C compiler.

```toml
[dependencies]
ox-rusqlite = { git = "@REPO_URL@" }
```

This is an unofficial translation of [SQLite](https://sqlite.org). It is not
affiliated with or endorsed by the SQLite developers, nor with rusqlite. It
is not on crates.io yet.

## A first example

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

If you know rusqlite, you know this API. Moving an existing project is
usually a matter of renaming the dependency:

```toml
[dependencies]
rusqlite = { package = "ox-rusqlite", git = "@REPO_URL@" }
```

## Limits, in short

All of them, with what to do about each, are in
[docs/limitations.md](@REPO_URL@/blob/main/docs/limitations.md); what differs in rusqlite's API itself is in
[Differences from rusqlite](@REPO_URL@/blob/main/docs/ox-rusqlite.md#differences-from-rusqlite).

- **Slower than SQLite's C**: about 1.5 times its time on SQLite's
  speedtest1, more for queries that give many rows and for functions of
  yours ([speed](@REPO_URL@/blob/main/docs/limitations.md#speed)). If you need C's speed and can accept the
  engine's sharing your program's memory, use rusqlite itself.
- **One process uses a database file at a time.** Another process with this
  crate gets "database is locked", unless both open it with `vfs=unix`. A WAL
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
- **Each connection has an instance of SQLite**, and they work at the same
  time, by SQLite's locks. Only those that share a database in memory or a
  cache, or have little memory, take turns
  ([connections](@REPO_URL@/blob/main/docs/limitations.md#connections-of-one-process)).
- **Each connection has its own memory**: at most 4 GiB, set aside as
  address space; on Windows it starts small and grows between calls
  ([memory](@REPO_URL@/blob/main/docs/limitations.md#memory)). In WAL mode it has three files open.
- **A WAL database has one name while it is open**: no hard link, no rename
  ([files](@REPO_URL@/blob/main/docs/limitations.md#files)).
- **Open a database after `fork`**, not before
  ([`fork` and crashes](@REPO_URL@/blob/main/docs/limitations.md#fork-and-crashes)).
- **Very deep SQL can overflow the stack**: nested expressions in a debug
  build, `LIKE` patterns with thousands of wildcards in any
  ([more](@REPO_URL@/blob/main/docs/limitations.md#deep-sql-and-the-stack)).
- **64-bit little-endian targets only**: Linux, macOS and Windows
  ([platforms](@REPO_URL@/blob/main/docs/limitations.md#platforms-and-builds)).
- **Not available:** raw pointers and what needs one, extensions in C,
  encryption, SQLite's error log
  ([more](@REPO_URL@/blob/main/docs/limitations.md#what-is-not-available), [in rusqlite's API](@REPO_URL@/blob/main/docs/ox-rusqlite.md#differences-from-rusqlite)).

## What it is

The crate follows rusqlite: `Connection`, `Statement`, `Row`, `params!`,
transactions and savepoints, user functions and aggregates, collations,
hooks, incremental blobs, backup, serialization, sessions and virtual
tables. rusqlite's own test suite (version @RUSQLITE_VERSION@), compiled
against this crate, passes @RUSQLITE_PASS@ of the @RUSQLITE_APPLICABLE@
tests that apply: every one that safe Rust can express.

It is generated, as the engine is: the translator writes it from one
pattern bound to SQLite's own API, ox-sqlite's. Nothing in it is written
by hand. A `Connection` gives access to that API through
`Connection::capi()`.

## Examples

The common tasks, as rusqlite's code: each example says
`use ox_rusqlite as rusqlite;` and is otherwise what a rusqlite user writes.

- [open a file in WAL mode with a busy timeout](@REPO_URL@/blob/main/examples/ox-rusqlite/wal_busy_timeout.rs)
- [parameters by position and by name](@REPO_URL@/blob/main/examples/ox-rusqlite/parameters.rs)
- [rows into structs](@REPO_URL@/blob/main/examples/ox-rusqlite/rows_into_structs.rs)
- [a transaction](@REPO_URL@/blob/main/examples/ox-rusqlite/transaction.rs)
- [connections across threads](@REPO_URL@/blob/main/examples/ox-rusqlite/threads.rs)
- [a function written in Rust, called from SQL](@REPO_URL@/blob/main/examples/ox-rusqlite/user_function.rs)
- [a blob read and written in place](@REPO_URL@/blob/main/examples/ox-rusqlite/blob.rs)
- [a backup](@REPO_URL@/blob/main/examples/ox-rusqlite/backup.rs)
- [a database as bytes, and back](@REPO_URL@/blob/main/examples/ox-rusqlite/serialize.rs)

How to run them: [examples/](@REPO_URL@/tree/main/examples).

## Features

Cargo features with rusqlite's names turn on the same optional
conversions: `chrono`, `time`, `jiff`, `uuid`, `url`, `serde_json`,
`i128_blob`, the `csvtab`, `array` and `series` virtual tables, and
waiting for a shared cache's lock (`unlock_notify`); `modern-full` and
`bundled-full` turn them on, as rusqlite's do. `byte_range_locks`
is this crate's own: it turns SQLite's own file locks on
([what it changes](@REPO_URL@/blob/main/docs/limitations.md#the-feature-byte_range_locks)) and brings in `nix` on
Linux and `file-guard` with `winapi` on Windows, which have `unsafe` code. `extra_check` (in
`modern-full`, too) makes `execute` refuse a query even if it returns no
row, and the pragma functions a pragma SQLite does not know, which takes a
query of the database before each. rusqlite's other features
(`bundled`, `modern_sqlite`, `functions`, `vtab`, `backup`, `blob`,
`session`, `preupdate_hook`, `hooks`, `trace`, `limits`, `serialize`,
`column_metadata`, `column_decltype`, `collation`, `cache`, `wal`,
`window`, `fallible_uint`, and those that say how SQLite's C is built or
bound) are accepted, and change nothing: the engine always has what they
turn on. Cargo refuses the ones for what is not available: `load_extension`,
`loadable_extension`, `pointer` and SQLCipher's.

`chrono` is here for programs that already use it with rusqlite. Its authors
no longer maintain it and recommend `jiff` or `time`
([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)),
so a new program should take one of those. The feature is off unless a program
asks for it, but `modern-full` and `bundled-full` turn it on.

## Building

- `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, the same two
  with `musl` (Alpine, static programs), `aarch64-apple-darwin`,
  `x86_64-pc-windows-msvc` (all checked in CI), and
  `aarch64-pc-windows-msvc` (the same code as Windows x86-64; not run in
  CI), as the engine.
- Requires Rust @RUST_MIN@ or newer (`rust-version = "@RUST_MIN@"`).
- The engine is about 23 MB of Rust, in one crate. A first release build
  of a project that uses it takes under a minute on 8 cores and about
  2.3 GB of memory (measured 2026-12-20); later builds reuse it. The
  package is about 3 MB.
- Its dependencies: ox-sqlite, at the exact version it was generated with,
  two small iterator crates (`fallible-iterator`,
  `fallible-streaming-iterator`) and `bitflags`, as rusqlite has them, plus
  the optional conversion crates of its features.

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

MIT OR Apache-2.0, at your option. SQLite is in the public domain; its
notice is kept in `NOTICE-SQLITE`.
