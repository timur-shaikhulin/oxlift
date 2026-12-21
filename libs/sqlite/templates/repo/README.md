<!-- The README of the ox-sqlite repository, the generated home of SQLite's
translation: core/repo.sh fills the @NAME@ fields
(core/repo.py, libs/sqlite/lib.py: versions, commits, counts from the committed
measurement lists). It is the first page a visitor sees: keep it plain.
-->

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/ox-sqlite-lockup-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="assets/ox-sqlite-lockup-light.svg">
  <img alt="ox-sqlite" src="assets/ox-sqlite-lockup-light.svg" width="260">
</picture>

[SQLite](https://sqlite.org) @SQLITE_VERSION@, translated to safe Rust. This
repository holds two crates made from the same C source:

| Crate | What it is |
| --- | --- |
| [ox-rusqlite](ox-rusqlite) | the API of [rusqlite](https://crates.io/crates/rusqlite) over ox-sqlite: a program written for rusqlite switches by one line in its `Cargo.toml` |
| [ox-sqlite](ox-sqlite) | the whole engine in safe Rust, with SQLite's own API, function by function |

Neither has any `unsafe` code, the runtime under the engine included: each
crate's root says `#![forbid(unsafe_code)]`. The engine works in a
memory of its own, one array of bytes for each instance, and nothing it
does reaches outside it: a bug that would corrupt your program's memory
in C can spoil at most the engine's own data. A null pointer, an access
outside that memory and a handle used after its object was freed stop
with a panic.

**Not released yet.** The crates are not on crates.io, and their APIs may
still change; take them from this repository by git, as below. Today's
limits:

- Platforms: Linux x86-64 (`x86_64-unknown-linux-gnu`), Linux ARM64
  (`aarch64-unknown-linux-gnu`), macOS ARM64 (`aarch64-apple-darwin`), and
  Windows x86-64 (`x86_64-pc-windows-msvc`) are CI-verified; Windows ARM64
  (`aarch64-pc-windows-msvc`) uses the same Windows backend and is admitted
  by the target guard. 32-bit and big-endian targets are rejected at compile
  time.
- They take about 1.5 times the time of SQLite's C on its benchmark and
  about 1.35 times on an application, and their first build
  takes about a minute and 2.9 GB of memory.
- One process uses a database file at a time, and the connections of one
  file take turns, one call at a time.

Both are unofficial translations. They are not affiliated with or endorsed
by the SQLite developers.

## SQLite is the source of truth

Everything in these crates comes from SQLite's own source code, as the
SQLite developers release it on [sqlite.org](https://sqlite.org). The
translation adds no features and fixes no bugs of its own: how SQL
behaves, what each function does and how it is documented are SQLite's,
and [SQLite's documentation](https://sqlite.org/docs.html) applies as
written. Where the translation behaves differently from SQLite, the
translation is wrong; please report it in [this repository's issues](@REPO_URL@/issues).

What changed between versions is in [CHANGELOG.md](CHANGELOG.md).

## Getting started

Add the crate you want from this repository:

```toml
[dependencies]
ox-rusqlite = { git = "@REPO_URL@" }
```

```rust
use ox_rusqlite::{params, Connection, Result};

fn main() -> Result<()> {
    let db = Connection::open("fruit.db")?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS fruit(name TEXT, n INTEGER)")?;
    db.execute("INSERT INTO fruit VALUES (?1, ?2)", params!["apple", 3])?;
    let total: i64 = db.query_row("SELECT sum(n) FROM fruit", [], |row| row.get(0))?;
    println!("{total} fruit");
    Ok(())
}
```

If your project already uses rusqlite, you can try the safe translation
without changing your code:

```toml
[dependencies]
rusqlite = { package = "ox-rusqlite", git = "@REPO_URL@" }
```

rusqlite's own test suite (version @RUSQLITE_VERSION@) passes @RUSQLITE_PASS@ of its @RUSQLITE_APPLICABLE@
applicable tests against ox-rusqlite. The [crate's README](ox-rusqlite)
lists the differences.

For SQLite's own API in safe Rust, see [ox-sqlite](ox-sqlite).

## Requirements

- Supported 64-bit little-endian targets: `x86_64-unknown-linux-gnu`,
  `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`,
  `x86_64-pc-windows-msvc` (all CI-verified), and `aarch64-pc-windows-msvc`
  (same Windows backend, enabled in the target guard). Other targets are
  refused at compile time with `compile_error!`.
- Rust @RUST_MIN@ or newer (the crates declare `rust-version = "@RUST_MIN@"`
  and are tested with Rust @RUST_MIN@ and @RUSTC_VERSION@).
- The first build takes a while: the translated engine is one large source
  file. For ox-sqlite (and so ox-rusqlite), expect under a minute on
  8 cores and about 2.3 GB of memory.

## How this repository is made

Nothing here is written by hand. Every file, this README included, is
produced by oxlift, a
translator from C to Rust, from SQLite's released source. The repository
changes only when SQLite or the translator changes, and each commit names
the versions it was made from. Even [CHANGELOG.md](CHANGELOG.md) is
computed, by comparing each version with the one before. oxlift is at
[github.com/timur-shaikhulin/oxlift](https://github.com/timur-shaikhulin/oxlift). To
report a problem, open an issue in [this repository](@REPO_URL@/issues); its fix
is made in oxlift and reaches this repository with the next regeneration.

Every test that oxlift runs on these crates can be run from this
repository alone, without the translator: [gates/](gates) holds the
gates, the translations they check and their data. `gates/run` runs the full
replay suite on Ubuntu 24.04 x86-64, and `gates/core/platform_gates.py` runs
the shipped-crate gates (`crate`, `msrv`, `rusqlite-api`, `safe-ext`, `slt`)
on Linux x86-64, Linux ARM64, macOS ARM64, and Windows x86-64. CI runs them
on every change.

This version was made from:

| Input | Version |
| --- | --- |
| SQLite | @SQLITE_VERSION@ (the amalgamation, SHA3-256 `@SQLITE_SHA3@`) |
| oxlift | `@OXLIFT_COMMIT@` |
| the translator (oxlift's LLVM branch) | `@LLVM_BRANCH_COMMIT@`, on LLVM `@LLVM_COMMIT@` |
| rustc | @RUSTC_VERSION@ |

## What is where

| Path | Contents |
| --- | --- |
| `ox-rusqlite/` | rusqlite's API (`src/lib.rs`, generated from one pattern bound to SQLite's API) over ox-sqlite, and its tests |
| `ox-sqlite/` | the translated engine and SQLite's API (`src/lib.rs`), its bundled runtime (`src/crt/`), and their tests |
| `gates/` | every gate, runnable without the translator (`gates/run`; its README) |
| `NOTICE`, `CITATION.cff` | who made this and from what, and how to cite it |

## Attribution

The code is free for any use, commercial and closed-source included, under
the licence below. Nothing in this section is a condition; it is what we
ask:

- keep [NOTICE](NOTICE) and the first line of each generated file
  (`@generated by oxlift ...`) where you copy the code;
- say "Translated with oxlift" where you name what your work is built on;
- in a publication, cite the project by the repository's
  [CITATION.cff](CITATION.cff).

## Licence

The translations and the runtime are licensed under either
[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. SQLite
is in the public domain; its notice is in [NOTICE-SQLITE](NOTICE-SQLITE).
