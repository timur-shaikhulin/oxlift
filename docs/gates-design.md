# The gate driver

`./oxlift test` (core/gates.py) runs every gate of oxlift: one registry of jobs, one
scheduler that owns the machine, a build cache by content, suites in named
shards, two tiers, and benchmarks apart. This document is its design; how
to use it is in [development.md](development.md), its use in the ox-sqlite
repository's CI in [ci-gates.md](ci-gates.md).

## Why it is built this way

Almost all of a run's time is building and running translations of
SQLite: a translation is tens of megabytes of Rust whose compilation is
mostly LLVM code generation on few cores, and the suites over it
(sqllogictest's 11.9 million queries, fuzzcheck's 46,391 cases) are long
but split into independent units. So the driver:

- builds each thing once, in a run and across runs (the cache), and shares
  one translation of SQLite between the programs that need it (the shell,
  speedtest1, sqllogictest's driver: `safe_progs_build`);
- starts every job as soon as its cores and memory fit, the longest
  remaining path first, so that the long builds start at second 0 and
  short jobs fill the gaps;
- splits every long suite into shards of about the same time, with names
  that do not depend on the machine;
- never oversubscribes the machine, which removes timing flakes.

A cold `full` run takes about 20 minutes on 8 cores and 20 GB; a rerun
after a change to documents only takes seconds.

## Jobs

The registry is data: `core/gates.py`'s own job (`gates_test`), the C
module's (`lang/c/module.py`: `jobs()`) and each library's
(`libs/LIB/gates.py`: `jobs()`; a library without one gets a crate job,
`LIB_crate`), gathered by `registry()`. Each job has a
name, a command, its cores, its memory, its expected seconds, the tiers it
is in, the jobs it needs, the paths it reads (`inputs`) and, for a build,
the folder its dependants read (`out`, `keep`). A *gate* is the name users
see (`safe_fuzz`, `crate`, ...); a gate with a long build and long tests is
two jobs (`crate_translate` then `crate`, `safe_slt_api_build` then
`safe_slt_api`), so its build takes one core and its tests take several
only when they run. A job that runs several processes itself (`cargo
test`, the external suite) declares k cores, gets `JOBS=k`, and the
scheduler reserves all k.

## The snapshot and the cache

At the start a run copies the translators and their runtime (cir-rust,
ir-rust and crt) into its folder (`snap/`); every job uses the copies
(`OXLIFT_TRANSLATOR`, `OXLIFT_TRANSLATOR_2`, `OXLIFT_RUNTIME`), so the translators can be rebuilt
meanwhile. The scripts, the tests and clang are not copied:
they must not change during a run.

A job's key is the hash of the snapshot, `oxlift`, `core/`, `lang/`,
`toolchain.lock`, the toolchain's versions, the library's `lib.sh`, the
paths it declares and its dependencies' keys. A job whose key passed before is not run again: its
result is taken again, marked `[cached: RUN]`, and a build's output is
restored from `build/gates/cache` (`KEEP_ENTRIES` keys per job). Old runs
keep their logs and results; only the last 3 that ran something keep their
builds. `--no-cache` runs everything and stores the results anew.

## Suites in shards

A suite lists its units with stable ids (a sqllogictest file and
optimizer setting, a fuzzcheck slice, a C test) and runs any subset of
them. Its number of shards is fixed in the registry; the units are packed
by a fixed rule: by time descending then by id, each into the currently
lightest shard. The times are `libs/sqlite/tests/timings.json`, written by
`./oxlift test timings [STAMP]` from a run's results (a unit not in it counts at
the suite's seconds per byte). Same units and same timings give the same
shards on every machine. A shard's name is `suite:k/N` (`safe_slt:3/10`);
`./oxlift test safe_slt:3/10` reruns exactly it, and a failure names the shard
and the unit. Where a tool has its own stable slicing (fuzzcheck
`--slice k N`), the unit is that slice.

## Tiers

Two tiers (D54), filters over one registry:

| Tier | Purpose | Content |
| --- | --- | --- |
| `smoke` | work in progress, about 3 minutes | lit, crt, the C tests, the driver's own tests; the programs and the crates translated and checked by the compiler's front end (no code generation); the friendliness report; the second library's crate |
| `full` | finishes an item | every gate |

## The scheduler

One process owns the machine; jobs do not pick their own parallelism.

- **Resources.** Cores and memory (a budget in GB). A job starts when
  both fit; nothing is oversubscribed. `core/rustc_mem.py`, cargo's
  `RUSTC_WRAPPER`, is a second guard for builds started outside the
  driver.
- **Order.** Ready jobs by longest remaining path, then size, then name.
  A large job holds the cores it waits for while short ones backfill.
- **One run per machine**: a lock file.
- **Process control.** Every job runs in its own process group with a
  timeout from its expected time; on timeout, Ctrl-C or `./oxlift test stop`
  the whole group is killed.
- **Results as data.** One JSON file per job (status, seconds, cores);
  the summary and the timings are derived from them, in a fixed order.
  `--resume STAMP` reruns what did not pass.
- **No silent retries.** A test known to be timing-sensitive retries once,
  with the reason in its script, and the retry is reported.

## Benchmarks

`./oxlift bench` is not a tier and never a shard (D53). It takes the
gates' lock, takes the programs from the cache (`safe_progs_build`; built
when not there), waits up to `--wait` seconds for at most `--max-busy`
cores of other work and refuses after, then runs speedtest1 pinned
(`taskset`), the C build at `-O2` and the translation in turns, and
reports the median of `--runs` with the spread and the load measured
during the runs. The speed gate itself (`safe_speed`) only checks that
speedtest1's results equal C's. Output in `build/benches/STAMP`;
[bench.md](bench.md) has the method and the results.

## In CI

The ox-sqlite repository runs the same driver without the translator:
`--record DIR` stores every translator call of a run (`core/tstore.py`),
`--replay DIR` takes the translations from there (the gates that test the
translator itself, `lit`, `det` and `examples`, are not replayed, and a replay runs
the one library its tree holds). `./oxlift test --groups`
lists fixed groups of jobs of about equal time, `--group G` runs one; CI
runs a group per runner ([ci-gates.md](ci-gates.md)).

## Self-test

`core/gates_test.py` (gate `gates_test`, in both tiers) tests the
packing, the keys, the groups and the registry's consistency.
