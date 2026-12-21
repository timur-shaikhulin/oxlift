#!/bin/bash
# SQLite's own benchmark (test/speedtest1.c) translated with sqlite3.c by
# the project driver with the crates' options (libs/sqlite/options), against the
# C build of the same sources.
#   1. Same results: every test set runs in the translation and in the C
#      build (-O0, ./oxlift c --c) with --verify, one shard per test
#      set; output (the times removed) and exit code must be the same.
#   2. Speed: speedtest1's default test sets (mix1), translation against C
#      at -O2, the best of SPEED_RUNS runs each, taken in turns (so a load
#      on the machine slows both alike). Written to OUT/speed.txt,
#      reported, not judged (no bar is set: docs/bench.md).
# Needs core/fetch.sh to have fetched the sources.
# SPEED_OUT: another output folder (default build/speed).
# SPEED_SIZE (default 10): speedtest1's --size. SPEED_REUSE=1: run the
# binaries already there. SPEED_PHASE: `verify` (1 only), `time` (2 only),
# default both. The gates verify only (gate `safe_speed`); the
# times are `core/gates.py bench`'s, alone on a quiet machine (D53: a
# loaded machine makes them meaningless).
# Usage: libs/sqlite/suites/speed.sh [test set ...]
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
out=$(realpath -m "${SPEED_OUT:-build/speed}")
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
t=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
[ -f "$a/sqlite3.c" ] && [ -f "$t/test/speedtest1.c" ] || { echo "fetch first: core/fetch.sh"; exit 2; }
opt=(-w "-I$a" $SQLITE_CRATE_OPTIONS)
src=("$a/sqlite3.c" "$t/test/speedtest1.c")
size=${SPEED_SIZE:-10}
mkdir -p "$out/results"
# (built each time: a gate must test the current translator and crt)
if [ -z "${SPEED_REUSE:-}" ] || [ ! -x "$out/speedtest1" ] || [ ! -x "$out/speedtest1.c" ] || [ ! -x "$out/speedtest1.O2" ]; then
  # C at -O2, the speed reference, while the translation is made
  "$CLANG_C" -O2 $CXXFLAGS_FIXED "${opt[@]}" "${src[@]}" -lm -o "$out/speedtest1.O2" & o2=$!
  ./oxlift c -o "$out" --name speedtest1 --c -l m --rules sqlite "${src[@]}" -- "${opt[@]}" || exit $?
  wait $o2 || { echo "error: the C -O2 build failed"; exit 1; }
fi
phase=${SPEED_PHASE:-all}
sets=("$@")
# (trigger stops with "no such table: t1" in SQLite 3.54.1's speedtest1, in
# the C build too: kept, the same error is the same result)
[ ${#sets[@]} -gt 0 ] || sets=(main cte rtree orm fp json star app trigger parsenumber debug1)
# Same results. The time of each test (N.NNNs) and the totals differ from
# run to run: removed. Everything else printed (--verify: a hash of every
# test's results) must be the same.
one() {   # test set
  local n=$1 r=$out/results/${1//,/+} nrc rrc
  "$out/speedtest1.c" --memdb --size "$size" --verify --testset "$n" > "$r.c.raw" 2>&1; nrc=$?
  "$out/speedtest1" --memdb --size "$size" --verify --testset "$n" > "$r.rs.raw" 2>&1; rrc=$?
  for k in c rs; do sed -E 's/ +[0-9]+\.[0-9]{3}s$/ T/' "$r.$k.raw" > "$r.$k.out"; done
  if [ $nrc -eq $rrc ] && cmp -s "$r.c.out" "$r.rs.out"; then
    echo "pass $n (exit $nrc, $(wc -l < "$r.rs.out") lines)" > "$r.verdict"
  else
    { echo "FAIL $n (C exit $nrc, Rust exit $rrc)"; diff "$r.c.out" "$r.rs.out" | head -10; } > "$r.verdict"
  fi
}
export -f one; export out size
pass=0; fail=0
if [ "$phase" != time ]; then
  printf '%s\n' "${sets[@]}" | xargs -P "${JOBS:-$(nproc)}" -I{} bash -c 'one "$1"' _ {}
  for n in "${sets[@]}"; do      # (in the sets' order)
    v=$out/results/${n//,/+}.verdict
    cat "$v"
    if grep -q '^pass' "$v"; then pass=$((pass + 1)); else fail=$((fail + 1)); fi
  done
fi
if [ "$phase" = verify ]; then
  echo "== $pass passed, $fail failed"
  [ $fail -eq 0 ]; exit
fi
# Speed: speedtest1's own total (the sum of its tests' times).
total() { "$1" --memdb --size "$size" | sed -nE 's/^ +TOTAL\.+ +([0-9.]+)s$/\1/p'; }
best() { sort -n | head -1; }
runs=${SPEED_RUNS:-5}
: > "$out/results/time.rs"; : > "$out/results/time.O2"
for _ in $(seq "$runs"); do
  total "$out/speedtest1.O2" >> "$out/results/time.O2"
  total "$out/speedtest1" >> "$out/results/time.rs"
done
c=$(best < "$out/results/time.O2"); r=$(best < "$out/results/time.rs")
ratio=$(awk -v r="$r" -v c="$c" 'BEGIN { if (c > 0) printf "%.2f", r / c; else print "?" }')
echo "speedtest1 --size $size --memdb, best of $runs: C -O2 ${c}s, the translation ${r}s, ratio $ratio" | tee "$out/speed.txt"
echo "== $pass passed, $fail failed"
[ $fail -eq 0 ]
