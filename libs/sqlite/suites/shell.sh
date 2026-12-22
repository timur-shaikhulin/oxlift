#!/bin/bash
# SQLite differential test: the sqlite3 shell translated to Rust against the
# C build of the same sources (both made by ./oxlift c --c, see
# libs/sqlite/suites/progs.sh), on the same SQL scripts: SQLite's own shell test
# scripts (test/*.sql of the source tree) and libs/sqlite/tests/shell/*.sql. Each
# script runs in a fresh empty directory (scripts create files) with stdin
# from the script; output and exit code must be the same. The scripts in
# libs/sqlite/tests/shell/db (the stable scenarios of ox-sqlite-qa: its
# corpus/kept, and its reproductions of fixed bugs) run on a database file,
# and every file they leave must have the same bytes too.
# Usage: libs/sqlite/suites/shell.sh [script.sql ...]
cd "$(dirname "$0")/../../.."
. core/env.sh
out=${SQLITE_OUT:-build/progs/shell}    # the build to test (libs/sqlite/suites/progs.sh)
src=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
[ -x $out/sqlite3 ] && [ -x $out/sqlite3.c ] || { echo "build first: libs/sqlite/suites/progs.sh"; exit 2; }
scripts=("$@")
[ ${#scripts[@]} -gt 0 ] || scripts=($src/test/*.sql libs/sqlite/tests/shell/*.sql libs/sqlite/tests/shell/db/*.sql)
run() {   # binary script outfile
  local d first; d=$(mktemp -d)
  first=$(head -n 1 "$2")
  if [[ "$2" == */tests/shell/db/* ]]; then
    (cd "$d" && ulimit -t 120 && exec "$1" -batch test.db < "$2" > "$3" 2>&1); local rc=$?
    (cd "$d" && find . -type f -print0 | sort -z | xargs -0 -r sha256sum) >> "$3"
  elif [[ "$first" == "#!sqlite3"* ]]; then
    (cd "$d" && ulimit -t 120 && exec "$1" -batch "$2" < /dev/null > "$3" 2>&1); local rc=$?
  else
    (cd "$d" && ulimit -t 120 && exec "$1" -batch < "$2" > "$3" 2>&1); local rc=$?
  fi
  rm -rf "$d"
  return $rc
}
mkdir -p $out/../results
src_test=$(realpath "$src/test")
one() {   # script: its verdict in results/NAME.verdict (scripts run in parallel)
  local s n r nrc rrc req_zero=0
  s=$(realpath "$1"); n=$(basename "$s" .sql)
  case "$s" in "$src_test"/*.sql) req_zero=1 ;; esac
  r=$out/../results/$n
  run "$(realpath $out/sqlite3.c)" "$s" "$(realpath -m $r.c.out)"; nrc=$?
  run "$(realpath $out/sqlite3)" "$s" "$(realpath -m $r.rs.out)"; rrc=$?
  if [ "$req_zero" -eq 1 ] && { [ $nrc -ne 0 ] || [ $rrc -ne 0 ]; }; then
    { echo "FAIL $n (C exit $nrc, Rust exit $rrc, expected 0)"; tail -10 "$r.rs.out"; } > $r.verdict
  elif [ $nrc -eq $rrc ] && cmp -s $r.c.out $r.rs.out; then
    echo "pass $n (exit $nrc, $(wc -l < $r.rs.out) lines)" > $r.verdict
  else
    { echo "FAIL $n (C exit $nrc, Rust exit $rrc)"; diff $r.c.out $r.rs.out | head -10; } > $r.verdict
  fi
}
export -f one run; export out src_test
printf '%s\n' "${scripts[@]}" | xargs -P "${JOBS:-$(nproc)}" -I{} bash -c 'one "$1"' _ {}
pass=0; fail=0
for s in "${scripts[@]}"; do      # (in the scripts' order)
  v=$out/../results/$(basename "$s" .sql).verdict
  cat "$v"
  if grep -q '^pass' "$v"; then pass=$((pass + 1)); else fail=$((fail + 1)); fi
done
echo "== $pass passed, $fail failed"
[ $fail -eq 0 ]
