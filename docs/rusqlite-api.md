# rusqlite's tests against Level 2

The measure of familiarity (D30):
how many of rusqlite's own tests Level 2 (the crate ox-rusqlite, rusqlite's
shape, over ox-sqlite) passes. Made by `./oxlift report rusqlite-api` (libs/sqlite/suites/rusqlite_api.sh; the work is in
libs/sqlite/suites/rusqlite_api.py) from rusqlite 0.43.0's source and the generated safe
crate. Gate `rusqlite_api` holds it: every test's verdict is committed in
libs/sqlite/tests/crate/sqlite3/rusqlite-api.txt, and the gate fails when the
generated crate gives another; an item that changes a verdict commits the
new lock and this report with `./oxlift report rusqlite-api --write`. The summary
below is the current state.

## How

* **Extracted, not edited.** Every test of rusqlite's source: the unit
  tests (its `#[cfg(test)] mod test` modules), the integration tests
  (tests/*.rs) and the doc tests (the Rust code blocks of its doc comments
  and README.md, made into programs as rustdoc does). The one rewrite:
  `super::` and `crate::` become the public path the item is reached by from
  outside (`use super::*` in src/statement.rs is `use rusqlite::*`); a
  test's module path, so its name, stays rusqlite's.
* **Built twice.** The same test crate against rusqlite itself (with its
  bundled C build: the baseline) and against the safe crate with the
  dependency renamed `rusqlite`. What does not build is taken out one item
  at a time until the rest builds, the first compile error kept as the
  reason. A helper taken out passes its reason to the tests that need it.
  What builds is run.
* **Verdicts.**
  * **pass**: builds and passes against the safe crate.
  * **fail**: builds and passes against rusqlite, not against the safe crate;
    the reason is the first compile error (what Level 2 lacks), or the
    panic.
  * **n/a**: not a measure of Level 2. Either rusqlite itself does not build
    the test from outside (it uses rusqlite's internals, or its item is
    behind a feature these builds leave out), does not run it (ignored), or
    fails it; or the test uses `unsafe` (`handle()`, `ffi`, unsafe traits:
    nothing of that exists in a crate without `unsafe`).
  * A `compile_fail` doc test passes when the safe crate rejects it with an
    error code that rusqlite's rejection has too (a borrow kept too long is
    the same error in both).
* **Features.** rusqlite's `modern-full`, `session`, `preupdate_hook`, its
  default `cache`; the set rusqlite's own gate had (sys mode's, removed with it: D59).

## Summary

rusqlite's 367 tests (291 unit, 5 integration, 71 doc) against Level 2:

| pass | fail | n/a |
| --- | --- | --- |
| 312 | 0 | 55 |

**The measure:** 312 of the 312 applicable tests pass.

## By file

| rusqlite's file | pass | fail | n/a |
| --- | --- | --- | --- |
| README.md | 1 | 0 | 0 |
| src/backup.rs | 5 | 0 | 0 |
| src/bind.rs | 1 | 0 | 0 |
| src/blob/mod.rs | 6 | 0 | 0 |
| src/blob/pos_io.rs | 1 | 0 | 0 |
| src/busy.rs | 1 | 0 | 1 |
| src/cache.rs | 4 | 0 | 4 |
| src/collation.rs | 5 | 0 | 1 |
| src/column.rs | 9 | 0 | 0 |
| src/config.rs | 1 | 0 | 0 |
| src/functions.rs | 13 | 0 | 4 |
| src/hooks/mod.rs | 12 | 0 | 2 |
| src/hooks/preupdate_hook.rs | 4 | 0 | 0 |
| src/lib.rs | 60 | 0 | 12 |
| src/limits.rs | 1 | 0 | 1 |
| src/load_extension_guard.rs | 0 | 0 | 1 |
| src/params.rs | 6 | 0 | 0 |
| src/pragma.rs | 9 | 0 | 4 |
| src/row.rs | 7 | 0 | 2 |
| src/serialize.rs | 5 | 0 | 1 |
| src/session.rs | 9 | 0 | 1 |
| src/statement.rs | 43 | 0 | 1 |
| src/trace.rs | 2 | 0 | 1 |
| src/transaction.rs | 18 | 0 | 0 |
| src/types/chrono.rs | 10 | 0 | 0 |
| src/types/from_sql.rs | 5 | 0 | 0 |
| src/types/jiff.rs | 5 | 0 | 0 |
| src/types/mod.rs | 10 | 0 | 0 |
| src/types/raw_value.rs | 1 | 0 | 0 |
| src/types/serde_json.rs | 3 | 0 | 0 |
| src/types/time.rs | 16 | 0 | 0 |
| src/types/to_sql.rs | 12 | 0 | 2 |
| src/types/url.rs | 1 | 0 | 0 |
| src/types/value.rs | 3 | 0 | 0 |
| src/types/value_ref.rs | 12 | 0 | 0 |
| src/unlock_notify.rs | 1 | 0 | 0 |
| src/util/mod.rs | 1 | 0 | 1 |
| src/util/param_cache.rs | 0 | 0 | 1 |
| src/util/small_cstr.rs | 0 | 0 | 1 |
| src/util/sqlite_string.rs | 0 | 0 | 4 |
| src/vtab/array.rs | 2 | 0 | 0 |
| src/vtab/csvtab.rs | 3 | 0 | 0 |
| src/vtab/mod.rs | 3 | 0 | 3 |
| src/vtab/series.rs | 0 | 0 | 1 |
| src/vtab/vtablog.rs | 0 | 0 | 1 |
| src/wal.rs | 1 | 0 | 0 |
| tests/auto_ext.rs | 0 | 0 | 1 |
| tests/config_log.rs | 0 | 0 | 1 |
| tests/deny_single_threaded_sqlite_config.rs | 0 | 0 | 1 |
| tests/hook_no_mem.rs | 0 | 0 | 1 |
| tests/vtab.rs | 0 | 0 | 1 |

## What the failures need

Each failing test's first error, by the item it names (the to-do list of Level 2).

| needs | tests |
| --- | --- |

## Not applicable, by reason

| reason | tests |
| --- | --- |
| uses unsafe | 28 |
| rusqlite does not build it from outside | 20 |
| ignored by rusqlite | 3 |
| needs `unsafe` by design | 2 |
| not built with the features | 2 |
