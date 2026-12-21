#!/bin/bash
# SQLite's fuzzcheck (test/fuzzcheck.c: runs the SQL test cases stored in
# test/fuzzdata*.db, thousands of them, each checked by SQLite itself)
# translated to Rust with the project driver, from the same 20 sources and
# options as SQLite's own makefile (main.mk FUZZCHECK_SRC / FUZZCHECK_OPT),
# against the C build. Needs core/fetch.sh to have fetched the sources.
# Usage: libs/sqlite/suites/fuzzcheck.sh [fuzzcheck options/databases]
# FUZZCHECK_OUT: another output folder.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
t=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
out=${FUZZCHECK_OUT:-build/sqlite/fuzzcheck}
opt=(-I"$a" -I"$t/test" -I"$t/ext/recover" -w
  -DSQLITE_OSS_FUZZ -DSQLITE_DECIMAL_MAX_DIGIT=1000 -DSQLITE_ENABLE_BYTECODE_VTAB -DSQLITE_ENABLE_CARRAY
  -DSQLITE_ENABLE_DBPAGE_VTAB -DSQLITE_ENABLE_DBSTAT_VTAB -DSQLITE_ENABLE_DESERIALIZE
  -DSQLITE_ENABLE_EXPLAIN_COMMENTS -DSQLITE_ENABLE_FTS3_PARENTHESIS -DSQLITE_ENABLE_FTS4
  -DSQLITE_ENABLE_FTS5 -DSQLITE_ENABLE_GEOPOLY -DSQLITE_ENABLE_MATH_FUNCTIONS -DSQLITE_ENABLE_MEMSYS5
  -DSQLITE_ENABLE_NORMALIZE -DSQLITE_ENABLE_OFFSET_SQL_FUNC -DSQLITE_ENABLE_PERCENTILE
  -DSQLITE_ENABLE_PREUPDATE_HOOK -DSQLITE_ENABLE_RTREE -DSQLITE_ENABLE_SESSION -DSQLITE_ENABLE_STMTVTAB
  -DSQLITE_ENABLE_UNKNOWN_SQL_FUNCTION -DSQLITE_ENABLE_STAT4 -DSQLITE_ENABLE_STMT_SCANSTATUS
  -DSQLITE_JSON_MAX_DEPTH=500 -DSQLITE_MAX_MEMORY=50000000 -DSQLITE_MAX_MMAP_SIZE=0
  -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_PRINTF_PRECISION_LIMIT=1000 -DSQLITE_PRIVATE=
  -DSQLITE_STRICT_SUBTYPE=1 -DSQLITE_STATIC_RANDOMJSON)
# the safe engine's options too (libs/sqlite/options' last section, D50)
opt+=($SQLITE_SAFE_OPTIONS)
src=("$a/sqlite3.c" "$t/test/fuzzcheck.c" "$t/test/ossfuzz.c" "$t/test/fuzzinvariants.c"
  "$t/ext/recover/dbdata.c" "$t/ext/recover/sqlite3recover.c" "$t/test/vt02.c")
for m in base64 base85 completion decimal diskused ieee754 randomjson regexp series shathree sha1 stmtrand strdup; do
  src+=("$t/ext/misc/$m.c")
done
# (built each time: a gate must test the current translator and crt;
# FUZZCHECK_REUSE=1 runs the binaries already there)
if [ -z "${FUZZCHECK_REUSE:-}" ] || [ ! -x $out/fuzzcheck ] || [ ! -x $out/fuzzcheck.c ]; then
  ./oxlift c -o $out --name fuzzcheck --c -l m --rules sqlite "${src[@]}" -- "${opt[@]}" || exit $?
fi
[ $# -gt 0 ] || set -- "$t"/test/fuzzdata*.db
# Sharded: fuzzcheck --slice k N runs every N-th test of all the databases
# (balanced), C and Rust each; shard k's outputs must be the same.
# FUZZCHECK_SHARDS (default 2 x cores), FUZZCHECK_JOBS (default cores).
# FUZZCHECK_ONLY="k ...": those shards only (the gates' tier smoke runs one
# fixed shard of a fixed number: the same cases on every machine).
# FUZZCHECK_DEEP=1 runs the standard multi-mode matrix (or custom FUZZCHECK_MODES).
shards=${FUZZCHECK_SHARDS:-$((2 * $(nproc)))}
jobs=${FUZZCHECK_JOBS:-$(nproc)}
if [ -n "${FUZZCHECK_DEEP:-}" ] && [ -z "${FUZZCHECK_MODES:-}" ]; then
  FUZZCHECK_MODES="cell-size-check native-malloc native-vfs oss-fuzz limit-vdbe"
fi
run() { (ulimit -t 3600; exec "$@") 2>&1 | sed -E 's/[0-9.]+ seconds?//; s/time: [0-9.]+//; s/^fuzzcheck\.c /fuzzcheck /'; return ${PIPESTATUS[0]}; }
shard() {   # prefix, argsfile, which, k: one side of shard k
  local prefix=$1 argsfile=$2 which=$3 k=$4 args
  mapfile -t args < "$argsfile"
  local bin=$out/fuzzcheck; [ "$which" = c ] && bin=$out/fuzzcheck.c
  run "$bin" --slice "$k" "$shards" "${args[@]}" > "$out/$prefix.$k.$which.out"
  echo $? > "$out/$prefix.$k.$which.rc"
}
export -f run shard; export out shards
run_pass() {   # prefix, out_prefix, args...
  local prefix=$1 out_prefix=$2; shift 2
  local argsfile=$out/$prefix.args
  rm -f "$out/$prefix."*
  printf '%s\n' "$@" > "$argsfile"
  local ks; ks=${FUZZCHECK_ONLY:-$(seq 0 $((shards - 1)))}
  for k in $ks; do printf '%s %s rust %s\n%s %s c %s\n' "$prefix" "$argsfile" "$k" "$prefix" "$argsfile" "$k"; done |
    xargs -P "$jobs" -L 1 bash -c 'shard "$@"' _
  pass_same=1
  for k in $ks; do
    if [ "$(cat "$out/$prefix.$k.c.rc")" != "$(cat "$out/$prefix.$k.rust.rc")" ] ||
       ! cmp -s "$out/$prefix.$k.c.out" "$out/$prefix.$k.rust.out"; then
      pass_same=0
      echo "shard $k: exit $(cat "$out/$prefix.$k.c.rc") vs $(cat "$out/$prefix.$k.rust.rc")"
      diff "$out/$prefix.$k.c.out" "$out/$prefix.$k.rust.out" | head -10
    fi
  done
  cat "$out/$prefix".*.c.out > "$out/${out_prefix}c.out"
  cat "$out/$prefix".*.rust.out > "$out/${out_prefix}rust.out"
  pass_tests=$(for f in "$out/$prefix".*.rust.out; do grep -o 'out of [0-9]* tests' "$f" | tail -1; done | awk '{n += $3} END {print n}')
}
if [ -n "${FUZZCHECK_MODES:-}" ]; then
  read -ra modes <<< "$FUZZCHECK_MODES"
  rm -f "$out"/shard.*
  same=1 total_tests=0
  for m in "${modes[@]}"; do
    m=${m#--}
    run_pass "shard.$m" "$m." "--$m" "$@"
    echo "mode --$m: $shards shards, $pass_tests tests"
    total_tests=$((total_tests + pass_tests))
    [ "$pass_same" = 1 ] || same=0
  done
  echo "C and Rust: ${#modes[@]} modes, $shards shards, $total_tests tests"
else
  run_pass shard "" "$@"
  same=$pass_same
  echo "C and Rust: $shards shards, $pass_tests tests"
fi
if [ "$same" = 1 ]; then echo "== SAME output and exit code"; exit 0; fi
echo "== DIFFERENT"; exit 20
