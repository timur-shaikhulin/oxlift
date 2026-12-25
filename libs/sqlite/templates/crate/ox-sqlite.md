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
`#![forbid(unsafe_code)]`: no `unsafe` anywhere in it. The operating system
is reached through `std`.

**On Linux, a database your program is using cannot be opened by another
SQLite program** (the `sqlite3` tool, Python) until your program closes it:
it says "disk I/O error". Opened read-only, it is kept from them
only while your program reads. The crate has no `unsafe` code under
it, so it locks files with what Rust's standard library has, which SQLite in C
does not see; it keeps such programs out in another way ("Files", below).

**On Windows, nothing else can read or copy a database your program is using**
until your program closes it: the `sqlite3` tool says "disk I/O error", a copy
fails. Opened read-only, it is so only while your program reads. To copy a
database that is in use, use SQLite's backup functions or `VACUUM INTO`.

To share files with other programs by SQLite's own locks, on both, turn on the
feature `byte_range_locks`; it brings in the crate `nix` on Linux and
`file-guard` with `winapi` on Windows, which have `unsafe` code.

For rusqlite's API over the same engine, use
[ox-rusqlite](@REPO_URL@/tree/main/ox-rusqlite), which is built on this
crate.

```toml
[dependencies]
ox-sqlite = { git = "@REPO_URL@" }
```

This is an unofficial translation of [SQLite](https://sqlite.org). It is not
affiliated with or endorsed by the SQLite developers. It is not on
crates.io yet.

SQLite is the source of truth. The translation adds no features and fixes
no bugs of its own; SQL behaves as SQLite's documentation says, and where
this crate behaves differently from SQLite, the translation is wrong.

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

## Examples

The common tasks through SQLite's own API, each as short as the same
task in C:

- [open a file in WAL mode with a busy timeout](@REPO_URL@/blob/main/ox-sqlite/examples/wal_busy_timeout.rs)
- [parameters by position and by name](@REPO_URL@/blob/main/ox-sqlite/examples/parameters.rs)
- [rows into structs](@REPO_URL@/blob/main/ox-sqlite/examples/rows_into_structs.rs)
- [a transaction](@REPO_URL@/blob/main/ox-sqlite/examples/transaction.rs)
- [connections across threads](@REPO_URL@/blob/main/ox-sqlite/examples/threads.rs)
- [a function written in Rust, called from SQL](@REPO_URL@/blob/main/ox-sqlite/examples/user_function.rs)
- [a blob read and written in place](@REPO_URL@/blob/main/ox-sqlite/examples/blob.rs)
- [a backup](@REPO_URL@/blob/main/ox-sqlite/examples/backup.rs)
- [a database as bytes, and back](@REPO_URL@/blob/main/ox-sqlite/examples/serialize.rs)

Each runs with `cargo run --example NAME` in the crate's folder.

## What makes it different

SQLite is written in C. Every other way to use it from Rust links that C
code, which is fast and well tested but shares your program's memory: a
bug or a misuse somewhere in the engine can corrupt it.

This crate is the same SQLite, translated line by line into safe Rust by
oxlift. The engine works in a memory of its own, one array of bytes for
each instance, and every read and write is kept inside it: whatever the
engine does, it cannot touch your program's memory. A null pointer, an
access outside that memory and a handle used after its object was freed
stop with a panic; a bug that stays inside the engine's memory can spoil
the engine's own data, as it would in C, and nothing else.
There is no `unsafe` code in the crate, the runtime included: files and
locks go through `std`; with the feature `byte_range_locks` the locks are
`nix`'s on Linux and `file-guard`'s on Windows. Local time is the runtime's own;
on Windows `jiff-tzdb`, which has no `unsafe` either, brings the zones' data, and
the system's zone is asked for once, by starting Windows' program `tzutil`
(missing, local time is an error unless `TZ` names a zone).
`jiff-tzdb` is the only dependency, on Windows alone.
Nothing in the crate is written by hand. A new SQLite release is a new run
of the translator.

The price is speed: the engine takes about 1.5 times as long as C SQLite
on SQLite's speedtest1, and about 1.35 times as long on an application's
mix of work on a file. If you need C's speed and can accept its sharing
your program's memory, use SQLite's C (rusqlite with its bundled build,
for one).

## SQLite's own API

**The crate's root** is SQLite's C API, function by function, with the
same names and arguments but safe types: handles instead of pointers,
slices instead of buffers, closures instead of function pointers. A
`Library` is one instance of SQLite, with its own memory; its functions are
its methods. It covers @API_TYPED@ functions, every function of `sqlite3.h`
that this configuration builds, and each one is called by a test. Use it
when you are porting C code, or need what rusqlite's API does not offer.

### Files

One process uses a database file at a time: while a `Library` has a file
open, another process (the `sqlite3` tool included) is refused it. Inside
the process any number of libraries can have it open, or attached, in WAL
mode too: they wait for each other's locks as processes do. A file that is
not in WAL mode is shared with other processes, by its locks, where
it is opened read-only or with the `unix` VFS, and no connection of the
process has it open in the default way.

Unlike in SQLite, a file in WAL mode that is open is refused by another
name (a hard link; a symbolic link is the same name), or once it was
renamed: "unable to open database file" (`SQLITE_CANTOPEN`). SQLite accepts
it, but two names have two logs, by which it can damage the file. A `-wal`
file may be left when the last connection closes (a read-only one, for
instance): then open the file by its first name, which copies the log into
it, before the other name.

As in SQLite, a file in WAL mode has a `-shm` file beside it, also in the
default way: where that cannot be made, in a directory that cannot be
written, even a read fails (`SQLITE_READONLY`, or `SQLITE_CANTOPEN` if a log
was left there). Each library has the file, its log and the `-shm` file open,
three descriptors (SQLite's connections in one process share the third). In WAL
mode a writer that does not wait is refused (SQLITE_BUSY) more often than by
SQLite in C beside threads that read without a pause: some percent of its writes,
where C had half a percent. Set a busy timeout.

**Containers.** On Linux, do not share a database between containers, or between
a container and its host, without the feature `byte_range_locks`: a program does
not see that one in another container uses the file, and the file can be damaged.
Nor mount a database file alone into a container (`-v app.db:/app.db`), with or
without the feature: what SQLite keeps beside the file is not shared then. Mount
its folder. A container that keeps a database to itself is fine.

On Linux, without the feature, other SQLite programs are kept
out by a folder: while a library uses a database, the name of its journal
(`app.db-journal`) is a folder, which they take for a journal they cannot read:
they give up with "disk I/O error" ("unable to open database file" where they
write to a file that has no pages yet). The library's own journal is a file in
that folder. A file that another program has locked, also only to read, when a
library asks for it is refused (SQLITE_BUSY). The folder takes a file descriptor:
a database with a rollback journal holds two while it is in use, where SQLite
holds one. For a file opened read-only or with
the `unix` VFS the folder is there only while it is read or written, and paid for
at each transaction, more than a short read costs: put many short reads into one
`BEGIN` ... `COMMIT`, or use the feature. The lock is
on the whole file, and a connection that can write takes it for itself even to
read: processes with this crate read a file at the same time only if they opened
it read-only. It may wait as long as reads of other processes overlap, where
SQLite lets it go first: try again after SQLITE_BUSY, or use the feature.

If the program is killed, or ends with a file open (`std::process::exit`, a
connection in a `static`), the folder stays, until this crate opens the file and
closes it again: close the files before the end. To use the file with another
program first, when no program has it open, in its folder:

```sh
rmdir app.db-journal
mv app.db-journal/* app.db-hot && rm -d app.db-journal && mv app.db-hot app.db-journal
rmdir "$(readlink app.db-journal)" && rm app.db-journal
```

Each of the three does nothing where it does not fit. The first is for an empty
folder. The second gives a journal in it the name that SQLite looks for: it is
needed to repair the database, so do not delete it. The third is for a link to an
empty folder, `app.db-ox-jrn0`, which a kill can leave. If there is a folder after
that, open the database with this crate. ("Permission denied": `chmod u+x
app.db-journal` first. "Unable to open database file", from this crate
too: `chmod u+rw app.db-journal`, if that is a file, as the user who owns it.) If this crate says "disk I/O error" and the folder has
several files, crashed states of the database were mixed by copying: move the
database and its folder away together, then put the copy you want in their
place, with its own folder. If the folder has one file, the database is an older
state than that journal's. Where you have put a backup there after a crash, move
the folder away. Where it is the crashed database itself (the power went with
`synchronous=OFF`), it needs the journal: the second line above.

Copy, rename or restore a database after a crash together with its
`app.db-journal`, as SQLite asks for (`cp -r`: it may be a folder). A program that
copies the files beside a database in use one by one, or asks that they be
regular files, meets the folder: the feature `byte_range_locks` does without. Do
not remove the folder while the database is open: this crate makes it again
before it writes, but another program may come in between. In WAL mode
`PRAGMA journal_mode` may be refused (SQLITE_BUSY) after that, until a library
has written.

To put a backup that has no journal in the place of a database, delete the
database and its `app.db-journal` first, with `rm -r` (`remove_dir_all`), or move
both away: `rm -f` and `remove_file` do not delete a folder. After a crash the
journal of the old database is in it. This library says SQLITE_IOERR and changes
nothing if it sees that the journal is of a later state than the file: a backup
was put in its place, or the database was copied while it was in use. As in
SQLite, it is not always noticed that the two do not belong together: not after a
crash in the first transaction of a new file, nor with every copy that was made
in use, nor, with musl, where a new file has the number of the old one and as
many changes or more.

The folder does not work where the program may not make one, in a folder it may
not write to; there another program is only refused if it has the file locked
first. Nor does it stop a program that writes to a file without pages with
`journal_mode=MEMORY` or `OFF`: a transaction that had begun here fails after
that, and nothing is lost. Begin it again (after SQLITE_BUSY, roll it back first;
after SQLITE_IOERR_FSYNC, if the program came during the commit, it is gone
already). One of the two commits is lost, without an error, only if the program
comes right between this library's last look and its first write to the file; or
during the commit, and yours is killed before it has looked; or in
`locking_mode=EXCLUSIVE`, after a large first transaction was rolled back.

On Windows, without the feature, the whole file is locked too, and Windows then
lets no other program read a byte of it: the `sqlite3` tool says "disk I/O
error". A connection that can write takes the file for itself even to read. One
is refused (SQLITE_BUSY) while a read-only one that the program opened before it
is in the middle of reading, unless the file is in WAL mode.

## Tested

The safe engine gives the same results as the C build of the same
sources on (verified across Linux x86-64, Linux ARM64, macOS ARM64, and
Windows x86-64 for `sqllogictest`, `safe-ext`, `rusqlite-api`, `crate`,
and `msrv`):

| Suite | Size |
| --- | --- |
| sqllogictest | 11,879,758 queries |
| SQLite's fuzzcheck corpus | 46,391 cases |
| the SQLite shell's test scripts | 17 scripts |

The crate's own tests cover its API, including a virtual table, a VFS,
an FTS5 tokenizer and a page cache written in safe Rust.

## Building

- `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, the same two
  with `musl` (Alpine, static programs; the crates' own tests run there),
  `aarch64-apple-darwin`, `x86_64-pc-windows-msvc` (all CI-verified), and
  `aarch64-pc-windows-msvc` (same Windows backend, enabled in the target
  guard). Other targets are refused at compile time with `compile_error!`.
- Requires Rust @RUST_MIN@ or newer (`rust-version = "@RUST_MIN@"`).
- The engine is one large Rust file (about 18 MB). A first release build
  of a project that uses it takes under a minute on 8 cores and about
  2.3 GB of memory (measured 2026-12-20); later builds reuse it. The
  package is about 3 MB.
- In a debug build, an expression nested a few hundred levels deep needs
  more stack than a thread's usual 2 MB: give the thread more, or build
  the engine with `opt-level = 1` (`[profile.dev.package.ox-sqlite]`).
- In a release build too, a `LIKE` or `GLOB` pattern with more than about 8,000
  `%` or `*` overflows a stack of 2 MB, which ends the program (SQLite's C: with
  about twice as many). If others give your program its patterns, lower the
  limit with `sqlite3_limit` (SQLITE_LIMIT_LIKE_PATTERN_LENGTH), to 5,000 bytes
  for example.
- Self-contained: the safe runtime (`crt`) is folded inside `src/crt/` (with
  its Linux x86-64 guest ABI mapping in `src/crt/linux_abi.rs`). Only
  `jiff-tzdb` (local time) on Windows is required.

## Configuration

SQLite is translated once with a fixed set of options: rusqlite's bundled
options plus FTS5, R-Tree, sessions,
the pre-update hook, snapshots, `carray`, normalized SQL and the math
functions. Cargo features cannot change them, because they would need a new
translation.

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
