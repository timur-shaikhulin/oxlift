# The gates in the generated repository

The ox-sqlite repository carries its own full gates in `gates/`: anyone
runs them with `gates/run`, without the translator and without this
repository, and its CI runs exactly that before a pull request is merged
(docs/development.md, "The generated repository"). They are this
repository's gates (`./oxlift test`, core/gates.py) as of the commit that made the version:
SQLite's suites (sqllogictest, fuzzcheck, speedtest1, the shell's
scripts), the external suite (processes, threads, crashes, faults,
fuzzing), rusqlite's suite and the crates' checks, on the translated code. Three gates test the translator
itself and stay here (`lit`, `det`, `examples`).

## The translator's work, recorded

The gates translate more than the crates: SQLite's test programs, each with
the SQLite its suite needs (one translation per set of compile options:
the shell, speedtest1 and sqllogictest's driver; fuzzcheck; dbfuzz), and
small C tests. Every call of the
translator goes through lang/c/translate.py, and there through `tstore.memo`
(core/tstore.py): compiling C to LLVM IR and ClangIR, `ir-rust` (the
functions), `cir-rust` (a library's API, `--check-rules`), the pinned clang's reading of a
header and its target, bindgen on a header. With `OXLIFT_TSTORE=DIR`:

- `record`: each call runs; what it wrote (the translator's kinds of file:
  Rust, its JSON reports, a manifest) and its result go to a
  folder of DIR named after what it makes and its key (`progs-3fa2c1e09b1d`:
  `call.json`, then `d0/...`), the key made of its arguments with their
  paths named by place (the repository, the work folder, the gates' run, a
  temporary folder), so that a run elsewhere finds the same keys;
- `replay`: no call runs; its files and result come from DIR, and a call
  DIR does not hold is an error. Compiling to ClangIR is skipped.

Everything else runs as it is: rustc and cargo build the translated code,
the C each gate compares with is built by the machine's clang
(`OXLIFT_CLANG_C`, `OXLIFT_LIBCLANG` in core/env.sh), and every test runs.

`./oxlift test --record DIR` runs every gate (no cache; `det` without the
store) with a store of its own, which starts with `STORE.json`: the
commits of this repository and of the translator it was made from, and
whether either had uncommitted changes. `./oxlift test --replay DIR` runs
every gate of the store's library but `lit`, `det` and `examples` from it.

## gates/

`core/gates_tree.sh STORE OUT` makes it, refusing a store not made at
HEAD or with uncommitted changes in either repository:

| In gates/ | From |
| --- | --- |
| `run` | libs/sqlite/templates/repo/gates-run: the datasets prepared, then `./oxlift test --replay translations` with what it is given (`--group NAME`, gates by name) |
| `README.md` | libs/sqlite/templates/repo/gates-README.md |
| `oxlift`, `core/`, `lang/`, `libs/DEFAULT`, `libs/sqlite/`, `toolchain.lock`, licences | this repository at the commit (not the translator's own: `lang/c/llvm`, `lang/c/rules`, the library's rule file and its lit tests; of `libs/`, SQLite only) |
| `translations/` | the store (text: git keeps a version as its changes) |
| `data/` | libs/sqlite/data.sh: SQLite's release zips, sqllogictest at its check-in (zstd chunks under 45 MB), the .crate file of rusqlite; DATA.md (origin, version, check, licence of each) and SHA256SUMS; libs/sqlite/prepare.sh checks them (and each origin's own sums: sqlite.org's SHA3, Fossil's manifest, the crates.io index's SHA-256) and unpacks them in the work folder |

From outside the repository the gates take only crates.io (the Rust
dependencies, by Cargo.lock), clang, zstd and the usual tools
(`core/ci_setup.sh` on Ubuntu 24.04). The translations are a few hundred MB of
text (git keeps a version as its changes) and the data about 100 MB. The crates' packages leave gates/ out (it is
beside them, not in them).

## The CI

libs/sqlite/templates/repo/ci.yml runs two complementary checks:

- `gates` (`ubuntu-24.04`): one runner (GitHub's public `ubuntu-24.04`: 4
  cores, 16 GB) for each group of `CI_GROUPS` (libs/sqlite/gates.py), which
  `./oxlift test --groups` checks to name every gate once (a group's builds
  run again in each group that needs them): `core/ci_setup.sh`, then
  `gates/run --group NAME`. The group `crate` also checks that the tree's
  crates are the ones the gates built. A failure uploads the logs.
- `platform-crate`, `platform-msrv`, `platform-rusqlite-api`,
  `platform-safe-ext`, and `platform-slt` (2 shards per OS): run
  `gates/core/platform_gates.py` directly against the shipped crates on
  Linux ARM64 (`ubuntu-24.04-arm`), macOS ARM64 (`macos-15`), and Windows
  x86-64 (`windows-2025`), plus Linux x86-64 when dispatched with
  `mode=platform-gates`.

Main's ruleset requires one check, the job `CI passed`, which waits for
every job above and fails if any non-skipped job did (`core/repo.py
settings`): a pull request merges only when all 4 platforms pass, and a job
added later needs no change to the ruleset.

## Publishing a version

```sh
./oxlift test --record build/tstore          # every gate, at the commit
REPO_GATES=build/tstore REPO_COMMIT=1 REPO_PUSH=1 REPO_WAIT=1 ./oxlift publish
```
