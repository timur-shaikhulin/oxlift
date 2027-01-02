# How the translation works

`./oxlift c` compiles every unit of a C program with clang's optimizations
to LLVM IR and runs `ir-rust` once over all of them: the whole program
becomes one crate of safe Rust, its functions the optimized program's
(D66). For a library the units are
also compiled to ClangIR, and `cir-rust`, which knows C's types, writes
the API over those functions ("A library", below). The crate is
`#![forbid(unsafe_code)]` and depends on the runtime `crt`
(`lang/c/crt`), whose library part has no `unsafe` either: the operating
system comes through `std`. Only crt's module `host`,
which the test programs alone use (the terminal, resource limits, ...),
calls C with `unsafe`; a library crate such as `ox-sqlite` holds crt
without `host` (as `src/crt/`) and forbids `unsafe_code` at its root.
Gate `crate` checks that no Rust file of the package has the
keyword and that its dependencies are the allowed list
(`core/repo.py`, `SAFE_DEPS`).

The output is deterministic and behaves as the C build. The C program's
memory is its instance's own (below): nothing the program does reaches
outside it. What has no safe Rust stops the translation instead: a call
to `setjmp`, inline assembly other than `rdtsc`, vector types, `long
double` values (clang is told to make no vectors, `IRFLAGS` in
lang/c/env.sh; the few it makes of small structs are taken apart by
LLVM's scalarizer).

`ir-rust` looks at everything the IR carries before it writes a line:
attributes of functions, parameters and calls, calling conventions,
types, linkage, sections, variables of threads, functions that run
before `main`. Each is written as it means, or is on a short list of
what changes nothing, with the reason (`refuse`, `harmless` in
ir-rust.cpp); anything else is an error with its name. Two different
things under one name are kept apart or are an error too. The gate
`refusals` (`lang/c/refusals.py`) plants one of each kind.

## Memory (lang/c/crt)

* **One linear memory** (D65). An
  instance's C objects are all in one `Vec<u8>`: the globals at the
  addresses the translation gives them (`g::NAME`, from 0x10000), then
  the stack of locals (256 KiB; a program that needs more goes on in a
  second part of 8 MiB, a block of the heap), then the heap, which grows
  the memory (at most 4 GiB). A pointer, `Ptr(u64)`, is an address in it in its low 32
  bits; an access takes the bytes at that address after one compare:
  the address is not below the memory's first (4096: null and offsets
  from it) and the bytes end inside the memory. The memory ends at least
  64 KiB below 4 GiB, so an index made from a null pointer is past it
  whatever offset is added. Pointer arithmetic, differences and
  comparisons are C's.
* **What is caught, and what is not.** A deterministic stop (a panic): a
  null pointer used; an access outside the memory; a function pointer or
  an object's pointer used as data (their low 32 bits are zero); `free`,
  `realloc` or the API given what is not a live block's start (a pointer
  freed already, a pointer into a block, a stale pointer whose address
  another block has now, a block whose header the program overwrote);
  the stack or the memory exhausted. After one the instance is not used again:
  its files are closed and its calls fail ([api.md](api.md)). Not caught: an access to another
  object inside the memory (past an object's end, after `free`, a dead
  local). It does there what it does in C; it cannot leave the instance.
* **The heap.** A block has a 16-byte header before its bytes (its
  length, its serial number, its kind, whether it is live) and a size
  class (16 bytes apart up to 1,024, then eight for each doubling); a
  freed block is the next block of its class, its bytes zeroed (and when
  the memory is full, chunks whose blocks are all freed serve any size). A heap
  pointer carries its block's serial number in its high 32 bits, which
  an access ignores and `free`, `realloc` and the API's liveness test
  compare with the header: a stale pointer is known from the block now
  at its address. SQLite is translated without lookaside
  (`SQLITE_OMIT_LOOKASIDE`, libs/sqlite/options), so each of its objects
  is a block of its own.
* **The memory is a slice every function is handed.**
  A translated function is `fn f(mem: &mut [u8], rt: &mut Runtime, ...)`:
  the bytes, and the program's state beside them (a function that uses
  no state, in itself or in what it calls, takes only the bytes). So the memory's address and
  length are values of the function, kept in registers, and a compare
  once made for an address holds after stores and calls. crt's byte
  operations are methods of the slice (the trait `crt::Memory`:
  `mem.view::<R>(p)`, `mem.ld(p)`, `mem.st(p, v)`, `mem.memcpy`); what
  needs the state too takes both (`rt.alloca(mem, n)`,
  `crt::c::malloc(mem, rt, n)`). A slice cannot grow while it is lent: a
  program's memory is made once (2 GiB of zero pages, used as touched);
  a library instance's is made once too, all the 4 GiB an address can name
  (on Windows, which sets memory aside when it is asked for, the first one
  starts at 512 MiB and further ones at less, 64 MiB at least; not at more
  than an eighth of what the system has left, if that is more). One of many,
  as an instance is for a connection to a file (`Library::try_new_small`), has
  all of it too, as untouched memory costs addresses only: 1,000 are 4 TiB of
  128. On Windows it starts with a part of 256 MiB by how many there are, 32 MiB
  at least. The same on Linux where the program's allocator writes the zeros of a new
  block itself (`filled`: the crate mimalloc with its feature `v3` does), which
  would make all of it real memory: 128 MiB, and 32 MiB at least for one of
  many. There the addresses of all 4 GiB are set aside, unwritten (`set_aside`), so
  it grows where it is, to two and a half times what is in use, and is made
  smaller when little of it is. An allocator that writes a block when it is
  freed (`wipes`: zeroizing-alloc does) would write all those addresses: there
  it starts as small, grows by doubling, and what the system has to give is not
  found out by reserving it. Where there is no room for many, for a limit on the process or
  because the system promises no more than it has (`Core::room_for_more`), Level 2
  gives the connections of one file one instance. The owner of a memory
  doubles it between calls when more than half is in use or a block was
  refused (`Core::grown`), or makes room for a large block it is about to ask
  for (`Core::make_room`). So one call can use at least as much again as is
  in use, and one that ran out of memory has more when it is tried again:
  Level 2 does that itself for what only reads
  (`Core::more_memory`; [api.md](api.md)). Where the process has a limit
  (`ulimit -v`, `ulimit -d`), the first instance takes about half of what
  is left and later ones a share of the rest, down to 2.3 MiB, so one call
  can use a part of the limit, not all of it. When there is not even that,
  Level 2 gives `SQLITE_NOMEM` and Level 1's `Library::new` panics. Safe
  Rust has no zero pages that can be refused, so crt asks for the memory,
  gives it back, and takes it: if another thread takes the room in between,
  the process aborts, as at any allocation. Linux refuses a `fork` to a process
  with a mapping larger than the machine's memory, and makes one mapping of those
  that lie side by side: so there is a hole after each memory (`apart`). Where
  the system promises no more than it has, memory set aside counts as promised,
  and a process with several instances may be refused one all the same.
* **The memory of an ended instance serves the next.** A new memory is made of
  zero pages the system gives at the first touch of each, which was most of the
  time an instance took to make. So when a library instance ends, its memory is
  kept for the next one: one at most, only when no more than 4 MiB of it was
  used (that is what stays resident), none of an instance that stopped with a
  panic, and none where the process has a limit. **Nothing of the last instance
  is in the next**: what it used is made zero when it ends, and past that the
  memory is not trusted, since an error of the C program can write anywhere
  in it: the next instance zeroes what it takes there.
* **What a large statement needed goes back to the system** (ox-sqlite issue
  109). A slice cannot give up a part of itself. So once the heap uses less
  than half of the pages it has had, and more than 4 MiB of them are too many,
  what is in use is copied to a new memory, at the same addresses, and the old
  one is dropped (`Core::give_up`). That is between calls, as when it grows:
  memory freed by the last call stays until the next one. It takes a few
  hundredths of the time at most, so after several large statements it may be a
  call some seconds later, and a program that needs as much again and again
  keeps it. Where the process has a limit that two memories do not fit, they
  stay as they are.
* **`Runtime`** is the program's state: `Core` (where the stack and the heap
  are in the memory, FILEs, mmaps, the C library's state),
  which it derefs to, and the program's callbacks (`hooks`: qsort's
  comparison, atexit, threads). A local in memory is the stack's top
  moved up, zeroed, and given back when its function returns
  (`rt.framed`). All of a function's are zeroed when it starts; one whose
  address is taken gets that address (`rt.local`) where its scope begins,
  if that is at one place that all its uses come after; function pointers are `Ptr::func(f::NAME)`, called
  through a dispatch for each signature; varargs use x86-64's `va_list`
  layout.
* **The C library** (`crt::c`, `crt::posix`): stdio with glibc's buffering,
  strings, printf/scanf, time, files, locks, private mmaps (a copy of the
  file's bytes; no memory is shared with another process, so atomic and
  volatile accesses are plain checked ones, D50: `MAP_SHARED` is refused with
  `ENODEV`, but for SQLite's WAL index, mapped to be written: a file whose
  first lock is the one on its byte 128 and that was opened after a `fstat`
  of a file which the instance has locked, its database, as SQLite does it.
  Its name says nothing, and it is not written before it is mapped. Each
  instance has a copy, brought up to date at the start of each call and when it
  takes or gives back a lock; what the instance changed is given to the others before
  its next call by which they can see that it went on, a lock of any file, a
  write or a close, whatever locks it has, since SQLite changes an index
  without a lock on it in `locking_mode=EXCLUSIVE`. The start of each call, because
  SQLite reads the two copies of the index's header with a memory barrier
  between, and takes the writer's lock where they differ: with an old copy
  they would after each commit of another instance, and a writer would find
  its lock taken by a reader. And a program that has turned mutexes off
  (`SQLITE_CONFIG_SINGLETHREAD`) does not show when it looks at the index
  again: a single long call of it (`sqlite3_exec` of several statements) does
  not see what another instance commits meanwhile. The process keeps the
  file locked from others; its header in the file becomes zeros, and
  the file the index when the last instance lets go of it and the file stays),
  qsort (through
  the program's dispatch), what SQLite's shell and fuzzcheck call. File
  locks are an instance's own, as a process's (the lock of an open file
  description, one per file and process, and a table
  of which instance has what): two instances in one process exclude each
  other (D31). A file whose descriptor was opened within `Runtime::keeping`
  is the process's alone from when an instance has it, that is, when it gives
  a lock back (SQLite's PENDING) and has another one, until the last such
  descriptor closes; an attempt that is refused leaves no lock behind. An
  index is found by its database's file, as in SQLite, not by its own, and
  is kept open with it, so an inode is not another file's by then. While
  instances use a file as one thing, a database or the index of one, it is
  refused as another (`EAGAIN`; SQLite says SQLITE_BUSY, or for an index
  SQLITE_IOERR_LOCK): so when a database was moved without its `-shm` file,
  a new one under its name waits until the connections to the old one are
  closed, and these read on but write no more (SQLITE_BUSY), where C goes on
  with one index for both. An index is of one log too, the file by the
  database's name and `-wal` as it is opened: where another log of a
  database would be opened, the database has a second name (a hard link), or
  was renamed, or its log removed, while it is open, and the second log is
  refused (SQLITE_CANTOPEN) until the first is closed (the owner's decision,
  2026-12-23: C goes on, and reads one log's frames as the other's, which can
  damage the file). A log that is left with content when the last connection
  closes (a read-only one was the last, or somebody else read at that moment)
  counts until it is gone or empty: a connection by the first name copies it
  into the database. The process knows of it only if it had the log open. On
  Windows with `byte_range_locks` a shared lock is exchanged for an exclusive
  one with SQLite's PENDING byte locked, since the system has no such exchange.
* **A child made by `fork` is another process** to the files its parent has
  open (ox-sqlite issue 111), though it has a copy of what crt knows of them,
  and the parent's open files, by which a lock would count as the parent's. So
  what the child opens is opened and locked anew, by a table of its own, and
  has another device number to the translated library, which then does not take
  it for a file it has open. SQLite forbids the child any use of a connection
  the parent opened. As long as the parent runs, no lock is asked for or given
  back by such a copy: a write by it is refused (SQLITE_BUSY), and so is
  reading, unless the parent kept its lock to read when it forked (as the
  default VFS does). When the parent has ended, which only Linux's /proc tells
  for certain, two things are possible (elsewhere neither is):
  * The child opens the database anew: the locks it has by the copies are given
    back, as SQLite's end with their process (issue 163). The copy is refused
    from then on. So a daemon opens its databases after the `fork`.
  * The child writes by the copy, or closes it: it takes the database over
    first, with a lock of its own, if nobody else has it. What it knows of the
    log is as old as the `fork`, so if the log has changed since, SQLite makes
    the index again (issue 211).

  A process that is not the child's cannot take the locks a dead process has
  left in one: it is refused until that child has ended or opened the database.
  In WAL mode a child that goes on with a connection which its parent has closed
  may read an old state; what it writes is refused.
* **The operating system** (D47; 2026-12-20): through
  `std`, with no `unsafe`, and on Windows `jiff-tzdb` (the zones' files), which
  has none either; the name of the system's time zone is asked for once, by
  starting `tzutil /g`. What `std` has no function for is found out in another way: the
  user is who owns a pipe just made, and whether a file may be written is
  tried. crt's tests compare that with the system's own calls. `crt::linux_abi` maps Linux x86-64 guest ABI
  constants and errnos onto every supported host (`x86_64-unknown-linux-gnu`,
  `aarch64-unknown-linux-gnu`, the same two with musl, `aarch64-apple-darwin`,
  `x86_64-pc-windows-msvc`, and `aarch64-pc-windows-msvc`), rejecting
  `O_TMPFILE` off Linux with `EOPNOTSUPP`. On Unix a file is locked by `File::try_lock*`
  (`flock(2)`, on the instance's own descriptor, so a database takes as many as
  in C), the whole of it, with a table of which instance has which range (on
  Linux exclusively from the start by who can write a database: a shared lock is
  lost there where it cannot be made exclusive). On
  Linux SQLite in C does not see such a lock, nor this one C's. So `/proc/locks`
  is asked for C's; and while a database is used, the name of its journal is a
  folder, which C takes for a journal left by a crash and cannot read, in every
  journal mode, nor remove (`posix::foreign`). First the folder is there, then
  `/proc/locks` is asked for any lock; C locks first, then looks for the journal: one of the
  two sees the other. (The system gives that list in pieces, and it may change
  between two: it is read until it is the same twice, or eight times, and cut at
  other places each time, so that the same change does not hide the same lock twice.) The library's own journal is a file in the folder, and its
  name says which file's it is (its number and when it was made, the folder's,
  and the database's count of changes), so a database, its copy and the backup
  that takes its place are told apart after a crash. A file with the same number
  whose count is lower than the journal's is an older state: the database was
  copied over, or the system does not say when files were made (musl never does)
  and a new one has the number of the one removed. That is an error, and nothing
  is changed (`Name::is_later`); so it is if `synchronous` was off and the power
  went, where the journal may be the file's own. Not told is a journal made for a
  file without pages: a connection whose first commit had failed counts on from
  that, so no count is impossible. Every process that relies on
  the folder has a shared `flock` on it, and the last removes it; who begins to
  write sees that it is still there. The instances of a process rely on it
  together, by one lock. If it was gone in WAL mode, it is made again, and the
  log is compared with the index they share; if another program has added to it,
  none of them writes by that index any more, one that comes later neither,
  until all have closed the file. (A database without pages does not keep C
  out in the journal modes `MEMORY` and `OFF`. So each lock to write looks for
  C's locks then, and after that whether there are pages: who had read that
  there are none is refused, SQLITE_BUSY, until its transaction has ended. The
  same is looked at each time its journal has been synced, which takes
  milliseconds after the last lock: that sync fails then, before SQLite writes the
  database, and the journal, by which the pages would be rolled back to none, is
  emptied. The journal's folder is synced before that look, not when SQLite asks
  for it, since SQLite does not ask whether that failed. What is left is C coming
  between that look and the first page written, a kill between C's commit and the
  look, which leaves a journal that says there were no pages, and
  `locking_mode=EXCLUSIVE`, where a transaction after one that was rolled back
  asks for no lock.) A journal that C
  left is taken into such a folder in one step, by a link that is renamed over
  the journal (`app.db-journal` leads to the folder `app.db-ox-jrn0` then); what
  has `-ox-` in its name so and nothing leads to was left by a crash in that step,
  and nobody needs it. While that is done the journal has no permissions at
  all: C takes a journal it cannot open for one to be rolled back, and gives up
  before it reads the database or touches the journal ("unable to open database
  file"). So from the last look at the locks and at the journal to the rename
  nobody can roll it back, nor make another one in its place, which the rename
  would destroy. If the exchange is undone, since a program was seen, the
  journal is renamed over the link, so it is there at every moment. A process
  that is killed in between leaves a journal without permissions. The next one of
  this library's that may write the database gives them back, if it is the same
  user's: only a file's owner, and root, can. Until then all are refused: another
  user's process "unable to open database file", one that only reads "database is
  locked". If the system refuses to undo the exchange, the journal stays in the
  folder, and the link to that at its name.
  That holds for all but programs of root's, which open any file, and
  journals of another user's, whose permissions only that user can change. What
  is left there are the two system calls from the last look to the rename: the
  journal of a program that comes in between, rolls back, and begins a
  transaction is gone, and if it is killed before it commits, what it had
  written of that transaction stays in the database, which may be damaged. The
  same is so on a file system without permissions, as FAT. A program that has come and gone is known
  by the time at which the database was written, where the file system's clock is
  as fine as it seems (parts of a second, else two seconds). Where the system
  cannot be asked for locks, as no descriptor is left, nobody goes on, and it is
  an error at once (SQLITE_IOERR_LOCK), not a lock to wait for. Not seen, so not to be shared without the feature, is a program in
  another container, or on the host of one: /proc/locks has only the processes of
  one's own namespace of numbers, and a database file mounted alone has another
  folder beside it. Nothing tells such a database from one that a container keeps
  to itself, so it is not refused. With the feature `byte_range_locks` the lock
  is `nix`'s `F_OFD_*` there, for the range, and a folder that was left makes way.
  On Windows `std`'s lock is
  `LockFileEx`, of the whole file too, and keeps every other handle from its
  bytes, the process's own ones too. So a process has one handle for a file
  (`posix::Open`), whichever instances use it; that two handles are one file's
  is told by a time of access set through one and seen through the other. Windows
  exchanges no shared lock for an exclusive one, so who can write a file has it
  exclusively from the start, and is refused while one that came first and only
  reads has a lock, but in WAL mode, where the index keeps others from writing
  (`State::alone`). With `byte_range_locks`
  the locks are `file-guard`'s, of ranges. Windows has besides a virtual-POSIX
  `/C:/...` path codec, synthetic `WinFd::Dir`/`Urandom`, and rename-aside
  open-file `unlink`. `stat` is glibc's struct layout; local time is
  `crt::zone`'s, a reader of zone files and of TZ's rules that does what glibc
  does, also where a file or a rule has a flaw.
  What only the safe programs call (the terminal, the user, resource limits,
  `strftime`, `chdir`, ...) is crt's module `host`, behind its feature `host`,
  with `unsafe`; the safe crate is made without it.

## The functions: the optimized program (ir-rust)

`ir-rust` (LLVM branch, `clang/tools/ir-rust`; its header says how each
thing is written) reads the program as LLVM IR after `clang -O2`:

- A function is `fn f(mem: &mut [u8], rt: &mut Runtime, ...)`: the
  instance's memory as a slice, its state beside it. One that needs no
  state takes only `mem`: it has no frame, calls nothing of the C
  library and nothing through a pointer, is called only by its name,
  and so is everything it calls (in SQLite 113 of 2,341 functions;
  `ir-rust` stops if such a function's lines name `rt`). An SSA value is a `let`; one
  that only computes and is used once is written inside its use, if the
  variables it reads still hold there what they held. Integers
  are unsigned of the next width Rust has; signed operations cast. A
  conversion from floating point to an integer gives what the machine's
  gives where the value does not fit (crt's `ops`).
- Names are C's: clang is asked to keep them (`-g`,
  `-fno-discard-value-names`: lang/c/env.sh, `IRFLAGS`; they change
  nothing in the optimized program). A parameter and a local variable
  have their C names, a temporary the compiler's (`add`, `call`); a
  loop's variable is one Rust variable, assigned where C assigns it (a
  phi and the values that flow into it share a variable where they are
  never alive at once); a block that only returns is written at each
  branch to it.
- An access to a record's field is written by C's name of it. Where the
  program has several structs of one name, the field is the one of the
  struct with the access's layout; a second place for one name is
  `field_2`, and a field that cannot be named is its offset.
- A struct that C passes by value in memory (`byval` in the IR) is copied by the
  function that gets it, into its own frame, before anything else.
- Control flow is structured from the dominator tree (labelled blocks and
  loops, `break` and `continue`), so rustc sees the control flow graph
  clang made. One shape is written as the C has it: clang turns
  `while (c) body` into a test before the loop and the same test at its
  end, and where the two are one test `ir-rust` writes `while c`
  (`findWhiles`: when it is the same program). Not in a function of more
  than 1,000 blocks, where any change of shape moves rustc's register
  allocation: SQLite's interpreter, where one cold loop written that way
  cost 2 G of speedtest1's 60 G instructions.
- A pointer is crt's `Ptr`; `p + n` is C's arithmetic on bytes. A load or
  a store is `mem.read(p, c)`, `mem.write(p, c, v)`: a pointer and a
  constant offset, a record's field by its C name
  (`mem.read(pCur, BtCursor::pPage)`). What is checked is that the 4096
  bytes at the pointer are inside the memory (crt keeps more than that
  free around its objects), so the accesses through one pointer share a
  check. A function's locals that live in memory are one frame of crt's
  stack (`fp`; `mod frame` names their places).
- A global is at its address in the memory (`g::NAME`); a function whose
  address is taken has an index (`f::NAME`); a call through a pointer is
  `call::SIGNATURE`, one look in a table. A C library function is crt's
  (`crt::c::NAME`).

The engine's Rust is the optimized program's shape (C's small functions
inlined, its statements where the optimizer put them), not the
source's, with C's names on it. [examples/](../examples/README.md) has
small programs beside their Rust and a guide to reading it; the gate
`examples` keeps them what the translator gives.

## A library: the typed side (cir-rust)

`ir-rust` knows no C types. For a library, `cir-rust` (LLVM branch,
`clang/lib/CIR/Rust`) reads the ClangIR of the same units and writes what
needs them: each function of the API as a call of `ir-rust`'s with its
values converted (`Cv`), the dispatch of each C function-pointer type the
API calls through (`call_N`, a call of `ir-rust`'s for the signature),
`obj::SIGNATURE`, which calls a Rust closure the library holds by its own
type (the API's callbacks), the views of the records the API reaches
(C's bytes by C's field names, D29), and the API layers themselves
("A library's API", below). Of a function's body it reads two things:
which function-pointer types the function calls through (the API offers
a callback of a type the library calls), and what it does with its
pointer parameters (the API's pointer facts). It writes no body and has
no code for one.

## No `unsafe`, in the crates or under them

This is a commitment to the crates' users: with the default features, no
`unsafe` in the crates **and none in any crate they depend on**. It is kept for
the crates' own source, which forbids it, and for all they depend on, on Linux,
macOS and Windows.

Where it stands is a list, not a promise:
[libs/sqlite/unsafe.txt](../libs/sqlite/unsafe.txt) names every crate of the
tree, for each target the crates build for, with its version and how many
times `unsafe` is in it. The gate `no_unsafe` (`core/no_unsafe.sh`) holds it.
Each rule is tried on a fault planted for it each time the gate runs:

- It counts **after macro expansion**. `#![forbid(unsafe_code)]` does not see
  `unsafe` that another crate's macro puts into a crate, and says nothing of
  dependencies. Counted too: foreign blocks, `#[no_mangle]` and its like, and
  assembly beside the functions; what runs while a crate is built; a crate that
  links a native library; and the file by which a process can write its own
  memory in safe Rust (`/proc/self/mem`).
- It looks at **the debug build and the release build**: code can be in one of
  them only.
- What it finds must be the list **to the letter**. A crate that is not in it,
  another version, another count and a line that is out of date all fail.
- **The list only gets shorter.** A pull request with more `unsafe` in any
  package than before cannot be merged. There is no switch for an exception.
- The library's own crates are also checked with every feature, on every target.

What it does not say:

- Rust's standard library has `unsafe` inside, and the crates stand on it and on
  the compiler. Safe Rust can still panic, and a thread whose stack is full
  ends the process.
- The optional features (`byte_range_locks`, `chrono`, `time`, `uuid`, ...) bring
  crates with `unsafe`. They are off unless a program asks for them.
- A program's own `Cargo.lock` may hold other versions than the list. To look at
  them: `core/no_unsafe.sh check CRATES --newest`. The library's repository does
  so every night with the newest versions, and asks the RustSec database for
  known problems (`core/advisories.sh`; [library-repo.md](library-repo.md)).
- A count is no judgement: it says where `unsafe` is, not that it is wrong.

## Speed

speedtest1 runs at about 1.6 times C at `-O2` (2026-12-31: 1.57x at
`--size 100 --memdb`, with twice C's instructions; an application
1.52x; how it is measured: [bench.md](bench.md)).

Where the time goes (measured 2026-12-20): about 5.4 G checks run on
speedtest1, four instructions each (C makes 7.5 G loads and stores
there); `sqlite3VdbeExec` is 24 G of the 60 G instructions against C's
7.4 G; the other functions are 1.0 to 2.7 times C's.

### Profiling

`perf` needs `sudo sysctl kernel.perf_event_paranoid=2` (until a reboot,
where the system's default is higher). Counts: `perf stat -e instructions:u,cycles:u ...`.
Time per runtime call: build the crate with
`CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`, `perf record -e cycles:u`,
then charge each sampled address (`perf script -F ip,sym,symoff`, the
symbol's address from `nm`) to the runtime function the translated code
called: in `addr2line -i -f`'s inline chain, the frame just inside the
first one in the translated source (`framed` holds a function's body where
it has a frame, so the outermost runtime frame is wrong). Call counts: `perf probe -x BIN` and
`perf stat -e probe_...`; never `perf record` on a probe (every event is
recorded: 57 GB for one run of speedtest1).

## A library's API

A library's API in safe Rust (`--lib --api-header`): Level 1,
`Library`, SQLite's own API (D30): 358 of the header's 366
functions typed and called by a test, 8 not applicable
(gate `api`). Level 2, the crate ox-rusqlite, is rusqlite's shape
(`Connection::open_in_memory()`, `conn.execute(sql, params![..])`,
`stmt.query_map(..)`): a pattern of cir-rust bound to SQLite by rules.
The translated engine is a private module. Design: docs/api.md.
