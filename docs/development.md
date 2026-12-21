# Working on oxlift

This is the guide for changing oxlift: where things are, how to run the
tests, and how the LLVM branch is kept. Everything runs through one
command, `./oxlift` (`./oxlift --help`); the application's design, its
layout, what the C module and a library are, is
[oxlift-design.md](oxlift-design.md). For what the project is, start
with the [README](../README.md). A `D` with a number in a comment or a
document (D65) is the number of one of the project's decisions; the
register of them, and the order of work, are kept by the owner outside
this repository.

## Setup

Ubuntu 24.04 on x86-64.

```sh
./oxlift setup             # system packages, Rust, the C toolchain (LLVM with the translator, bindgen), the inputs
./oxlift fetch             # each library's inputs (SQLite, sqllogictest, rusqlite), checked against its lib.sh
./oxlift doctor            # checks a machine against toolchain.lock and the C module's needs
. core/env.sh              # the settings: the library's lib.sh, its language's env.sh (LLVM_SRC, LLVM_BUILD, CMake)
ninja -C $LLVM_BUILD clang cir-rust ir-rust libclang   # rebuilds the toolchain after a change
```

The LLVM sources default to `$WORK/llvm/llvm-latest` and the build to
`$WORK/llvm/build-latest`; `OXLIFT_LLVM_SRC` and `OXLIFT_LLVM_BUILD`
choose others. `$WORK` is the folder holding this repository
(`OXLIFT_WORK`: another).

## The pieces

```
C sources ──clang -O2──────> LLVM IR ──ir-rust───> the functions ─┐
C sources ──clang -fclangir─> ClangIR + oxlift.* attributes ──cir-rust──> a library's API ┴─> safe Rust ──cargo──> program or crate
```

| Piece | Where | What it does |
| --- | --- | --- |
| CIRGen additions | LLVM branch, `clang/lib/CIR/CodeGen/CIRGenOxlift.cpp`, `Oxlift*.cpp` | record what ClangIR drops (names, typedefs, enum constants, macros) as `oxlift.*` attributes, and classify the library's API pointers |
| Rules engine | LLVM branch, `clang/lib/CIR/Oxlift`, `clang/include/clang/CIR/Oxlift` | compiles in `libs/*/*.rules.cpp` and `lang/c/rules`'s demos: facts a library's source does not state |
| ir-rust | LLVM branch, `clang/tools/ir-rust` | the translator of the functions: the optimized program (LLVM IR after `clang -O2`) to safe Rust over crt (its file's header) |
| cir-rust | LLVM branch, `clang/lib/CIR/Rust`, `clang/tools/cir-rust` | a library's typed side: its API layers over ir-rust's functions (see its README) |
| Driver | `./oxlift c`, `lang/c/translate.py` | compiles each unit to LLVM IR (a library's also to ClangIR), runs ir-rust over all of them at once (and cir-rust for a library), writes and builds the crate |
| Runtime | `lang/c/crt` | checked memory, record views, function objects, the C library in safe Rust |

The whole program is translated in one run, because checked memory needs
to know every global and function: each object whose address the program
uses lives in `crt::Runtime`, a C pointer is a `crt::Ptr`, and a function
pointer is an index dispatched by one function per signature
([safe.md](safe.md)).

## Commands

Each is `./oxlift ...` (the script it runs in brackets); `--lib LIB`
before the subcommand names the library (default `libs/DEFAULT`: sqlite).

| What | Command |
| --- | --- |
| translate a program or library | `./oxlift c -o OUT [--lib] [--c] SOURCES -- FLAGS`, or `-p compile_commands.json`; `--c` also builds the C reference; `--help` (lang/c/translate.py) |
| the library's crates, with their tests | `./oxlift crate` (core/crate.sh) |
| the programs on one translation of SQLite (shell, speedtest1, sqllogictest's driver) | `./oxlift run progs` (libs/sqlite/suites/progs.sh) |
| the shell against the C build | `./oxlift run shell` |
| fuzzcheck (46,391 cases, sharded) | `./oxlift run fuzzcheck` |
| sqllogictest on the translated library | `./oxlift run slt [pattern]` |
| sqllogictest through ox-rusqlite's API | `./oxlift run slt-api` |
| speedtest1's results against the C build | `./oxlift run speed` |
| the external suite: processes, threads, crashes, faults, fuzzing | `./oxlift run ext` |
| rusqlite's tests against ox-rusqlite | `./oxlift report rusqlite-api [--check \| --write]` |
| the translator's C tests | `./oxlift run c-tests` (lang/c/test.sh) |
| the examples: each translated, built, compared with its C build and with its committed Rust | `examples/run.sh [NAME ...]`; `--write` after a change of the translator (examples/README.md) |
| lit: the rules, policy, idioms, record views | `./oxlift run lit [path ...]` |
| the translation twice, compared | `./oxlift det` (core/determinism.sh) |
| the C API's coverage, the pointer facts | `./oxlift report api-coverage`, `./oxlift report api-facts` (`--check \| --write`) |
| the friendliness report of the two APIs | `./oxlift report api-ux [--check \| --write]` |
| SQLite's TCL tests over the public API | `./oxlift run tcl-eval` |
| the gates | `./oxlift test [--tier smoke\|full] [gate ...]` (core/gates.py) |
| the benchmark against C, alone: speedtest1, then the application | `./oxlift bench [--size 100] [--no-app] [--pgo]` |
| the generated repository | `./oxlift publish` (core/repo.sh; below) |

## Gates

`core/gates.py` runs the gates (design and measurements in
[gates-design.md](gates-design.md)). An item is done when the tier `full`
passes. One scheduler owns the machine: every gate is a job that reserves
cores and memory and starts when they fit, the longest remaining path
first, a large job holding the cores it waits for while short ones
backfill. A gate with a long build and long tests is two jobs
(`safe_slt_api_build` then `safe_slt_api`, `crate_translate` then
`crate`), so its build takes one core and its tests take several only
when they run. The shell, speedtest1 and sqllogictest share one
translation of SQLite (`safe_progs_build`: `libs/sqlite/suites/progs.sh`), and
sqllogictest runs in shards with fixed names (`safe_slt:3/10`:
`./oxlift test safe_slt:3/10` runs one), packed by the seconds
each file took (`libs/sqlite/tests/timings.json`; after adding or changing tests,
`./oxlift test timings` rewrites it from the latest run: commit
it). Each job runs in a process group of its own with a timeout; Ctrl-C or
`./oxlift test stop` kills them all. One run at a time per
machine.

| Tier | What | Time (8 cores) |
| --- | --- | --- |
| `smoke` (work in progress) | lit, crt, the C tests, the driver's own tests (`core/gates_test.py`); the programs and the crates translated and checked by the compiler's front end; the friendliness report | about 3 minutes |
| `full` (the default; an item is done) | every gate below | about 20 minutes |

The gates run on a snapshot of the two translators and crt taken at the start, so you
can keep working on the translator while they run (but do not edit
`core/`, `lang/` or `libs/` meanwhile, and do not rebuild clang).
Results are in `build/gates/latest/`: `summary.txt`, and per job its
`.log`, `.result` and `.json` (status, seconds, cores). `--resume STAMP`
reruns what did not pass in that run.

A job whose inputs passed before is not run again: its key is the hash of
what it reads (the snapshot, `oxlift`, `core/`, `lang/`, `toolchain.lock`, the
toolchain, the paths it declares in `core/gates.py`, its dependencies'
keys), and its result is taken again, marked `[cached: RUN]`, with a
build's outputs restored from `build/gates/cache`. A new gate declares the
paths it reads (`inputs`) and, for a build, the folder its dependants read
(`out`, `keep`). `--no-cache` runs everything.

| Gate | Passes when |
| --- | --- |
| `safe_shell` | the SQLite shell's scripts give the C build's output and exit code |
| `safe_fuzz` | fuzzcheck's 46,391 cases give the C build's output |
| `safe_slt` | sqllogictest: 622 files, optimizer on and off, 11,879,758 queries, as on the C build |
| `safe_slt_api` | sqllogictest again, through ox-rusqlite's public API |
| `safe_speed` | speedtest1 gives the C build's output (its times: `./oxlift bench`) |
| `crate` | ox-sqlite and ox-rusqlite build with no C and no path dependency (but ox-rusqlite's on ox-sqlite), have no `unsafe` and only their allowed dependencies, refuse other targets, package, and pass their tests on the pinned and the minimum Rust |
| `safe_ext` | the crates with several processes and threads, a killed process, corrupt database files, out-of-memory and I/O faults, fuzzing, and each optional feature alone |
| `rusqlite_api` | rusqlite's tests against ox-rusqlite give the results in `libs/sqlite/tests/crate/sqlite3/rusqlite-api.txt` |
| `api` | the coverage of SQLite's C API and the pointer facts match the committed lists |
| `api_ux` | the friendliness report of the two APIs (D56) and each crate's public API as text match the committed lists |
| `safe` | the C programs in `lang/c/tests` behave as their C builds |
| `examples` | the programs in `examples/` behave as their C builds, their Rust is the committed `NAME.rs`, and the README shows `list.rs` as it is |
| `crt` | `lang/c/crt`'s own tests pass |
| `lit` | the rule files, the rules engine and the record views pass their lit tests |
| `det` | the shell and the crates translated twice are byte-identical |
| `gates_test` | the gate driver's own tests |
| `tinyhash_crate` | the second library's crate, made from its directory of data alone, passes the crate checks and its tests |

The gates that compare against a committed list fail on any change, good
or bad. When a change is meant, rerun the tool with `--write` and commit
the list with the change. (`--write` also prints the report as Markdown;
with `LIB_REPORT_DOCS=DIR` it is written into DIR's document of that
name, below its "## Summary" line.)

Benchmarks are not gates (D53): `./oxlift bench` takes the
gates' lock, builds or takes from the cache the programs the gates test,
waits for a quiet machine (at most 1 core busy), then runs speedtest1 and
its C build at `-O2` in turns, pinned to one core (`--cpu`, default 2),
`--runs` times each (default 11), and reports the medians, their spread
and the ratio ([bench.md](bench.md)). Results in
`build/benches/latest/`. Run it for an item that may change speed.

Testing uses every core: long jobs are split into shards that run at
once, and large compilations share a memory budget
(`core/rustc_mem.py`, `OXLIFT_MEM_GB`) so that the machine does not run
out of memory.

## Determinism

The same C sources always give byte-identical Rust.

- **A pinned toolchain.** `toolchain.lock` names the LLVM commit, the
  patch, rustc and glibc; a library's `lib.sh` names its own versions and
  sums (SQLite, sqllogictest, rusqlite). `./oxlift setup` builds the
  toolchain; `./oxlift doctor` checks a machine against it.
- **Fixed inputs.** `core/env.sh` sets `SOURCE_DATE_EPOCH`, removes
  absolute paths from `__FILE__` and fixes the target CPU.
- **No guessing.** ir-rust reads LLVM IR through LLVM's own classes and
  stops on an instruction, intrinsic or type it does not write
  (`ir-rust: ... is not handled`). cir-rust parses ClangIR with the
  dialect registered and walks each operation's structure; it never reads
  the text. Every operation and property it understands is listed in
  `clang/lib/CIR/Rust/Props.cpp`; anything else stops it with
  `cir-rust: unsupported: ...` and exit code 3.
- **Stable names.** C names are kept. A clash gets a hash of the symbol;
  generated items have fixed prefixes. Nothing depends on the order in
  which things are found.

Gate `det` translates twice and compares every file. The output also keeps
C's behaviour where Rust's differs: division traps as x86's `idiv` does,
float-to-integer conversions follow `cvtt`, shifts behave as on x86, and
records keep clang's layout as offsets into C's bytes.

## The generated repository

The crates live in a repository of their own,
[ox-sqlite](https://github.com/timur-shaikhulin/ox-sqlite), so that their
users never meet the translator. Nothing in it is written by hand: every
file comes from this repository, and it changes only when SQLite or the
translator changes.

| In ox-sqlite | Made from |
| --- | --- |
| `ox-sqlite/` | `./oxlift crate` (core/crate.sh); its README from `libs/sqlite/templates/crate/ox-sqlite.md`, its tests from `libs/sqlite/tests/crate/sqlite3`; crt inside it as `src/crt/` |
| `ox-rusqlite/` | the same (Level 2, `cir-rust --level2-out`); its README from `libs/sqlite/templates/crate/ox-rusqlite.md`, its tests from `libs/sqlite/tests/crate/rusqlite`; it depends on `../ox-sqlite` by path and exact version |
| `README.md` | `libs/sqlite/templates/repo/README.md` |
| `CHANGELOG.md` | `libs/sqlite/changelog.py`: the new tree compared with the previous one (the clone's) |
| `gates/` | `core/gates_tree.sh` ([ci-gates.md](ci-gates.md)): the full gates without the translator, the recorded translations (`translations/`) and the datasets (`data/`); `gates/run` |
| `.github/workflows/ci.yml` | `libs/sqlite/templates/repo/ci.yml`: Linux x86-64 replay `gates` plus all 5 shipped-crate gates via `gates/core/platform_gates.py` across Linux ARM64, macOS ARM64, and Windows x86-64 (and Linux x86-64 on `mode=platform-gates`), all required by `CI passed` |
| licences, `NOTICE-SQLITE`, `.gitattributes`, `.gitignore` | `core/repo.py` |
| `NOTICE` (the repository's and each crate's), `CITATION.cff`, each crate's `authors`, the first lines of every generated Rust file (`// @generated by oxlift ... from SQLite VERSION`, the SPDX line) | `core/crate.sh` from the root's `NOTICE` and the library's name and version; `lang/c/translate.py` (`--origin`, `--package-notice`); `libs/sqlite/templates/repo/CITATION.cff` (D68) |

The templates' `@NAME@` fields are filled by `core/repo.py fill`:
versions from `toolchain.lock` and the library's `lib.sh`, the commits the tree is made from, and
counts from the committed measurement lists. A README's examples run as
the crate's doctests. The assembly refuses a tree that links to another
repository of the owner's or names a path of the machine that made it
(`check_public`).

`./oxlift publish` (core/repo.sh) builds the two crates, assembles the tree in
`build/repo/tree`, and builds and tests each crate from the tree alone.
To publish a new version, commit everything here and in the LLVM branch
first, then record the translations the gates need and make the pull
request:

```sh
git clone git@github.com:timur-shaikhulin/ox-sqlite.git $WORK/ox-sqlite   # once
./oxlift test --record build/tstore
REPO_GATES=build/tstore REPO_COMMIT=1 REPO_PUSH=1 REPO_WAIT=1 ./oxlift publish
```

It refuses to commit while either repository has uncommitted changes,
because the commit message names the two commits that reproduce the tree.
It commits nothing when the tree is unchanged.

Changes reach ox-sqlite's `main` by pull requests only (D61). `REPO_PUSH=1`
commits the tree on a branch (`regen/sqlite-VERSION-OXLIFT-TIME`) on top
of the remote's `main`, opens a pull request and turns on auto-merge:
GitHub squashes it into `main` as soon as the check `CI passed` (the CI's
last job, which waits for all the others) is green, and deletes the
branch. A failing job leaves the pull request open. `REPO_WAIT=1` waits
for the merge (and fails with a failing job). Nothing is pushed to `main`.

`python3 core/repo.py settings` sets the repository (squash merges
only, auto-merge, branches deleted when merged) and the ruleset "main:
pull requests with green CI" (a pull request for every change, `CI passed`
required, no force push or deletion, nobody bypassing it).
`REPO_NEW=1` makes `$WORK/ox-sqlite` a repository of one commit, for an
empty new remote (D48); a push that is not a fast-forward is refused.

### Updating SQLite

Only releases are translated, never SQLite's trunk.

1. Set `SQLITE_VERSION`, `SQLITE_AMALGAMATION_SHA3` and `SQLITE_SRC_SHA3` in
   `libs/sqlite/lib.sh` (the SHA3-256 sums that
   [sqlite.org/download.html](https://sqlite.org/download.html) lists), and
   the version in `libs/sqlite/sqlite.rules.cpp` once its facts are
   checked against the new header; `./oxlift fetch`.
2. Rebuild the translator (the rules are compiled in), then build both
   crates. A typed check that fails (a fact that changed, a Level 2 role
   whose Level 1 type moved) says what the release changed.
3. Rewrite the measurement lists that change (`--write`), run every gate.
4. Commit here and in the LLVM branch, then make the pull request as
   above; its changelog entry is computed.

There is no script yet that makes these steps one command (`./oxlift update` is refused).

## The LLVM branch

The translator is built from clang's libraries, so it lives in a branch of
LLVM. Its whole source is here, as `lang/c/llvm/oxlift-clang.patch`: one
diff against the LLVM commit `toolchain.lock` names, which `./oxlift setup`
applies. The branch itself is kept in the repository `oxlift-llvm`, which
is not public:

- `main` holds snapshots of upstream LLVM, one commit per version taken
  ("LLVM main at COMMIT"), without upstream's history;
- `oxlift-rust` holds oxlift's commits on top of `main`.

On this machine the sources in `$LLVM_SRC` are a git worktree of that
repository. After a commit on the branch, regenerate the patch kept here
and push:

```sh
git -C $LLVM_SRC diff main HEAD > lang/c/llvm/oxlift-clang.patch
git -C $LLVM_SRC push oxlift oxlift-rust
```

To move to a newer LLVM, `lang/c/llvm/rebase.sh [UPSTREAM_COMMIT]` takes a
snapshot of upstream, rebases the branch onto it and updates
`toolchain.lock` and the patch. If the rebase stops on a conflict, resolve
it, run `git rebase --continue` in `$LLVM_SRC`, then
`lang/c/llvm/rebase.sh --finish`. Rebuild with `lang/c/llvm/setup.sh`, run
every gate, and push (`main`, then `oxlift-rust` with `--force`). Never
rebase while gates are running.

## Repository layout

| Path | What is there |
| --- | --- |
| `oxlift` | the command (docs/oxlift-design.md) |
| `core/` | the shared part: settings (`env.sh`), the gate driver, the translation store, a library's crates (`crate.sh`) and generated repository (`repo.sh`, `repo.py`), the determinism check, setup, the reports any crate has (`reports/`) |
| `lang/c/` | the C module: its interface (`module.py`, `env.sh`), the driver (`translate.py`), the runtime (`crt/`), the core rules and their lit tests (`rules/`), the C tests (`tests/`, `test.sh`), its toolchain's setup and check (`setup.sh`, `doctor.sh`), the LLVM branch's setup, rebase and patch (`llvm/`) |
| `libs/DEFAULT` | the library the commands use when none is named (`sqlite`) |
| `libs/sqlite/` | SQLite: `lib.sh` (its data), `lib.py` (its repository's facts), `options` (its compile-time options), `sqlite.rules.cpp` and `test/` (its rules and their lit tests), `gates.py` (its gates, CI groups, benchmark), `fetch.sh`, `det.sh`, `data.sh`, `prepare.sh`, `header_docs.py`, `changelog.py`, `suites/` (its suites' scripts), `tests/` (their tests), `templates/` (the crates' READMEs, the repository's pages), `compare/` (the comparison of 2026-12) |
| `libs/sqlite/tests/crate` | the crates' tests (`sqlite3`: ox-sqlite's, `rusqlite`: ox-rusqlite's) and the committed lists the gates compare against (in `sqlite3`) |
| `libs/sqlite/tests/progs` | the programs that share one translation of SQLite |
| `libs/sqlite/tests/ext`, `libs/sqlite/tests/slt_api`, `libs/sqlite/tests/tcl_eval` | the external suite, sqllogictest's runner over the API, the TCL tests' bridge |
| `libs/sqlite/tests/shell` | extra SQL scripts for the shell |
| `libs/sqlite/tests/timings.json` | the sqllogictest shards' timings |
| `libs/tinyhash/` | a second, tiny library: `lib.sh`, its C (`src/`) and its crate's test |
| `toolchain.lock` | the pinned toolchain (a library's own pins are in its `lib.sh`) |
