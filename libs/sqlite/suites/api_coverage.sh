#!/bin/bash
# How much of the library's C API its safe crate covers (D20): the
# header's functions, constants, method tables, structs, callback types and
# globals against the safe crate's Level 1, `capi` (libs/sqlite/suites/api_coverage.py).
#   libs/sqlite/suites/api_coverage.sh           the report: COV_OUT/report.md, lock.txt
#   libs/sqlite/suites/api_coverage.sh --check   also: the lock equals the committed one
#                                   (LIB_LOCKS/api-coverage.txt;
#                                   gate `api`); the difference is printed
#   libs/sqlite/suites/api_coverage.sh --write   also: commit-ready copies: the lock, and
#                                   the report into LIB_REPORT_DOCS/api-coverage.md
#                                   (below its "## Summary" line)
# Needs the crate: COV_CRATE (default build/gates/latest/crate/LIB_CRATE;
# the header's constants are its src/api_consts.rs, bindgen's).
# COV_OUT: default build/api_coverage.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
crate=${COV_CRATE:-build/gates/latest/crate/$LIB_CRATE}
out=${COV_OUT:-build/api_coverage}; mkdir -p "$out"
lock=$LIB_LOCKS/api-coverage.txt
doc=${LIB_REPORT_DOCS:+$LIB_REPORT_DOCS/api-coverage.md}     # the report's document, when its folder is named
[ -f "$crate/src/lib.rs" ] && [ -f "$crate/src/api_consts.rs" ] || { echo "error: no crate (run core/gates.py crate_translate)"; exit 2; }
"$CLANG_C" -x c $LIB_FLAGS -fsyntax-only -Xclang -ast-dump=json "$LIB_HEADER" > "$out/ast.json" || exit 1
python3 libs/sqlite/suites/api_coverage.py "$out/ast.json" "$crate/api.json" "$crate/src/lib.rs" "$crate/src/api_consts.rs" "$LIB_DIR/tests/crate" "$out/lock.txt" > "$out/report.md" || exit 1
sed -n '1,/^| \*\*goal/p' "$out/report.md"
case "${1:-}" in
  --write)
    cp "$out/lock.txt" "$lock"
    if [ -n "$doc" ] && [ -f "$doc" ]; then
      { sed -n '1,/^## Summary$/p' "$doc"; echo; cat "$out/report.md"; } > "$out/doc.md" && cp "$out/doc.md" "$doc"
      echo "== wrote $lock and $doc"
    else
      echo "== wrote $lock (the report: $out/report.md; LIB_REPORT_DOCS=DIR writes it into DIR/api-coverage.md)"
    fi ;;
  --check)
    if diff -u "$lock" "$out/lock.txt" > "$out/lock.diff"; then
      echo "== pass: the coverage is the committed one ($(grep -c '^function .* typed' "$lock") functions typed, $(grep -c ' tested$' "$lock") tested)"
    else
      echo "== FAIL: the coverage differs from $lock (libs/sqlite/suites/api_coverage.sh --write commits a change that is meant):"
      grep '^[-+][a-z]' "$out/lock.diff" | head -40
      exit 1
    fi ;;
esac
