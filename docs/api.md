# The two safe APIs: ox-sqlite and ox-rusqlite

How the safe crate's public API is generated from SQLite's own sources,
with no hand-written code in the crate (D2, D30).

* **Level 1** (the crate `ox-sqlite`, at its root, D38):
  SQLite's own API, every item of `sqlite3.h`, as close to C as safe Rust
  allows. What the library returns in its memory is borrowed from it
  (D32).
* **Level 2** (the crate `ox-rusqlite`): rusqlite's shape,
  generated over Level 1 only and measured by rusqlite's own tests.

Three sources of facts cover the API: the header (declarations, SQLite's
own object tags, its documentation), the implementation (which oxlift
translates anyway, and which no binding generator normally has), and a
small file of checked rules for what neither says (libs/sqlite;
lang/c/rules/README.md). A rule that no longer matches the header or the
implementation stops the translation (`cir-rust --check-rules`).

A wrong rule is not a safety problem: over the safe engine every pointer
access is checked, so a wrong ownership or lifetime rule gives a panic in
the tests, not memory corruption.

## Level 1: SQLite's own API, typed

Level 1 is every item `sqlite3.h` declares with the crates' options, under
C's names, one Rust function per C function, the same parameters in the
same order, and no C types. It is complete (gate
`api`: 358 of 366 functions typed, 8 not applicable), so nothing needs a
raw pointer. Each pointer's Rust type comes from its facts
(`./oxlift report api-facts`; the generator is EmitCapi.cpp).

How each C type is written:

| C | In Level 1 | From |
| --- | --- | --- |
| integer, floating point | the same | header |
| an opaque object (`sqlite3 *`) | `Handle<T>`; `Option<Handle<T>>` only where NULL means something the header documents (`sqlite3_next_stmt`'s first statement, `sqlite3_realloc`'s new block; rule `api.nullable`); `T **` out: returned (below) | header; null: rule |
| `const char *` in | `impl AsText` (`&str`, `String`, `&CStr`, `CString`, bytes; copied in with a terminator; freed after the call unless the library keeps it); `Option<&str>` only where NULL means something the header documents (`sqlite3_open_v2`'s VFS, `sqlite3_wal_checkpoint_v2`'s schema; rule `api.nullable`) | header, rule (nul), kept: rule |
| text the library returns | borrowed from the `Library` until its next call: `Option<&CStr>`, `Option<&[u8]>` (length from a companion: `sqlite3_column_bytes`); never converted | pointer facts |
| text the caller frees (`sqlite3_mprintf`'s, `*pzErrMsg`) | copied out unchanged, `CString` / `Vec<u8>`, and freed with the function the owner fact names | pointer facts |
| pointer + length | `&[u8]`, `&mut [u8]` (copied in, and back); the length is not a parameter | pointer facts |
| an out-parameter (`T **`, `int *`, `char **`) | returned, not a parameter: the result is the outputs, in C's order (`sqlite3_db_status` gives `(cur, hi)`), after C's own result when it has one; a handle set on success is `Handle<T>` (rule `api.result ... some=`); `&i32` in, `&mut i32` read and written | body (the place analysis), rule |
| a pointer into an input (`*pzTail`) | returned as `&'s [u8]`: the rest of the input slice | rule (into) |
| buffer + destructor (`sqlite3_bind_text`) | the buffer, copied in; no destructor parameter (SQLITE_TRANSIENT) | header |
| UTF-16 text | `&[u16]` in (a 0 added), `Vec<u16>` out (copied: the library's bytes are not aligned u16s for safe code) | rule (nul16) |
| a filename (`sqlite3_filename`) | `Handle<sqlite3_filename>`: it points into a larger buffer SQLite walks; its text `Library::filename_text` | rule |
| the allocator's memory (`sqlite3_malloc`, `sqlite3_serialize`) | `Handle<Alloc>`, its bytes `Library::alloc_bytes(h, n)` (checked) | rule |
| an input the library keeps after the call | copied into the library's memory, and the copy freed when the library is done with it: a database image (`sqlite3_deserialize`: always told `SQLITE_DESERIALIZE_FREEONCLOSE`, the copy is its own), an array (`sqlite3_carray_bind_v2`: by its destructor), a changeset (`sqlite3changeset_start`: with the iterator). Where C wants a static string (a pointer's type, `SQLITE_DBCONFIG_MAINDBNAME`'s name): one copy for each text, until the `Library` is dropped | rule (kept) |
| `...`, `va_list` | `&mut [Arg]`: `Int`, `Uint64`, `Double`, `Text` (copied in for the call), `Ptr` (a handle's: `Arg::from(h)`; `Arg::Ptr(None)` for NULL), `OutInt` / `OutInt64` (written back); 8-byte slots in the library's memory, a `va_list` object over them; a wrong one is the function's error or a checked panic | header |
| function pointer + user data (+ destructor) | `Option<Box<dyn FnMut(&mut Library, ...) -> R + Send>>`: a function pointer of its own in the library (crt's objects table, the last arm of every `call_N`); while it runs it has the `Library` (its memory and state lent for the call); what C passes typed by the callback's facts (`Handle`, `Option<&CStr>` copied out, `&[u8]` / `&mut [u8]`, `&[Handle<sqlite3_value>]`, `&[Option<&CStr>]`, `&mut i32`); user data is what it captures; dropped by the library's destructor (a rule names it: `api.kind X=destructor`), held until replaced (the same function, handles, names, numbers), until its connection is gone (after `sqlite3_close_v2` with something still open: when the last of it is closed) or the `Library` drops, or for the call when not kept; a call that fails drops the closure, also where C's leaves the data to the caller (`sqlite3_create_collation_v2`) | header; facts of the callback's parameters: header, rules (`xCompare.2=param:1`, `cb*`, `cb*void`); kept: body, rule |
| `void *` that C code keeps for the user (`sqlite3_bind_pointer`, auxdata, client data) | `Option<Box<dyn Any + Send>>`, dropped through its destructor; the getters `Option<&mut (dyn Any + Send)>` | rule |
| an argument whose type an op selects and no rule types | `Option<Handle<Void>>`, given its type by `Handle::cast` and read checked (`Library::text`, `Library::get`) | |
| struct of function pointers (`sqlite3_module`, `sqlite3_vfs`, ...) | C's struct as a Rust struct of closures (D35): `sqlite3_module { iVersion, xCreate: Option<Arc<dyn Fn(...)>>, ... }`, made into C's struct in the library's memory when registered, dropped with the registration; the same `Arc` in two fields is one function in C (an eponymous table's `xCreate = xConnect`); its functions typed by facts of their parameters (rules by the table's name: `xCreate.4=handle_out`) | header, rules |
| struct with data (`sqlite3_index_info`, `sqlite3_vtab`) | `Handle<R>` (R a `Struct`: its size and Level 1's views), every field through its views: `l.view(h).nConstraint()`, `l.view_mut(h).set_estimatedCost(..)`; a pointer field is `Option<Handle<X>>` (X what C's type points to: a record, `Text`, a number, `Func`, `Void`, `Handle<..>` for a pointer to pointers), read with `l.element(h, i)`, `l.text(h)`, `l.get(h, i)`, `l.handle_at(h, i)`; `l.alloc_record::<R>()` | header (the record) |
| a result code (`int`, rule `api.result code`) | `Result<T, Error>`, T the outputs (`()` for none): `Error` holds the code the function returned, the extended code and the library's message, read at the failing call (the connection's, when it is this error's; a statement's connection; an out-parameter that is the message, `sqlite3_exec`'s `pzErrMsg`; else `sqlite3_errstr`); `sqlite3_open*` closes the handle it gave on failure, after reading its message; codes of success other than `SQLITE_OK` typed: `Step::{Row, Done}` (`sqlite3_step`, `sqlite3changeset_next`), `BackupStep::{More, Done}`, `SQLITE_DONE` / `SQLITE_NOTFOUND` as `Ok(None)` | rule |
| an `int` that is not a code (`sqlite3_column_count`, `sqlite3_errcode`) | `i32` | (no rule) |
| an `int` that takes a group of the header's constants (open flags, `sqlite3_db_config`'s ops, `sqlite3_limit`'s ids, a value's type) | a type of the group: `OpenFlags`, `DbConfig`, `Limit`, `Datatype`, ...: a newtype of C's integer whose constants keep C's names and values (`OpenFlags::SQLITE_OPEN_READWRITE`); a flag set has `\|`, `&`, `contains`; `Display` shows C's names; `.0` and `From` give the integer | rule `api.constants` |
| a callback's arguments a code selects (`sqlite3_trace_v2`'s P and X) | one enum: `TraceEvent::Stmt { stmt, sql }`, `Profile { stmt, nanoseconds }`, `Row { stmt }`, `Close { db }` | rule `api.event` |
| constants, those of the headers it includes too (not the system's) | `pub const`, C's names; an enum's have the number type behind it (`color_RED: u32`) | header (bindgen) |
| global variables | functions of `Library` | header |

An `Error` displays as SQLite's own name, number and message, and the
SQL's offset where SQLite gives one:
`SQLITE_CONSTRAINT_UNIQUE (2067): UNIQUE constraint failed: t.x`,
`SQLITE_ERROR (1): no such column: nosuch at offset 7`; the result codes
are a group (`ResultCode`, what `sqlite3_errcode` returns). A checked
access that fails inside the engine panics with a message that names the
Level 1 function it stopped in, says that a handle used after it was
freed is the caller's error and anything else a fault of the translation,
and asks for a report at the repository; a panic of a closure the caller
gave goes through unchanged, and one of the `Drop` of what a closure owns, or of
a value the caller gave, ends where the engine drops it.

**After a panic that went through the engine nothing of it runs again.** It
came in the middle of what the engine was doing, so its memory and its files
are half changed, and going on would write that into the database. The library
closes its files at once, as the end of the process would; every call that
can fail then fails (Level 1: `SQLITE_INTERNAL`; Level 2: `SqliteFailure`,
`InternalMalfunction`), closing included, which writes nothing. The database is
as after a crash: opened anew, at once if the program likes, it has every
committed row and nothing of what was not. This is so for a panic of the
engine and, at Level 1, for one of a closure too. Level 2 catches the panics of
the closures it is given before they reach the engine, so there they are errors
of the call and the connection goes on. A handle that is refused because its
object was freed stops nothing: the engine had not run.

What a call is given is copied into the library's memory. Where a copy does
not fit, the answer is the one the engine has for a value it cannot take
(rule `api.result`): the code of no memory, or of a value longer than the
connection takes, is the function's error and the connection's; a bound
parameter becomes NULL, after the engine's own checks of the statement and the
index; a function's result fails the statement. `sqlite3_blob_read`,
`sqlite3_blob_write` and `sqlite3_str_append` are then called for parts of the
buffer (a preupdate hook sees each part of a blob written so), and
`sqlite3_snprintf`'s text is made in a block of its own and cut. A function
that can say so in no way (`sqlite3_strglob`) panics with its name.

A pointer whose facts are missing is a handle of what its C type points
to (`Option<Handle<Void>>` for `void *`) and counts as not typed in the
report; nothing is guessed. `Library::m` (the engine's memory) is not
public.

The proof (D22): every function is called by a test of the crate
(libs/sqlite/tests/crate/sqlite3/api.rs); rusqlite's own suite and sqllogictest
run on Level 2 (gates `rusqlite_api`, `safe_slt_api`).


## Level 2: rusqlite's shape, a pattern bound by rules

Level 2 is not written for SQLite. cir-rust holds
one pattern, "an SQL database API in rusqlite's shape"
(`clang/lib/CIR/Rust/Level2.rs.inc`): generic Rust that names no
library: `Connection`, `Statement`, `Rows`, `Row`, `Params` and `params!`,
`ToSql` / `FromSql`, `Value` / `ValueRef`, `Error` / `ErrorCode`,
`Transaction` / `Savepoint`, `OpenFlags`. It calls only the module `l1`,
which EmitLevel2.cpp makes from the library's rules: a rule `api.level2`
on a function gives its role (`sqlite3_step` is `step`, `sqlite3_prepare_v3`
is `prepare`, 158 roles) and the constants, SQL and names the pattern needs
(`ROW=SQLITE_ROW`, `BEGIN_DEFERRED="BEGIN DEFERRED"`,
`code.ConstraintViolation=SQLITE_CONSTRAINT`,
`open.SQLITE_OPEN_READ_ONLY=SQLITE_OPEN_READONLY`). Each role's signature
is checked against the one Level 1 generated for the function; a missing
role or key stops the translation. A role is typed as C's function (its
outputs as parameters, a result code as `i32`): `l1` adapts Level 1's
`Result` and returned outputs back to that shape, so the
pattern reads as C reads. A library without these rules has no
Level 2.

How it holds the library (D31, D32): a `Connection` owns its
`capi::Library` in a `RefCell`, each call borrows it for the call;
statements, rows and transactions borrow the connection. A row's values
are copied out of the library when it is stepped to, so `Row::get_ref`
borrows Rust memory and a closure given a row may use the connection.
`conn.capi()` reaches Level 1. The translated engine is a private module,
so `ox-sqlite`'s public face is Level 1 only, at its root: no type
of the engine or the runtime (`Ptr`, `Runtime`, `Record`) in a public signature.

Level 2 is a crate of its own: `cir-rust --level2-out FILE
--level2-engine CRATE` writes it as a crate root whose first item is
`use CRATE as capi;`, so the pattern's `capi::` and `crate::capi::` name the
engine crate's Level 1; lang/c/translate.py (`--level2-out DIR`) makes its
package, depending on the engine by path and exact version, and its
dependencies and features from the pattern's `// oxlift:` lines.

Callbacks: SQL functions, aggregates and window functions,
collations, the busy handler, hooks (commit, rollback, update, preupdate,
progress, authorizer, write-ahead log) and `trace_v2` are Level 1
closures wrapped in rusqlite's types. A closure is given what it needs
copied out of the library (a function's arguments; of a preupdate's row
each value when it is first asked for);
`collation_needed`'s `&Connection` is the connection itself: the library
asks for the collation in the middle of preparing a statement, the
function is called after that, with the instance free, and the statement
is prepared again (what an authorizer answered the first time is not
asked again). Only for a statement the library itself prepares again
while it runs is it a connection holding the library lent for the call,
which copies the instance's memory.

The core: `Rows` is rusqlite's
`FallibleStreamingIterator` and `Rows::map` its `FallibleIterator` (the
crates are dependencies of the safe crate, named by the pattern: D34),
the statement cache, pragmas, `Batch`, `TransactionState`, column
metadata.

Objects: blobs, serialized databases, backups and sessions.
Two connections are two instances (D31), so a backup is two of the library's
own, one in each: the source's writes pages to a file that is a megabyte of
memory (a VFS of closures), the destination's reads them from it, piece by
piece. Neither side holds more of the database than that. Each step looks at
the source first: it is busy when the library's own backup would be, and when
it has changed the last step copies all of it again (the destination shows
nothing of a copy before its end). The two instances are never held at once.
A changeset, its iterator and a changegroup use a library instance of their
own; the iterator reads the changeset, which it shares, in pieces of 64 KiB
(`Library::changeset_from`).

Conversions: std's `NonZero*`, and other crates' types
behind rusqlite's feature names (`chrono`, `time`, `jiff`, `url`, `uuid`,
`serde_json`, `i128_blob`: the safe crate's optional dependencies, D34).

The safe crate's dependencies are these and nothing else:
on Windows `jiff-tzdb` (the time zones' files), `nix` and `file-guard` by the
feature `byte_range_locks`, the two `fallible-*` iterator
crates, and the optional conversions; gate `crate` checks the manifest
against that list (`SAFE_DEPS`, core/repo.py) and that no Rust
file of the package has `unsafe` (the root forbids `unsafe_code`).

Values: a `ToSql` assigns itself to an `Assign`, as in rusqlite 0.44. An
`Assign` is one of three targets. A statement's parameter takes the library's
lock only inside the method that binds, so `to_sql` may use the connection; the
result of a function or of a virtual table's column holds the library lent for
the call; a pragma's value is written into its SQL. rusqlite's six
`unsafe` methods of `Assign` are not there.

Virtual tables: rusqlite's `VTab`, `CreateVTab`, `VTabCursor`,
`UpdateVTab`, `TransactionVTab` over Level 1's `sqlite3_module`, safe: a
cursor owns what it reads (it does not borrow its table), tables and
cursors held by their handles; `IndexInfo` the planner's question copied
out before `best_index`, its answer written back after;
`csvtab`, `array` and `series` behind their features. A
`VTabKind::Eponymous` table's `xCreate` is its `xConnect` (one `Arc`).

Automatic extensions (rusqlite's `auto_extension`): Rust functions in
one list for the process, run with each connection opened after they are
registered; registration takes the `AutoExtension` itself, as rusqlite's
`unsafe` one takes a C function.

Control: `file_control`; an interrupt handle that is `Send` and
`Sync` (a flag the connection's progress handler sees: the library stays
the connection's alone).

An instance for each connection: a call of one waits for no other
connection's, and connections of one file exclude each other as those of
processes do, by the locks crt gives instances. Only connections that the
library itself lets share something share an instance (`shared_name`): those of
one memory database, by its name, and those that open a file with a shared
cache. So do all connections of a file where the system has no room for an
instance each (`Library::room_for_more`: `ulimit -v`, `vm.overcommit_memory` 2):
many small ones could do little, and none could grow. An instance has all the
memory there is from the start; but on Windows, where memory counts as used when
it is set aside, that of a file starts small (`Library::try_new_small`), also for
a memory database that is attached to it; and beyond 32 of these the connections
of a file share one. (`Library::count_memory`: for tests,
elsewhere too.)

A shared memory database lives in one instance. Its name belongs to the instance
that uses it first (`memory_uses`), by a connection that opened it or attached it,
until the last of them has closed or detached it; a connection of another
instance is refused, as it would have an empty database of its own.
`ATTACH`'s name is read from the statement with its parameters written in; an
expression there is evaluated by itself first, so a function in it is called
twice.

An instance that one connection uses has no record of the thread that is in a
call of it, which costs time at each call: a `Connection` is not `Sync` and the
guard of the library not `Send`, so if the library is locked, the caller is the
one who holds it. It never waits then; a connection dropped so is closed when
the call ends, any other call panics. Where several use an instance (they share
it, or an automatic extension keeps the connection it was lent) the thread is
recorded (`Instance::several`).

A call that is refused memory: the memory cannot grow during it, so it fails
with SQLITE_NOMEM, and the next call has more. A statement that writes is left
at that: it may have committed before (a write-ahead log's hook runs after the
commit), and what it counted is not put back. A query need not fail:
`Connection::retrying` makes a prepare, or the first step of a statement that
only reads, again with four times as much, up to all, if nothing of the first
time can be seen (`refused_memory`): it has given no row, called no function,
collation or hook of the program's, and counted no row (a function of SQLite's
own can write); a transaction that was open still is; and nobody is told of it,
by a trace or through a handle from `capi`. A text of a UTF-16 database is
converted when the program asks for it; refused memory for that, the library is
asked again with more, and what the statement keeps of the refusal is taken back
(`Library::row_converted`): its next step would end the transaction. For what is
known to need much there is room made before (`Library::make_room`: a bound
value, a blob of a row, a changeset to apply); a session's changeset is asked
for again as a query is. A function cannot have more in its call: a value there
is no room for is an error, never an empty one. A part of a log's index that the
memory has no room for is an I/O error to SQLite (SQLITE_IOERR_SHMMAP); Level 1
says SQLITE_NOMEM.

Waiting for a lock: the library waits itself, in its busy handler, as SQLite
does; an interrupt that comes meanwhile stops the statement once it has its
lock. In a shared instance it never does, because the connection that holds the
lock could not go on. Nor does it for a backup's destination, whose source is
to be free meanwhile, and in the session module. Its busy handler only
records that it would wait then;
`Connection::retrying` waits with the instance free and makes the call
again. The rest of this section is about these. Every call that can meet a lock goes through it: a step, a prepare,
`blob_open`, `serialize`, both sides of a backup, `wal_checkpoint_v2`, a
table's metadata, a changeset's `apply` (the caller's filter is asked once
about a table). A session keeps the first error it is given, so the locks its
calls read under are waited for before the call. Two pragmas need more. `PRAGMA busy_timeout` reads and sets
the timeout inside the library, so it runs with the connection's timeout put
there, and what it sets becomes the connection's; a query of its table
(`pragma_busy_timeout`) does so too, once the databases it reads can be read,
as it may call functions and so must run once. A `PRAGMA wal_checkpoint` that
could not finish says so in its row, not by a result code, so it is run again
until the time is up, and the row is told to the trace once. A virtual table
that has done its `sync` is not asked again as the commit waits. A commit made by a
reset or a close cannot be made again, because the library has rolled back
by then: so a written blob is closed, or moved to another row, in a
transaction that `COMMIT` ends, and
a write that gives rows (`RETURNING`) outside a transaction stays at its row
as SQLite's does, uncommitted, and where its end may have to wait the library
is kept from committing there (`Library::hold_commit`) and a `COMMIT` of our
own, prepared before, is asked for instead. The same holds for any write whose
commit has to wait for a reader (rollback journal): running it again would
run its functions and hooks again and let new readers in. So when another
connection of the instance reads, or the write has waited once, or another
instance of the process has used one of the connection's files, or the caller
has a busy handler of its own, it runs in a
transaction of our own and only its `COMMIT` is asked for again. That leaves
only a reader in another process: for it the library's own busy handler waits
at the commit, the instance held, since whoever reads there needs nothing of
this one (ox-sqlite issue 129).

A statement that has given a row or called something of the caller's
(`Library::begun`) is not started again: it would give the row, or make the
call, twice. If the lock it asks for then belongs to another instance or
process, the library's busy handler waits, the instance held (for 5 seconds at
most when others stand in line for it); if it belongs to a connection of the
same instance, which could not end meanwhile, the statement fails with
"database is locked" at once, where SQLite would wait (issue 164). A busy
handler of the caller's that uses a connection of the same file during such a
wait panics, which counts as "no".

The caller's
authorizer, trace and progress callbacks are told of none of our own
statements. If that commit fails for good, the write is undone as SQLite
undoes one that cannot commit (`Library::undo_write`): the connection's open
queries go on, and its rows are not counted. What this leaves different from
the original:

- a trace's profile event comes before the commit's or rollback's hook;
- a `CREATE TABLE IF NOT EXISTS` or `DROP TABLE IF EXISTS` that another
  connection has just made needless waits for the readers all the same;
- an `OR FAIL` whose commit waits too long says "database is locked", not the
  constraint's text; with a trigger whose `RAISE(FAIL)` makes its message as it
  runs, or has the same one, a constraint that aborts waits for the reader
  first;
- `VACUUM` and the pragmas that take a lock as they run (`journal_mode`,
  `wal_checkpoint`, `user_version`) are run again as they wait, and the
  authorizer is asked again each time. So is a changeset's `apply`, and a
  trace is told again of the statements the library makes for it;
- an `apply` whose commit waits too long leaves no transaction open (SQLite
  leaves one, with nothing in it);
- the progress handler counts the steps of each try of a statement that waits.

The timeout of these calls is counted from the first wait. Where the
library waits itself, in its busy handler, it is the time spent waiting,
without the work between two waits (`Busy::wait_in_call`).

Turns: threads that call connections of a shared instance stand in a line. A
thread that calls without a pause may still take the instance before the
first in line, for one millisecond (`TURN`), then not any more: to hand it
over at each call would cost short calls more than they take (ox-sqlite issue
138). Who waits to write a file that others read has its turn in SQLite, since
its PENDING lock keeps new readers out. A backup
into a file, and in a shared instance `VACUUM` and `BEGIN EXCLUSIVE`, lose that
lock when their call ends to wait: so while they wait they are in a list
(`WRITERS`), a statement that would begin to read their file waits first, and
who has waited its time for them is told "database is locked" (issue 166).
The list is of the process: a backup into a file that readers of other
processes keep open may not have its turn. Pragmas, a prepare, `blob_open`,
`serialize` and a backup's source do not look at it, and a writer whose
`COMMIT` was refused is not in it until it tries again (issue 172).

A connection that is dropped or closed while its thread is in a call of an
instance it shares (by a callback, or with a closure the library lets go of) is
closed when that call ends, and gives no error then (issue 135).

The library copies the text it is given to prepare. So of a long script it is
given the first statement only, where its end is found without doubt
(`statement_end`; issue 131).

An interrupt from a handle is given to the library where the library would
look for one: before a step, a prepare, a blob's opening and a checkpoint,
after the caller's functions and hooks, and every `INTERRUPT_PERIOD` steps in
the progress handler. So SQLite's own rules hold: it stops what runs, and is
dropped when nothing does; a statement that waited and has then done its work
(`COMMIT`), or has just got its lock (`BEGIN IMMEDIATE`), is not stopped. It
never ends a transaction of our own half way. Left different: a query whose
single steps are heavy (a function that makes 500 KB for each row) notices a
cancel later than the original, by up to some tenths of a second.

Not covered: SQL run on
the `&Connection` a callback is given neither waits nor changes the timeout
of the connection that called it.

Measured by rusqlite's own tests compiled against it (gate `rusqlite_api`:
304 of rusqlite 0.44's tests pass and none
fails; the others need `unsafe`, D41, or what is private in rusqlite, as
its `SINK`).

Instances and files (D31): two instances in one process lock a file as two
processes would. POSIX record locks belong to the process, so crt takes
the lock of an open file description (`std`'s, or with the feature
`byte_range_locks` `F_OFD_*`), one description per file and process: an instance's connections share its locks, other instances
are excluded (found by rusqlite's `test_default_busy`). A file open in one
instance can be open in, or attached to, another, in WAL mode too: crt
shares the `-shm` file's map between them (safe.md). The default VFS keeps a
file to the process, from the first read until the last such connection
closes (D40): SQLite's `unix-excl` keeps a WAL index in one instance's
memory, so Level 1 opens its files by the `unix` VFS, within
`Runtime::keeping` (the rule `api.shared`; SQLite then names the VFS of such
a file `unix`). A file opened by `unix` itself, or read-only, has SQLite's
own locks, and only its WAL index is kept to the process; a file open both
ways is kept to it. As in SQLite, a file in WAL mode needs its `-shm` file:
where that cannot be made, in a directory that cannot be written, even a
read fails (SQLITE_READONLY, or SQLITE_CANTOPEN if a log was left there).
What needs two
connections in one instance (a shared cache, `unlock_notify`) is Level 1's
(several connections on one `Library`), but for the main databases of
Level 2's connections: those of one shared memory database, or of one file
opened with a shared cache, share an instance. A memory database is known by the name in its
URI, decoded as the library does, where the name, the flags or the VFS could
make it shared; whether it is, the library says. A shared memory database
that a connection of another instance attaches or opens is refused (above).
Not covered: an `ATTACH` made through `capi()`, and a second `Library` of
Level 1, get an empty database of their own.
