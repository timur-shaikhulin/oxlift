#!/bin/bash
# sqllogictest: SQLite's SQL correctness suite (622 test
# files, millions of queries with their expected results) on SQLite's
# library translated with the crates' options (libs/sqlite/options) to safe Rust
# (the driver and SQLite one program), against the same on its C build. The suite's driver
# (sqllogictest.c, md5.c) is translated with it; its own copy of SQLite is
# not used. The suite comes from its Fossil repository at SLT_CHECKIN
# (toolchain.lock), fetched once into $WORK/sqlite/slt by core/fetch.sh.
# Each test file runs twice (optimizer on and off: the suite's run-all.tcl
# modes), each run its own job, all sharded across the cores (JOBS). Every
# run must report the same "N errors out of M tests" as on the C build.
# Output in SLT_OUT (default build/sqllogictest). SLT_REUSE=1: the programs
# already there (the gates: libs/sqlite/suites/progs.sh builds them). Usage: libs/sqlite/suites/slt.sh [test file pattern]
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
[ -f "$a/sqlite3.c" ] || { echo "fetch first: core/fetch.sh"; exit 2; }
out=$(realpath -m "${SLT_OUT:-build/sqllogictest}")
repo=$WORK/sqlite/slt/sqllogictest.fossil
tree=$WORK/sqlite/slt/${SLT_CHECKIN:0:10}
[ -f "$tree/src/sqllogictest.c" ] || { echo "fetch first: core/fetch.sh"; exit 2; }
[ "$(cat "$tree/manifest.uuid")" = "$SLT_CHECKIN" ] || { echo "sqllogictest: $tree is not $SLT_CHECKIN"; exit 1; }
mkdir -p "$out"
if [ -z "${SLT_REUSE:-}" ] || [ ! -x "$out/sqllogictest" ] || [ ! -x "$out/sqllogictest.c" ]; then
  # the driver alone, without the suite's sqlite3.h (ours is SQLite's own)
  rm -rf "$out/driver"; mkdir -p "$out/driver"
  cp "$tree"/src/{sqllogictest.c,sqllogictest.h,md5.c,slt_sqlite.c,slt_odbc3.c} "$out/driver/"
  ./oxlift c -o "$out" --name sqllogictest --c "$out/driver/sqllogictest.c" "$out/driver/md5.c" "$a/sqlite3.c" \
    -- -w "-I$a" -DSQLITE_NO_SYNC=1 -DOMIT_ODBC=1 $SQLITE_CRATE_OPTIONS || exit $?
fi
pattern=${1:-}
# SLT_FILES=LIST: the files in LIST only (core/gates.py's shards, packed by
# their times); its list and results in SLT_WORK (default: OUT), the
# programs from OUT. Each file's seconds (both programs, per optimizer
# setting) in results/*.secs, for core/gates.py timings.
work=$(realpath -m "${SLT_WORK:-$out}")
mkdir -p "$work"
(cd "$tree/test" && find . -name '*.test' | sed 's#^\./##' | sort) | grep -- "$pattern" > "$work/files.txt"
if [ -n "${SLT_FILES:-}" ]; then
  sort "$SLT_FILES" > "$work/files.txt"
fi
rm -rf "$work/results"; mkdir -p "$work/results"
one() {   # test file, optimizer setting (0, -1): both programs, their summaries
  local f=$1 o=$2 k r t0
  k=$(echo "$f" | tr '/' '_')$o
  t0=$(date +%s.%N)
  for p in sqllogictest sqllogictest.c; do
    # (a directory per run: the driver's database is ./test.db)
    local d; d=$(mktemp -d "$work/results/run.XXXXXX")
    r=$( (cd "$d" && exec "$out/$p" -verify -parameter "integrity_check;optimizer=$o" "$tree/test/$f") 2>&1 |
         grep -oE '[0-9]+ errors out of [0-9]+ tests' | tail -1)
    rm -rf "$d"
    echo "${r:-did not complete}" > "$work/results/$k.$p"
  done
  printf '%s\t%s\t%.2f\n' "$f" "$o" "$(echo "$(date +%s.%N) - $t0" | bc)" > "$work/results/$k.secs"
  if cmp -s "$work/results/$k.sqllogictest" "$work/results/$k.sqllogictest.c"; then
    echo "pass $f $o: $(cat "$work/results/$k.sqllogictest")" > "$work/results/$k.verdict"
  else
    echo "FAIL $f optimizer=$o: translation: $(cat "$work/results/$k.sqllogictest"); C build: $(cat "$work/results/$k.sqllogictest.c")" > "$work/results/$k.verdict"
  fi
}
export -f one; export out tree work
# (the largest files first: the shards finish together)
(cd "$tree/test" && xargs -a "$work/files.txt" ls -S) | while read -r f; do echo "$f 0"; echo "$f -1"; done |
  xargs -P "${JOBS:-$(nproc)}" -L 1 bash -c 'one "$1" "$2"' _
pass=0; fail=0; tests=0; cerr=0
while read -r f; do
  for o in 0 -1; do
    v=$work/results/$(echo "$f" | tr '/' '_')$o.verdict
    if grep -q '^pass' "$v"; then
      pass=$((pass + 1))
      set -- $(sed -E 's/.*: ([0-9]+) errors out of ([0-9]+) tests/\1 \2/' "$v")
      cerr=$((cerr + $1)); tests=$((tests + $2))
    else
      fail=$((fail + 1)); cat "$v"
    fi
  done
done < "$work/files.txt"
echo "$(wc -l < "$work/files.txt") files, 2 runs each: $tests tests, $cerr errors on both builds alike"
echo "== $pass passed, $fail failed"
[ $fail -eq 0 ]
