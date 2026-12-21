#!/bin/bash
# Pure-Rust sqllogictest through ox-sqlite's public Level 2 API:
# runs SQLite's 622 .test files x 2 optimizer modes (1,244 runs, 11.88M queries)
# directly through ox_sqlite::{Connection, Statement, ValueRef} (#![forbid(unsafe_code)]).
# Output in SLT_API_OUT (default build/safe_slt_api); SLT_API_CRATE: the folder of
# the safe crates (ox-sqlite, ox-rusqlite; core/crate.sh).
# SLT_API_FILES=LIST: the files in LIST only (core/gates.py's shards,
# packed by their times), its list and results in SLT_API_WORK (default:
# OUT), the runner from OUT; each file's seconds in results/*.secs.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
crate=$(realpath -m "${SLT_API_CRATE:-build/gates/latest/crate}")
out=$(realpath -m "${SLT_API_OUT:-build/safe_slt_api}")
tree=$WORK/sqlite/slt/${SLT_CHECKIN:0:10}
[ -f "$crate/ox-sqlite/src/lib.rs" ] && [ -f "$crate/ox-rusqlite/src/lib.rs" ] || { echo "error: no safe crates (ox-sqlite, ox-rusqlite) in $crate (build crate first)"; exit 2; }
[ -f "$tree/src/sqllogictest.c" ] || { echo "error: no sqllogictest tree at $tree (run libs/sqlite/suites/slt.sh first)"; exit 2; }

bin=$out/target/release/safe_slt_api
if [ -z "${SLT_API_REUSE:-}" ] || [ ! -x "$bin" ]; then
  rm -rf "$out/runner"
  mkdir -p "$out/runner/src" "$out/target"
  cp libs/sqlite/tests/slt_api/src/main.rs "$out/runner/src/main.rs"
  sed "s|@CRATE_PATH@|$crate|g" libs/sqlite/tests/slt_api/Cargo.toml > "$out/runner/Cargo.toml"
  (
    export CC=/bin/false CXX=/bin/false CARGO_TARGET_DIR="$out/target"
    cd "$out/runner" && cargo build --release $CARGO_OFFLINE --quiet
  ) > "$out/build.log" 2>&1 || {
    echo "FAIL safe_slt_api (cargo build failed; see $out/build.log)"
    tail -30 "$out/build.log"
    exit 1
  }
fi
# (SLT_API_BUILD_ONLY=1: the runner built, no tests: core/gates.py tests apart)
if [ -n "${SLT_API_BUILD_ONLY:-}" ]; then
  echo "== built: $bin"
  exit 0
fi
work=$(realpath -m "${SLT_API_WORK:-$out}")
rm -rf "$work/results"
mkdir -p "$work/results"
[ -x "$bin" ] || { echo "FAIL safe_slt_api: binary missing at $bin"; exit 1; }

pattern=${1:-}
(cd "$tree/test" && find . -name '*.test' | sed 's#^\./##' | sort) | grep -- "$pattern" > "$work/files.txt"
if [ -n "${SLT_API_FILES:-}" ]; then
  sort "$SLT_API_FILES" > "$work/files.txt"
fi

one() {
  local f=$1 o=$2 k d out_line rc t0
  k=$(echo "$f" | tr '/' '_')$o
  t0=$(date +%s.%N)
  d=$(mktemp -d "$work/results/run.XXXXXX")
  out_line=$( (cd "$d" && exec "$bin" --optimizer "$o" --integrity-check "$tree/test/$f") 2> "$work/results/$k.err" )
  rc=$?
  printf '%s\t%s\t%.2f\n' "$f" "$o" "$(echo "$(date +%s.%N) - $t0" | bc)" > "$work/results/$k.secs"
  rm -rf "$d"
  if [ "$rc" -eq 0 ] && echo "$out_line" | grep -qE '^0 errors out of [0-9]+ tests'; then
    local n_tests
    n_tests=$(echo "$out_line" | sed -E 's/^0 errors out of ([0-9]+) tests.*/\1/')
    echo "pass $f $o: 0 errors out of $n_tests tests" > "$work/results/$k.verdict"
  else
    {
      echo "FAIL $f optimizer=$o (rc=$rc): ${out_line:-did not complete}"
      head -10 "$work/results/$k.err"
    } > "$work/results/$k.verdict"
  fi
}
export -f one; export out work tree bin

(cd "$tree/test" && xargs -a "$work/files.txt" ls -S) | while read -r f; do
  echo "$f 0"
  echo "$f -1"
done | xargs -P "${JOBS:-$(nproc)}" -L 1 bash -c 'one "$1" "$2"' _

pass=0; fail=0; tests=0
while read -r f; do
  for o in 0 -1; do
    v=$work/results/$(echo "$f" | tr '/' '_')$o.verdict
    if grep -q '^pass' "$v"; then
      pass=$((pass + 1))
      set -- $(sed -E 's/.*: 0 errors out of ([0-9]+) tests/\1/' "$v")
      tests=$((tests + $1))
    else
      fail=$((fail + 1))
      cat "$v"
    fi
  done
done < "$work/files.txt"

echo "$(wc -l < "$work/files.txt") files, 2 runs each: $tests tests, 0 errors via ox-sqlite Level 2 API"
echo "== $pass passed, $fail failed"
[ "$fail" -eq 0 ]
