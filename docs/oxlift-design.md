# oxlift: the application's design

One application, `oxlift`, with one command, that turns C libraries into
safe Rust crates (D62, D63). The C translator is a module
of it and a library is a directory of data. This is the design as
built; changes to it are written here.

## The command

`oxlift` at the repository's root, Python's standard library only
(PYTHON_MIN). Each subcommand runs what does the work today (D27: an entry
point over the scripts, not a rewrite); `oxlift --help` lists them, and
`oxlift SUBCOMMAND --help` passes `--help` on.

| Subcommand | What | Runs |
| --- | --- | --- |
| `oxlift c [OPTIONS] SOURCES -- FLAGS` | translate C | `lang/c/translate.py` |
| `oxlift test [--tier smoke\|full] [GATE ...]` | the gates (every option of the driver: `--list`, `--group`, `stop`, `timings`, ...) | `core/gates.py` |
| `oxlift bench [--runs N] [--cpu C] [--size N]` | the library's benchmark against C, alone | `core/gates.py bench` |
| `oxlift crate [--lib L]` | the library's crates made and checked | `core/crate.sh` |
| `oxlift library -o DIR \| --check DIR` | the generated zones of the library's repository, from its `oxlift.toml` | `core/library.sh` |
| `oxlift det [--lib L]` | the translation twice, byte-identical | `core/determinism.sh` |
| `oxlift report NAME [--check\|--write]` | a measured report and its lock (`api-coverage`, `api-facts`, `api-ux`, `rusqlite-api`) | the report's script |
| `oxlift run SUITE [ARGS]` | one of the library's suites by name (`shell`, `fuzzcheck`, `speed`, `slt`, `slt-api`, `ext`, `tcl-eval`, `progs`, `survey`, `app`, `pgo`, `size`), or of the C module's (`c-tests`, `refusals`, `examples`, `lit`) | the suite's script |
| `oxlift update [--lib L]` | a new upstream release (when it exists) | the library's `update` |
| `oxlift setup` / `oxlift doctor` | the machine set up and the libraries' inputs fetched / the machine checked | `core/bootstrap.sh` (the C module's `setup.sh`), `core/fetch.sh` / `core/check_toolchain.sh` (the C module's `doctor.sh`) |
| `oxlift fetch` | the libraries' inputs alone | `core/fetch.sh` (each library's `fetch.sh`) |

`--lib L` (default `sqlite`; `tinyhash` is the other one; `OXLIFT_LIB`) names the
library under `libs/`. An unknown library is refused with the
list of known ones.

## The layout

```
oxlift                the command
toolchain.lock        the shared pins (LLVM, rustc, CMake, bindgen, ...)
core/                 the shared part: names neither the C module nor a library
  env.sh              settings; loads the library's lib.sh and the C module's env.sh
  langs.py            reads the C module (lang/c/module.py)
  gates.py            the gate driver: core's jobs, the C module's, each library's
  gates_test.py, release_test.py, rustc_mem.py
  confidential.py     nothing of the project's private files in a public repository (and its tests)
  crate.sh            a library's crates from its lib.sh
  library.sh, libtoml.py   a library's repository's zones, from its oxlift.toml
  reports.py, written.py, factory.py, repo.py   its reports, hand-written zone's checks, updates, settings
  publish_check.py    its crates as crates.io and docs.rs will take them
  platform_gates.py   the checks on the other platforms
  no_unsafe.sh, no_unsafe.py, advisories.sh   the `unsafe` under the crates, counted; the dependencies' advisories
  determinism.sh      a library's crates translated twice (and its det.sh)
  fetch.sh, bootstrap.sh, check_toolchain.sh
  reports/            the report any library's crate has (api-facts)
lang/c/               the C module
  module.py, env.sh   its interface (below) and its toolchain's settings
  translate.py, classify.py, fingerprint.py
  crt/                the runtime the translations need
  rules/              the core rules' registry, lit tests (with demo libraries) and config
  tests/, test.sh     the translator's C tests
  setup.sh, doctor.sh its toolchain set up / checked
  llvm/               setup.sh, rebase.sh, the LLVM branch's patch
libs/DEFAULT          the library when none is named (sqlite)
libs/lit.cfg.py       the libraries' rule tests, with the C module's lit config
libs/sqlite/          SQLite: data and its own suites
  lib.sh, lib.py      the library's data; its repository's facts and allowed dependencies
  options             the compile-time options (was sqlite.options)
  sqlite.rules.cpp, test/   its rules and their lit tests
  gates.py            its gates, CI groups, sharded suites, benchmark
  oxlift.toml         the input oxlift's own gates translate
  fetch.sh, latest.py, det.sh, header_docs.py
  suites/             its suites' scripts (shell, fuzzcheck, sqllogictest, ...)
  tests/              their tests (shell, crate, ext, slt_api, tcl_eval, progs, bench)
  templates/          the documentation of each crate's root
libs/tinyhash/        a second, tiny library: lib.sh, its C (src/), its test
examples/             small C programs beside their Rust, run.sh, a guide to reading the Rust
docs/                 the documents
```

`build/` (ignored) keeps its place. `rules/` goes: a library's rules are
its data (`libs/L/L.rules.cpp`), the core rules and their tests the C
module's (`lang/c/rules`); clang compiles both in (CMake's
`OXLIFT_RULES_DIR` is the list `libs;lang/c/rules`).

## The C module

`lang/c/module.py` gives the shared part (core/langs.py):

| Name | What |
| --- | --- |
| `NAME` | the word of the command (`c`) |
| `TRANSLATE` | its driver: `oxlift <NAME> ...`, sources to Rust (a program, or `--lib`: crates) |
| `SUITES` | its own suites (`oxlift run c-tests`, `refusals`, `examples`) |
| `LIT` | its lit tests' folders |
| `jobs(J, SMOKE, S, END)` | its own gates (C: `lit`, `crt`, `safe`, `refusals`, `examples`) |
| `PACKAGES` | its system packages |

and `lang/c/env.sh` (sourced by core/env.sh after the library's
lib.sh) the names the shared tools use: `LANG_TRANSLATOR`, `LANG_RUNTIME`,
`LANG_TOOLS` (the builds that decide the results), `LANG_SRC` and
`LANG_BUILD` (the translator's repository and build),
`LANG_RUNTIME_IN_CRATE` and `LANG_RUNTIME_FILES`. `setup.sh` and
`doctor.sh`, if there, set up and check its toolchain. A library names it in `LIB_LANG` (`c`). oxlift translates C only (D63).

## A library

`libs/<lib>/lib.sh` (sourced by core/env.sh, like toolchain.lock) holds
what the shared tools need:

| Variable | SQLite's | What |
| --- | --- | --- |
| `LIB_LANG` | `c` | the translator module |
| `LIB_TITLE` | `SQLite` | its name in prose and commit messages |
| `LIB_VERSION`, `LIB_UPSTREAM_VERSION` | `3550000`, `3.55.0` (read from the header) | the upstream release |
| `LIB_SRC`, `LIB_SOURCES`, `LIB_HEADER` | `$WORK/sqlite/sqlite-amalgamation-...`, `sqlite3.c`, `sqlite3.h` | where `fetch.sh` puts the sources; what is translated; the public API |
| `LIB_FLAGS` | `-w -I...` and the `options` file's | the compiler's flags |
| `LIB_RULES`, `LIB_HEADER_DOCS` | `sqlite`, `header_docs.py` | its rule file's id; the parser of its header's documentation (both optional) |
| `LIB_CRATE`, `LIB_CRATE2` | `ox-sqlite`, `ox-rusqlite` | the crates (`LIB_CRATE2`: Level 2, if any) |
| `LIB_CRATE_VERSION`, `LIB_META`, `LIB_META2` | `0.1.0+sqlite.3.55.0`, ... | the packages' version and manifest lines |
| `LIB_TESTS`, `LIB_EXAMPLES`, `LIB_DOCS` (and `...2`) | `tests/crate/sqlite3`, ... | each crate's tests, examples and the documentation of its root |
| `LIB_LOCKS` | `tests/crate/sqlite3` | the reports' committed lists |
| `LIB_NOTICE`, `lib_notice`, `LIB_NOTICE_CHECK` | `NOTICE-SQLITE`, a function, a phrase of it | the upstream's notice each crate carries (beside the crate's own `NOTICE`, which core/crate.sh writes from `LIB_TITLE`, the upstream's version and the root's `NOTICE`: D68) |
| `LIB_FEATURES2` | `bundled-full,session,...` | Level 2's features checked to build |
| `LIB_REPO_URL` | `https://github.com/timur-shaikhulin/ox-sqlite` | the library's repository |
| `LIB_PACKAGES` | `tcl8.6-dev fossil clang-18 libclang-rt-18-dev` | the system packages its suites need |

Its own pins (SQLite's version and sums, rusqlite's, sqllogictest's) are
there too, not in toolchain.lock.

Beside `lib.sh`, each optional: `lib.py` (its repository's
facts for its templates, the crates' allowed dependencies, its
changelog), `gates.py` (its jobs for the driver's queue, its CI groups,
its sharded suites, its benchmark), `fetch.sh` (its upstream inputs,
checked), `det.sh` (more to translate twice in the determinism check),
`suites/` (its own scripts: they run its upstream tests), `tests/`,
`templates/`, its rule file and its lit tests (`test/`).

A library without Level 2, without suites and without a repository is a
`lib.sh`, its C and its tests: `libs/tinyhash` shows it, and the driver
gives it one job, its crate made and checked (`tinyhash_crate`).

Adding a library: a directory under `libs/` with a `lib.sh`; a rule file
only for the facts its code does not state (then clang is rebuilt: the
rules are compiled in); `./oxlift --lib NAME crate`.

## What is not yet as designed

- The translator still knows SQLite: the rusqlite-shaped pattern
  (`Level2.rs.inc`) and about 50 names in the emitters are in cir-rust,
  not in `libs/sqlite`.
- `oxlift update` is refused: it has no script yet.
- Settings go to the scripts by environment variables (`LIB_CRATE_OUT`,
  `REPO_PUSH`, ...), not by options of the command.
- The suites' scripts keep SQLite's own variable names (`SQLITE_*`),
  which is right for a library's own scripts.
