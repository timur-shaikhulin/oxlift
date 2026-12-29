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
| what the translator refuses, a planted case of each kind | `./oxlift run refusals [WORD]` (lang/c/refusals.py) |
| the examples: each translated, built, compared with its C build and with its committed Rust | `examples/run.sh [NAME ...]`; `--write` after a change of the translator (examples/README.md) |
| lit: the rules, policy, idioms, record views | `./oxlift run lit [path ...]` |
| the translation twice, compared | `./oxlift det` (core/determinism.sh) |
| the C API's coverage, the pointer facts | `./oxlift report api-coverage`, `./oxlift report api-facts` (`--check \| --write`) |
| the friendliness report of the two APIs | `./oxlift report api-ux [--check \| --write]` |
| SQLite's TCL tests over the public API | `./oxlift run tcl-eval` |
| the gates | `./oxlift test [--tier smoke\|full] [gate ...]` (core/gates.py) |
| the benchmark against C, alone: speedtest1, then the application | `./oxlift bench [--size 100] [--no-app] [--pgo]` |
| a library's repository's generated zones, made / checked | `./oxlift library -o DIR` / `--check DIR` ([library-repo.md](library-repo.md)) |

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
| `smoke` (work in progress) | lit, crt, the C tests, the examples, the refusals, the driver's own tests (`gates_test`), nothing confidential; the programs and the crates translated and checked by the compiler's front end (`safe_check`, `crate_check`); the friendliness report (`api_ux_check`); the second library's crate | about 3 minutes |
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
| `safe_slt` | sqllogictest: 622 files, 5.9 million statements and queries, each with the optimizer on and off, as on the C build |
| `safe_slt_api` | sqllogictest again, through ox-rusqlite's public API |
| `safe_speed` | speedtest1 gives the C build's output (its times: `./oxlift bench`) |
| `crate` | ox-sqlite and ox-rusqlite build with no C and no path dependency (but ox-rusqlite's on ox-sqlite), have no `unsafe` and only their allowed dependencies, refuse other targets, package, and pass their tests, their examples and the example of their documentation on the pinned and the minimum Rust; on the pinned one the crates, their tests and their examples build without a warning (`-Dwarnings`); their documentation builds without a warning, with the library's text (`LIB_DOCS`) as its front page |
| `safe_ext` | the crates with several processes and threads, a killed process, corrupt database files, out-of-memory and I/O faults, fuzzing, and each optional feature alone |
| `rusqlite_api` | rusqlite's tests against ox-rusqlite give the results in `libs/sqlite/tests/crate/sqlite3/rusqlite-api.txt` |
| `api` | the coverage of SQLite's C API and the pointer facts match the committed lists |
| `api_ux` | the friendliness report of the two APIs (D56) and each crate's public API as text match the committed lists |
| `safe` | the C programs in `lang/c/tests` behave as their C builds |
| `refusals` | each kind of thing the translator has no rule for, planted in a small program, stops the translation with an error that names it |
| `examples` | the programs in `examples/` behave as their C builds, their Rust is the committed `NAME.rs`, and the README shows `list.rs` as it is |
| `crt` | `lang/c/crt`'s own tests pass |
| `lit` | the rule files, the rules engine and the record views pass their lit tests |
| `det` | the shell and the crates translated twice are byte-identical |
| `gates_test` | the gate driver's own tests (`core/gates_test.py`), and those of what a release does and of the checks before it (`core/release_test.py`) |
| `no_unsafe` | no `unsafe` in the crates or under them but what `libs/sqlite/unsafe.txt` names, after macro expansion, on every target; first the check tries itself on planted faults (`core/no_unsafe.sh`; [safe.md](safe.md)) |
| `confidential` | nothing in the repository, nor in its commits not pushed yet, carries the marker of the project's private files (`core/confidential.py`, which also runs in CI on every push and pull request) |
| `tinyhash_crate` | the second library's crate, made from its directory of data alone, passes the crate checks and its tests |

### On a pull request

The gates run on Linux x86-64. The crates a pull request makes are also checked
on Windows, macOS and Linux ARM64 (`core/platform_gates.py`: `crate`,
`rusqlite-api`, `safe-ext`; `musl` on Linux), so a change that only one of them refuses is
seen before the merge.

`master` changes by pull request only, for everyone: the ruleset requires
`Gates passed` and `Nothing confidential` (`python3 core/repo.py settings
oxlift` makes it, with squash merges and auto-merge).

`.github/workflows/gates.yml` builds the image `gates` from the pull
request and runs every gate in it, a group a machine
(`images/gates.sh`); the job `Gates passed` is the one to wait for. So a
change can be made and proven without a machine that builds LLVM: a
change of the translator is a change of `lang/c/llvm/oxlift-clang.patch`.
When a gate fails, the run's artifact `gates-GROUP` has the failed gates'
logs and, where a gate compares with committed files (the examples, the
APIs' lists, the rules' registry), `expected.diff`: those files as this
translator makes them, for `git apply` if the change is meant.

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

## The library's repository

The crates live in a repository of their own,
[ox-sqlite](https://github.com/timur-shaikhulin/ox-sqlite), so that their
users never meet the translator. [library-repo.md](library-repo.md) says
how it is laid out and checked. From here it takes:

| In ox-sqlite | Made by |
| --- | --- |
| `crates/`, `platform/` | `./oxlift library -o DIR` (core/library.sh), from `DIR/oxlift.toml` |
| the first lines of every Rust file, each crate's `NOTICE` and `authors` | `core/crate.sh` from the root's `NOTICE` and the library's name and version; `lang/c/translate.py` (`--origin`, `--package-notice`) |
| each crate's description, keywords and homepage, and the documentation of its root (its page on docs.rs) | `libs/sqlite/lib.sh` (`LIB_META`), `libs/sqlite/templates/crate/` |
| `reports/` | `core/reports.py` |
| its workflows' steps | `.github/workflows/library.yml`, `factory.yml`, `release.yml`, `issues.yml`, `retry.yml`, `dependencies.yml` |

Its README, `docs/` and `examples/` are written there by hand; the
crates' limits are its [docs/limitations.md](https://github.com/timur-shaikhulin/ox-sqlite/blob/main/docs/limitations.md). The
translation is refused when it links to a repository of the owner's that
is not public or names a path of the machine that made it (`core/repo.py
check-public`), or carries the marker of the project's private files
(`core/confidential.py`).

A change of the translator reaches ox-sqlite by a new version of oxlift:

1. Raise `VERSION` (library-repo.md, "The images", says which part).
2. Pushed to `master`, that starts the workflow `images`. To try the
   images here first: `images/context.sh`, then `docker build -f
   images/Dockerfile --target oxlift .` (`--target gates` for the other).
3. ox-sqlite's workflow `factory` finds the new images (every night, or
   `gh workflow run factory.yml -R timur-shaikhulin/ox-sqlite`),
   translates, runs the gates and the benchmark, and opens a pull request
   that merges when `CI passed` is green.

`python3 core/repo.py settings` makes that repository's settings on GitHub
what they must be: squash merges, auto-merge, the ruleset that requires
`CI passed`, pull requests by workflows, and the environment `release`
that waits for the owner.

### Updating SQLite

Only releases are translated, never SQLite's trunk.

The factory finds a new release by itself and opens its pull request. It
stops, and opens an issue labelled `factory`, when a gate or a typed check
fails. Then the release needs a change here:

1. Set `[source]` in `libs/sqlite/oxlift.toml` (the version, the address,
   and the SHA3-256 sum [sqlite.org/download.html](https://sqlite.org/download.html)
   lists), the sum of the sources' zip in `libs/sqlite/sources.txt`, and
   the version in `libs/sqlite/sqlite.rules.cpp` once its facts are
   checked against the new header; `./oxlift fetch`.
2. Rebuild the translator (the rules are compiled in), then build both
   crates. A typed check that fails (a fact that changed, a Level 2 role
   whose Level 1 type moved) says what the release changed.
3. Rewrite the measurement lists that change (`--write`), and the numbers of
   cases in `libs/sqlite/templates/crate/`; run every gate.
4. Commit here and in the LLVM branch, then make a new version of oxlift
   as above.

## The LLVM branch

The translator is built from clang's libraries, so it lives in a branch of
LLVM. Its whole source is here, as `lang/c/llvm/oxlift-clang.patch`: one
diff against the LLVM commit `toolchain.lock` names, which `./oxlift setup`
applies. The branch itself is not public:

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
| `core/` | the shared part: settings (`env.sh`), the gate driver, a library's crates (`crate.sh`) and its repository's zones, reports, factory and settings (`library.sh`, `reports.py`, `written.py`, `factory.py`, `repo.py`), the look at the crates before a publication (`publish_check.py`), the checks on the other platforms (`platform_gates.py`), the count of `unsafe` under the crates (`no_unsafe.sh`) and the dependencies' advisories (`advisories.sh`), the check for private files (`confidential.py`), the determinism check, setup, the reports any crate has (`reports/`) |
| `lang/c/` | the C module: its interface (`module.py`, `env.sh`), the driver (`translate.py`), the runtime (`crt/`), the core rules and their lit tests (`rules/`), the C tests (`tests/`, `test.sh`), its toolchain's setup and check (`setup.sh`, `doctor.sh`), the LLVM branch's setup, rebase and patch (`llvm/`) |
| `libs/DEFAULT` | the library the commands use when none is named (`sqlite`) |
| `libs/sqlite/` | SQLite: `lib.sh` (its data), `lib.py` (its repository's facts), `options` (its compile-time options), `sqlite.rules.cpp` and `test/` (its rules and their lit tests), `gates.py` (its gates, CI groups, benchmark), `oxlift.toml` (the input oxlift's own gates translate), `fetch.sh`, `latest.py`, `det.sh`, `header_docs.py`, `suites/` (its suites' scripts), `tests/` (their tests), `templates/` (the documentation of each crate's root; in the ox-sqlite repository each crate's README is that repository's own page) |
| `libs/sqlite/tests/crate` | the crates' tests (`sqlite3`: ox-sqlite's, `rusqlite`: ox-rusqlite's) and the committed lists the gates compare against (in `sqlite3`) |
| `libs/sqlite/tests/progs` | the programs that share one translation of SQLite |
| `libs/sqlite/tests/ext`, `libs/sqlite/tests/slt_api`, `libs/sqlite/tests/tcl_eval` | the external suite, sqllogictest's runner over the API, the TCL tests' bridge |
| `libs/sqlite/tests/shell` | extra SQL scripts for the shell |
| `libs/sqlite/tests/bench` | the application of the benchmark |
| `libs/sqlite/tests/timings.json` | the sqllogictest shards' timings |
| `libs/tinyhash/` | a second, tiny library: `lib.sh`, its C (`src/`) and its crate's test |
| `toolchain.lock` | the pinned toolchain (a library's own pins are in its `lib.sh`) |
