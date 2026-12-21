#!/bin/bash
# Determinism: the library translated twice, both at once, nothing built;
# the two translations must be byte-identical, every file the translator
# writes. Twice each:
#   crates  the library's crates (core/crate.sh's translation)
#   extra   the library's own translations, if it has libs/LIB/det.sh
#           (SQLite: its shell as a program)
# Needs `oxlift fetch` to have fetched the sources.
# DET_OUT: another output folder (default build/determinism).
cd "$(dirname "$0")/.."
. core/env.sh
out=$(realpath -m "${DET_OUT:-build/determinism}")
mkdir -p "$out"
extra=$LIB_DIR/det.sh
for k in 1 2; do
  rm -rf "$out/extra.$k" "$out/pkg.$k"
  [ -x "$extra" ] && "$extra" "$out/extra.$k" > "$out/extra.$k.log" 2>&1 &
  LIB_CRATE_OUT=$out/pkg.$k CRATE_TRANSLATE_ONLY=1 core/crate.sh > "$out/pkg.$k.log" 2>&1 &
done
wait
fail=0 total=1
if [ -x "$extra" ]; then
  total=2
  n=$(find "$out/extra.1" -type f 2>/dev/null | wc -l)
  if [ "$n" -gt 0 ] && [ -d "$out/extra.1/src" ] && diff -rq "$out/extra.1" "$out/extra.2" > "$out/extra.diff" 2>&1; then
    echo "same $(basename "$extra" .sh) translation ($n files, $(cat "$out/extra.1"/src/*.rs | wc -l) lines of Rust)"
  else
    echo "DIFFERENT $(basename "$extra" .sh) translation"; head -5 "$out/extra.diff" "$out/extra.1.log" "$out/extra.2.log" 2>/dev/null
    fail=$((fail + 1))
  fi
fi
s=$out/pkg.1
crates=("$LIB_CRATE" ${LIB_CRATE2:-})
n=$(for c in "${crates[@]}"; do find "$s/$c/src" -type f; done 2>/dev/null | wc -l)
ok=1
for c in "${crates[@]}"; do [ -s "$s/$c/src/lib.rs" ] || ok=0; done
[ -s "$s/$LIB_CRATE/src/$LANG_RUNTIME_IN_CRATE/mod.rs" ] || ok=0
if [ "$n" -gt 0 ] && [ $ok = 1 ] && diff -rq "$s" "$out/pkg.2" > "$out/pkg.diff" 2>&1; then
  echo "same crates (${crates[*]}: $n source files, $(cat "${crates[@]/#/$s/}"/src/*.rs "$s/$LIB_CRATE/src/$LANG_RUNTIME_IN_CRATE"/*.rs | wc -l) lines of Rust)"
else
  echo "DIFFERENT crates"; head -5 "$out/pkg.diff" "$out/pkg.1.log" "$out/pkg.2.log" 2>/dev/null
  fail=$((fail + 1))
fi
echo "== $((total - fail)) passed, $fail failed"
[ $fail -eq 0 ]
