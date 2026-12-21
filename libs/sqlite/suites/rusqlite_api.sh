#!/bin/bash
# rusqlite's own tests against Level 2 of the safe crate
# (D30): its unit, integration and doc tests, extracted and built against
# rusqlite itself (bundled) and against the safe crate renamed `rusqlite`;
# each test pass, fail or n/a with the reason (libs/sqlite/suites/rusqlite_api.py).
#   libs/sqlite/suites/rusqlite_api.sh           the report: RAPI_OUT/report.md, lock.txt
#   libs/sqlite/suites/rusqlite_api.sh --check   also: the lock equals the committed one
#                                   (libs/sqlite/tests/crate/sqlite3/rusqlite-api.txt;
#                                   gate `rusqlite_api`); the difference printed
#   libs/sqlite/suites/rusqlite_api.sh --write   also: commit-ready copies: the lock, and
#                                   the report into LIB_REPORT_DOCS/rusqlite-api.md
#                                   (below its "## Summary" line)
# Needs the safe crate: RAPI_CRATE (default build/gates/latest/crate/ox-rusqlite).
# RAPI_OUT: default build/rusqlite_api.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
src=$WORK/crates/rusqlite-$RUSQLITE_VERSION
crate=${RAPI_CRATE:-build/gates/latest/crate/ox-rusqlite}
out=${RAPI_OUT:-build/rusqlite_api}; mkdir -p "$out"
lock=libs/sqlite/tests/crate/sqlite3/rusqlite-api.txt
doc=${LIB_REPORT_DOCS:+$LIB_REPORT_DOCS/rusqlite-api.md}     # the report's document, when its folder is named
[ -f "$src/Cargo.toml" ] || { echo "error: no rusqlite (run core/fetch.sh)"; exit 2; }
[ -f "$crate/src/lib.rs" ] || { echo "error: no crate (run ./oxlift crate)"; exit 2; }
python3 libs/sqlite/suites/rusqlite_api.py "$src" "$crate" "$out" || exit 1
sed -n '/^| pass/,/^\*\*The measure/p' "$out/report.md"
case "${1:-}" in
  --write)
    cp "$out/lock.txt" "$lock"
    if [ -n "$doc" ] && [ -f "$doc" ]; then
      { sed -n '1,/^## Summary$/p' "$doc" | sed '$d'; cat "$out/report.md"; } > "$out/doc.md" && cp "$out/doc.md" "$doc"
      echo "== wrote $lock and $doc"
    else
      echo "== wrote $lock (the report: $out/report.md; LIB_REPORT_DOCS=DIR writes it into DIR/rusqlite-api.md)"
    fi ;;
  --check)
    if diff -u "$lock" "$out/lock.txt" > "$out/lock.diff"; then
      echo "== pass: rusqlite's tests are the committed ones ($(grep -c ' pass$' "$lock") pass, $(grep -c ' fail: ' "$lock") fail, $(grep -c ' n/a: ' "$lock") n/a)"
    else
      echo "== FAIL: rusqlite's tests differ from $lock (libs/sqlite/suites/rusqlite_api.sh --write commits a change that is meant):"
      grep '^[-+][a-z]' "$out/lock.diff" | head -40
      exit 1
    fi ;;
esac
