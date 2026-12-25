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
[ox-sqlite](@REPO_URL@/tree/main/ox-sqlite): no `unsafe` in either, and no
C compiler.

```toml
[dependencies]
ox-rusqlite = { git = "@REPO_URL@" }
```

This is an unofficial translation of [SQLite](https://sqlite.org). It is not
affiliated with or endorsed by the SQLite developers, nor with rusqlite. It
is not on crates.io yet.

**On Linux, a database your program is using cannot be opened by another
SQLite program** (the `sqlite3` tool, Python) until your program closes it:
it says "disk I/O error". Opened read-only, it is kept from them
only while your program reads. The crate has no `unsafe` code under
it, so it locks files with what Rust's standard library has, which SQLite in C
does not see; it keeps such programs out in another way ("Differences", below).

**On Windows, nothing else can read or copy a database your program is using**
until your program closes it: the `sqlite3` tool says "disk I/O error", a copy
fails. Opened read-only, it is so only while your program reads. To copy a
database that is in use, use `Connection::backup` or `VACUUM INTO`.

To share files with other programs by SQLite's own locks, on both, turn on the
feature `byte_range_locks`; it brings in the crate `nix` on Linux and
`file-guard` with `winapi` on Windows, which have `unsafe` code.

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

## What it is

The crate follows rusqlite: `Connection`, `Statement`, `Row`, `params!`,
transactions and savepoints, user functions and aggregates, collations,
hooks, incremental blobs, backup, serialization, sessions and virtual
tables. rusqlite's own test suite (version @RUSQLITE_VERSION@), compiled
against this crate, passes @RUSQLITE_PASS@ of the @RUSQLITE_APPLICABLE@
tests that apply.

It is generated, as the engine is: the translator writes it from one
pattern bound to SQLite's own API, ox-sqlite's. Nothing in it is written
by hand. A `Connection` gives access to that API through
`Connection::capi()`.

The price of the safe engine is speed: it takes about 1.5 times as long
as C SQLite on SQLite's speedtest1, and about 1.35 times as long on an
application's mix of inserts, lookups, aggregates, JSON and full-text
search on a file. If you need C's speed and can accept the engine's
sharing your program's memory, use rusqlite itself with its bundled C
build.

## Examples

The common tasks, as rusqlite's code: each example says
`use ox_rusqlite as rusqlite;` and is otherwise what a rusqlite user writes.

- [open a file in WAL mode with a busy timeout](@REPO_URL@/blob/main/ox-rusqlite/examples/wal_busy_timeout.rs)
- [parameters by position and by name](@REPO_URL@/blob/main/ox-rusqlite/examples/parameters.rs)
- [rows into structs](@REPO_URL@/blob/main/ox-rusqlite/examples/rows_into_structs.rs)
- [a transaction](@REPO_URL@/blob/main/ox-rusqlite/examples/transaction.rs)
- [connections across threads](@REPO_URL@/blob/main/ox-rusqlite/examples/threads.rs)
- [a function written in Rust, called from SQL](@REPO_URL@/blob/main/ox-rusqlite/examples/user_function.rs)
- [a blob read and written in place](@REPO_URL@/blob/main/ox-rusqlite/examples/blob.rs)
- [a backup](@REPO_URL@/blob/main/ox-rusqlite/examples/backup.rs)
- [a database as bytes, and back](@REPO_URL@/blob/main/ox-rusqlite/examples/serialize.rs)

Each runs with `cargo run --example NAME` in the crate's folder.

## Differences from rusqlite

- **One process per database file.** While a connection has a file open,
  another process (the `sqlite3` tool included) is refused it. WAL works
  inside the process. A file that is not in WAL mode is shared with others,
  by its locks, where it is opened read-only or with the `unix` VFS
  (`file:PATH?vfs=unix`) and no other connection of the process has it open
  in the default way.
  Unlike in SQLite, a file in WAL mode that is open is refused by another
  name (a hard link; a symbolic link is the same name), or once it was
  renamed: "unable to open database file" (`SQLITE_CANTOPEN`). SQLite accepts
  it, but two names have two logs, by which it can damage the file. A
  `-wal` file may be left when the last connection closes (a read-only one,
  for instance): then open the file by its first name, which copies the log
  into it, before the other name.
  As in SQLite, a file in WAL mode has a `-shm` file beside it: where that
  cannot be made, in a directory that cannot be written, even a read fails
  (`SQLITE_READONLY`, or `SQLITE_CANTOPEN` if a log was left there).
- **Linux: do not share a database between containers**, or between a container
  and its host, without the feature `byte_range_locks`: a program does not see
  that one in another container uses the file, and the file can be damaged. Nor
  mount a database file alone into a container (`-v app.db:/app.db`), with or
  without the feature: what SQLite keeps beside the file is not shared then.
  Mount its folder. A container that keeps a database to itself is fine.
- **Linux: other SQLite programs are kept out by a folder**, unless the feature
  `byte_range_locks` is on. While a connection uses a database, the name of its
  journal (`app.db-journal`) is a folder: other programs take it for a journal
  they cannot read, and give up with "disk I/O error" ("unable to open database
  file" where they write to a file that has no pages yet). The crate's own
  journal is a file in that folder. A file that another program has locked, also
  only to read, when a connection asks for it is refused: "database is locked".
  The folder takes a file descriptor: a database with a rollback journal holds
  two while it is in use, where SQLite holds one.
  - If your program is killed, or ends with a connection open (one in a
    `static`, or by `std::process::exit`), the folder stays, until this crate
    opens the file and closes it again: close the connections before the end. To
    use the file with another program first, when no program has it open, in its
    folder:

    ```sh
    rmdir app.db-journal
    mv app.db-journal/* app.db-hot && rm -d app.db-journal && mv app.db-hot app.db-journal
    rmdir "$(readlink app.db-journal)" && rm app.db-journal
    ```

    Each of the three does nothing where it does not fit. The first is for an
    empty folder. The second gives a journal in it the name that SQLite looks
    for: it is needed to repair the database, so do not delete it. The third is
    for a link to an empty folder, `app.db-ox-jrn0`, which a kill can leave. If
    there is a folder after that, open the database with this crate. ("Permission
    denied": `chmod u+x app.db-journal` first. "Unable to open database file",
    from this crate too: `chmod u+rw app.db-journal`, if that is a file, as the
    user who owns it.) If this crate says "disk I/O
    error" and the folder has several files, crashed states of the database were
    mixed by copying: move the database and its folder away together, then put
    the copy you want in their place, with its own folder. If the folder has one
    file, the database is an older state than that journal's. Where you have put
    a backup there after a crash, move the folder away. Where it is the crashed
    database itself (the power went with `synchronous=OFF`), it needs the
    journal: the second line above.
  - Copy, rename or restore a database after a crash together with its
    `app.db-journal`, as SQLite asks for (`cp -r`: it may be a folder). A program
    that copies the files beside a database in use one by one, or asks that they
    be regular files, meets the folder: use `byte_range_locks` there. Do not
    remove the folder while the database is open: this crate makes it again
    before it writes, but another program may come in between. In WAL mode
    `PRAGMA journal_mode` may say "database is locked" after that, until a
    connection has written.
  - To put a backup that has no journal in the place of a database, delete the
    database and its `app.db-journal` first, with `rm -r` (`remove_dir_all`), or
    move both away: `rm -f` and `remove_file` do not delete a folder. After a
    crash the journal of the old database is in it. This crate says "disk I/O
    error" and changes nothing if it sees that the journal is of a later state
    than the file: a backup was put in its place, or the database was copied
    while it was in use. As in SQLite, it is not always noticed that the two do
    not belong together: not after a crash in the first transaction of a new
    file, nor with every copy that was made in use, nor, with musl, where a new
    file has the number of the old one and as many changes or more.
  - It does not work in a folder your program may not write to: there another
    program is only refused if it has the file locked first. Nor does it stop a
    program that writes to a file without pages with `journal_mode=MEMORY` or
    `OFF`: a transaction that had begun here fails after that, and nothing is
    lost. Begin it again (after "database is locked", roll it back first; after
    "disk I/O error", if the program came during the commit, it is gone already).
    One of the two commits is lost, without an error, only if the program comes
    right between this crate's last look and its first write to the file; or
    during the commit, and yours is killed before it has looked; or in
    `locking_mode=EXCLUSIVE`, after a large first transaction was rolled back.
  - A connection opened read-only, or with `vfs=unix`, has the folder only while
    it reads or writes, and pays for it at each transaction, more than a short
    read costs: put many short reads into one `BEGIN` ... `COMMIT`, or use
    `byte_range_locks`. The lock is on the whole file, and a connection that
    can write takes it for itself even to read: processes with this crate read
    a file at the same time only if they opened it read-only. It may wait as long
    as reads of other processes overlap, where SQLite lets it go first: try again
    after "database is locked", or use `byte_range_locks`.
- **Windows: the whole file is locked**, unless the feature `byte_range_locks`
  is on, and Windows then lets no other program read a byte of it. A connection
  that can write takes the file for itself even to read; processes with this
  crate read a file at the same time only if they opened it read-only. A
  connection that can write is told "database is locked" while a read-only one
  that your program opened before it is in the middle of reading, unless the file
  is in WAL mode.
- **Windows: the time zone is the one at the first use.** The crate asks for it
  once, by starting Windows' own program `tzutil`. Where that is missing, local
  time is an error ("local time unavailable"); set `TZ` then, to a name such as
  `Europe/Berlin`.
- **Each connection has an instance of SQLite.** Threads with a connection each
  work at the same time, and wait for each other's locks as in rusqlite. Only
  connections that share a database in memory, by its name, or the cache of a
  file (`cache=shared`) share an instance and take turns, one call at a time;
  and all connections to one file where the process may not have much memory
  set aside (`ulimit -v`, `vm.overcommit_memory` 2; Windows, beyond 32
  connections). A function, hook or other callback of yours runs in the middle
  of such a call, so there it must not use, nor wait for a thread that uses,
  another connection that shares it.
- **A shared in-memory database cannot be attached beside another main
  database.** `file:m?mode=memory&cache=shared`, `file:/m?vfs=memdb` and
  `file::memory:?cache=shared` live in one instance, that of the connection
  which uses the name first. A connection with another main database, also one
  to the same file, that attaches or opens it gets an error ("the shared
  in-memory database "m" is in use ...", `SQLITE_CANTOPEN`), until the first
  has detached or closed it. To share one beside a file, open it by its name in
  each connection, and attach the file to that:
  `Connection::open("file:m?mode=memory&cache=shared")?.execute("ATTACH
  'app.db' AS app", [])`. (Not seen where the name is put together in the
  `ATTACH`, as `'file:m' || ?1`: write it whole, or give it as one parameter.)
- **A connection's memory grows between its calls, not in one.** Each connection
  has room for 4 GiB from the start, as address space, not as memory in use; less
  on a machine with less than 8 GB, under a limit (`ulimit -v`), and on Windows,
  where it counts as used: a connection to a file starts with 256 MiB there, the
  more there are the less, down to 32 MiB. A statement that needs more at once
  fails with "out of memory". As where SQLite has no memory, that can end the open
  transaction, undone, also if the statement only reads: ask `is_autocommit()`
  after it, or what you write next is on its own. Tried again it has more. A query
  is run again by itself, before its first row only, and not if a transaction has
  ended by it, if it has called a function of yours, or if it is traced.
- **In WAL mode each connection has three files open**, where SQLite's in one
  process have two and share the third: allow for that in `ulimit -n`.
- **A writer that does not wait is refused more often** than by SQLite in C, in
  WAL mode beside threads that read without a pause (some percent of its writes,
  where C had half a percent). Keep a busy timeout (5 seconds, if you set none).
- **No raw pointers.** Whatever needs one is not available:
  `Connection::handle()`, `ToSqlOutput::Pointer`, `Row::get_pointer`.
  Use SQLite's own API instead (`Connection::capi()`). A virtual table's
  `Inserts::on_conflict` and `Updates::on_conflict` take no handle, and
  `auto_extension::register_auto_extension` takes a Rust function
  (rusqlite's takes a C one and is `unsafe`). The `pointer` feature and
  loading C extensions are not available.
- **Connections are `Send`**, so values held by a virtual table must be
  `Send` too. The `array` module's `Rc` stays with the statement; SQLite
  gets a copy of its values.
- **Stricter or milder in a few places.** A NUL byte in the SQL of
  `execute_batch`, or in the name of a savepoint, a schema or a parameter,
  is `Error::NulError`: SQLite would ignore the text after it. A transaction
  or savepoint with `DropBehavior::Panic` panics when it is dropped open, but
  not when its `commit` fails (that is the error, and it is rolled back), and
  not during another panic, where rusqlite ends the process. `restore` from a
  file that does not exist is an error, where rusqlite makes the file and
  empties the destination.
- **What SQLite keeps for the whole process belongs to one instance.**
  `PRAGMA temp_store_directory` holds for that connection only. To set the directory of temporary files for all, set the
  environment variable `SQLITE_TMPDIR` (on Windows `TMP`) before the first
  connection is opened. SQLite's error log (`trace::config_log` and
  `trace::log`) is not available.
- **A changed `TZ` is seen.** The date functions' `localtime` and `utc` use
  the environment variable `TZ` as it is at the call. With SQLite's C on
  Linux, a change while the program runs has no effect.
- **A statement that waits for a lock of a connection it shares an instance
  with** is tried again after each wait, and a progress handler is called for
  the steps of each try. One that has given a row or called a function of yours
  is not started again: it fails with "database is locked" at once, without
  waiting for the busy timeout.
- **Callbacks that can run again.** While a call waits for a lock, the progress
  handler can be called for each try, the authorizer too for `VACUUM`, a pragma
  that needs a lock (`journal_mode`, `wal_checkpoint`, `user_version`) and a
  changeset's `apply`, and a trace for the statements of an `apply`. Functions,
  collations, the update and commit hooks and a virtual table's `sync` are not
  called again.
- **An aggregate's state is `'static`.** `Aggregate<A, T>` needs an `A`
  that borrows nothing (rusqlite's may), as safe Rust cannot keep another
  between the calls for two rows.
- **`ffi`.** `code_to_str` gives SQLite's own text for a code, which is worded
  otherwise than rusqlite's. The constants `SQLITE_TRACE_*`,
  `SQLITE_PREPARE_*`, `SQLITE_DESERIALIZE_*` and `SQLITE_SERIALIZE_NOCOPY` are
  `i32`, not `u32`; their values are the same.

Every one of rusqlite's tests that safe Rust can express passes
(@RUSQLITE_PASS@ of @RUSQLITE_APPLICABLE@). Two cannot: SQLite writing
through a raw pointer, and reading a changeset through `& &mut dyn Read`.

Cargo features with rusqlite's names turn on the same optional
conversions: `chrono`, `time`, `jiff`, `uuid`, `url`, `serde_json`,
`i128_blob`, the `csvtab`, `array` and `series` virtual tables, and
waiting for a shared cache's lock (`unlock_notify`); `modern-full` and
`bundled-full` turn them on, as rusqlite's do. `byte_range_locks`
is this crate's own ("Differences", above). `extra_check` (in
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
  with `musl` (Alpine, static programs; the crates' own tests run there),
  `aarch64-apple-darwin`, `x86_64-pc-windows-msvc` (all CI-verified), and
  `aarch64-pc-windows-msvc` (enabled in the target guard), as the engine.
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
  limit: `set_limit(Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 5000)`.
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
