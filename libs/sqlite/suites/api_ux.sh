#!/bin/bash
# The friendliness report (D56): what a user of ox-sqlite
# and ox-rusqlite meets that is not yet friendly, each entry named
# (libs/sqlite/suites/api_ux.py says the categories). Made from rustdoc's JSON of the two
# generated packages and of rusqlite (RUSQLITE_VERSION, its features but the
# ones that cannot apply to a safe translation: UX_RUSQLITE_NA_FEATURES),
# sqlite3.h and the safe crate's pointer facts.
#   libs/sqlite/suites/api_ux.sh           the report: UX_OUT/report.md, lock.txt
#   libs/sqlite/suites/api_ux.sh --check   also: the lock equals the committed one
#                             (libs/sqlite/tests/crate/sqlite3/api-ux.txt; gate
#                             `api_ux`): a new entry, or one gone, is a
#                             change to commit with --write
#   libs/sqlite/suites/api_ux.sh --write   also: commit-ready copies: the lock, and the
#                             report into LIB_REPORT_DOCS/api-ux.md (below its
#                             "## Summary" line)
# The exceptions and their reasons: libs/sqlite/tests/crate/sqlite3/api-ux-reasons.txt.
# Needs the safe crates: UX_CRATE, the folder of ox-sqlite and ox-rusqlite
# (default build/gates/latest/crate). UX_OUT: default build/api_ux.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
crate=$(realpath -m "${UX_CRATE:-build/gates/latest/crate}")
out=$(realpath -m "${UX_OUT:-build/api_ux}")
src=$WORK/crates/rusqlite-$RUSQLITE_VERSION
lock=libs/sqlite/tests/crate/sqlite3/api-ux.txt
reasons=libs/sqlite/tests/crate/sqlite3/api-ux-reasons.txt
doc=${LIB_REPORT_DOCS:+$LIB_REPORT_DOCS/api-ux.md}     # the report's document, when its folder is named
[ -f "$crate/ox-sqlite/api.json" ] && [ -f "$crate/ox-rusqlite/src/lib.rs" ] ||
  { echo "error: no safe crates (ox-sqlite with api.json, ox-rusqlite) in $crate"; exit 2; }
[ -f "$src/Cargo.toml" ] || { echo "error: no rusqlite (run core/fetch.sh)"; exit 2; }
# rusqlite's features that cannot apply to a safe translation: SQLCipher,
# loading C extensions, WebAssembly and Gecko builds, bindgen and the build's switches
export UX_RUSQLITE_NA_FEATURES="${UX_RUSQLITE_NA_FEATURES:-buildtime_bindgen bundled-sqlcipher bundled-sqlcipher-vendored-openssl bundled-windows codec sqlcipher ffi-sqlite-wasm-rs in_gecko load_extension loadable_extension wasm-bindgen wasm32-wasi-vfs with-asan}"
rm -rf "$out/pkgs" "$out/rusqlite"; mkdir -p "$out/pkgs"
for p in ox-sqlite ox-rusqlite; do
  ( cd "$crate/$p" && find . -path ./target -prune -o -name Cargo.lock -prune -o -type f -print | cpio -pdm --quiet "$out/pkgs/$p" )
done
cp -r "$src" "$out/rusqlite"
feats=$(python3 -I -c '
import sys, tomllib
f = tomllib.load(open(sys.argv[1], "rb"))["features"]
print(",".join(sorted(set(f) - set(sys.argv[2].split()) - {"default"})))' "$src/Cargo.toml" "$UX_RUSQLITE_NA_FEATURES")
json() {   # package dir, features..., the crate's JSON
  ( cd "$1" && shift && RUSTC_BOOTSTRAP=1 CARGO_TARGET_DIR=$out/target \
      cargo rustdoc --quiet --lib "$@" -- -Z unstable-options --output-format json )
}
# (chrono: an optional dependency of rusqlite's, which no feature of it names)
json "$out/pkgs/ox-sqlite" > "$out/ox-sqlite.log" 2>&1 &&
json "$out/pkgs/ox-rusqlite" --all-features > "$out/ox-rusqlite.log" 2>&1 &&
json "$out/rusqlite" --features "$feats,chrono" > "$out/rusqlite.log" 2>&1 ||
  { echo "error: rustdoc's JSON failed (see $out/*.log)"; tail -5 "$out"/*.log; exit 1; }
python3 libs/sqlite/suites/api_ux.py "$out" "$a/sqlite3.h" "$crate/ox-sqlite/api.json" \
  "$out/target/doc/ox_sqlite.json" "$out/target/doc/ox_rusqlite.json" "$out/pkgs/ox-rusqlite/Cargo.toml" \
  "$out/target/doc/rusqlite.json" "$src/Cargo.toml" "$reasons" || exit 1
case "${1:-}" in
  --write)
    cp "$out/lock.txt" "$lock"
    for c in ox-sqlite ox-rusqlite; do cp "$out/api-$c.txt" "$(dirname "$lock")/api-$c.txt"; done
    if [ -n "$doc" ] && [ -f "$doc" ]; then
      { sed -n '1,/^## Summary$/p' "$doc" | sed '$d'; cat "$out/report.md"; } > "$out/doc.md" && cp "$out/doc.md" "$doc"
      echo "== wrote $lock and $doc"
    else
      echo "== wrote $lock (the report: $out/report.md; LIB_REPORT_DOCS=DIR writes it into DIR/api-ux.md)"
    fi ;;
  --check)
    # the public API, as committed
    for c in ox-sqlite ox-rusqlite; do
      if ! diff -u "$(dirname "$lock")/api-$c.txt" "$out/api-$c.txt" > "$out/api-$c.diff"; then
        echo "== FAIL: $c's public API differs from $(dirname "$lock")/api-$c.txt (libs/sqlite/suites/api_ux.sh --write commits a change that is meant):"
        grep '^[-+][a-z]' "$out/api-$c.diff" | head -40
        exit 1
      fi
    done
    if diff -u "$lock" "$out/lock.txt" > "$out/lock.diff"; then
      echo "== pass: the friendliness report is the committed one ($(grep -c $'\ttodo$' "$lock") to do, $(grep -c $'\tn/a: ' "$lock") not applicable)"
    else
      echo "== FAIL: the friendliness report differs from $lock (libs/sqlite/suites/api_ux.sh --write commits a change that is meant):"
      grep '^[-+][a-z]' "$out/lock.diff" | head -40
      exit 1
    fi ;;
esac
