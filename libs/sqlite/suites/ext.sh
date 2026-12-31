#!/bin/bash
# Safe-mode external/stress test suite (safe_ext, SAFE-2D):
# Covers 7 groups against ox-sqlite and SQLite translated:
#   1. mp_wal_crash: 4 processes on one WAL file (one at a time, D40) + 4 threads on one (an instance each) + real SIGKILL crash recovery (with C sqlite3 parity)
#   2. c_interop: two-way C<->ox-sqlite WAL handover (C refused while ox-sqlite holds the file) + PRAGMA mmap_size (as C's) + VACUUM shrink
#      c_beside: C and ox-sqlite on one file at the same time, in WAL mode and with a rollback journal, by std's lock and with the feature byte_range_locks: whoever has it, the other is refused, and no row is lost
#   3. dbfuzz: fuzzdata1..8.db & dbfuzz2-seed1.db through ox-sqlite public API + the translated dbfuzz/dbfuzz2 vs C
#   4. oom_ioerr: sqlite3_hard_heap_limit64 OOM sweeps + safe VFS IOERR_WRITE/FULL/SHORT_READ fault sweeps
#   5. fuzzcheck_deep: 5-mode FUZZCHECK_DEEP=1 (231,955 cases matched vs C)
#   6. feature_matrix: --no-default-features (with stack.rs: a debug build's stack), each of 8 optional features individually, and every test with --all-features --release
# Sharded (docs/gates-design.md): the groups run at once, each to
# its own files, reported in this order; what needs no runner (fuzzcheck_deep,
# the dbfuzz translations, the feature builds, each with its own target
# directory) starts before the runner is built. Builds take their memory
# from core/rustc_mem.py's budget (RUSTC_WRAPPER, core/env.sh).
# Output in SAFE_EXT_OUT (default build/safe_ext); SAFE_EXT_CRATE: the folder of
# the safe crates (ox-sqlite, ox-rusqlite; core/crate.sh).
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
t=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
crate=$(realpath -m "${SAFE_EXT_CRATE:-build/gates/latest/crate}")
out=$(realpath -m "${SAFE_EXT_OUT:-build/safe_ext}")
# (the machine's clang; where there is none, as in oxlift's image, the translator's)
cc=${SAFE_EXT_CC:-/usr/bin/clang}; [ -x "$cc" ] || cc=$CLANG_C
[ -f "$crate/ox-sqlite/src/lib.rs" ] && [ -f "$crate/ox-rusqlite/src/lib.rs" ] || { echo "error: no safe crates (ox-sqlite, ox-rusqlite) in $crate"; exit 2; }
[ -f "$a/sqlite3.c" ] && [ -f "$t/test/dbfuzz.c" ] || { echo "error: fetch first: core/fetch.sh"; exit 2; }

rm -rf "$out/runner" "$out/bin" "$out/run" "$out/feat-target"
mkdir -p "$out/runner/src" "$out/bin" "$out/run" "$out/target" "$out/feat-target"
r=$out/run

# group NAME FUNCTION: FUNCTION in the background, its report in
# $r/NAME.result and its status in $r/NAME.rc
group() {
  local n=$1; shift
  { "$@" > "$r/$n.result" 2>&1; echo $? > "$r/$n.rc"; } &
}

# dbfuzz's two programs, translated at once, then each against C
run_dbfuzz() {
  local d=$r/dbfuzz
  mkdir -p "$d"
  ./oxlift c -o "$d/dbfuzz" --name dbfuzz --c -l m --rules sqlite \
    "$a/sqlite3.c" "$t/test/dbfuzz.c" -- -w "-I$a" $SQLITE_CRATE_OPTIONS > "$d/df1.build.log" 2>&1 &
  local p1=$!
  ./oxlift c -o "$d/dbfuzz2" --name dbfuzz2 --c -l m --rules sqlite \
    "$a/sqlite3.c" "$t/test/dbfuzz2.c" -- -w "-I$a" -DSTANDALONE $SQLITE_CRATE_OPTIONS > "$d/df2.build.log" 2>&1 &
  local p2=$!
  wait $p1 || {
    echo "FAIL dbfuzz (safe build dbfuzz.c; see $d/df1.build.log)"
    tail -20 "$d/df1.build.log"
    wait $p2
    return 1
  }
  wait $p2 || {
    echo "FAIL dbfuzz (safe build dbfuzz2.c; see $d/df2.build.log)"
    tail -20 "$d/df2.build.log"
    return 1
  }
  "$d/dbfuzz/dbfuzz"   "$t"/test/fuzzdata*.db > "$d/df1.rs.out" 2> "$d/df1.rs.err"; local rc_rs=$?
  "$d/dbfuzz/dbfuzz.c" "$t"/test/fuzzdata*.db > "$d/df1.c.out"  2> "$d/df1.c.err";  local rc_c=$?
  if [ "$rc_rs" != 0 ] || [ "$rc_c" != 0 ] || ! cmp -s "$d/df1.rs.out" "$d/df1.c.out"; then
    echo "FAIL dbfuzz (dbfuzz parity rc rs=$rc_rs c=$rc_c)"
    diff -u "$d/df1.c.out" "$d/df1.rs.out" | head -10
    return 1
  fi
  "$d/dbfuzz2/dbfuzz2"   "$t/test/dbfuzz2-seed1.db" > "$d/df2.rs.out" 2> "$d/df2.rs.err"; local rc2_rs=$?
  "$d/dbfuzz2/dbfuzz2.c" "$t/test/dbfuzz2-seed1.db" > "$d/df2.c.out"  2> "$d/df2.c.err";  local rc2_c=$?
  if [ "$rc2_rs" != 0 ] || [ "$rc2_c" != 0 ] || ! cmp -s "$d/df2.rs.out" "$d/df2.c.out"; then
    echo "FAIL dbfuzz (dbfuzz2 parity rc rs=$rc2_rs c=$rc2_c)"
    diff -u "$d/df2.c.out" "$d/df2.rs.out" | head -10
    return 1
  fi
}

# the crate's feature configurations, each built and tested in a target
# directory of its own, all at once
feature_one() {
  local n=$1; shift
  ( cd "$crate/ox-rusqlite" && CARGO_TARGET_DIR="$out/feat-target/$n" cargo test $CARGO_OFFLINE "$@" --quiet ) > "$d/$n.log" 2>&1
  echo $? > "$d/$n.rc"
}
run_feature_matrix() {
  local d=$r/feature_matrix feat n
  mkdir -p "$d"
  export CC=/bin/false CXX=/bin/false CARGO_PROFILE_DEV_OPT_LEVEL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_INCREMENTAL=false
  unset RUST_MIN_STACK   # (debug builds, on the 2 MB a test's thread has: ox-sqlite#67)
  local feats=(i128_blob uuid url serde_json chrono time jiff csvtab)
  feature_one none --no-default-features --test features --test stack &
  for feat in "${feats[@]}"; do
    feature_one "$feat" --features "$feat" --test features &
  done
  feature_one all --release --all-features &   # (every test: most of assign.rs, tables.rs and others need a feature)
  wait
  for n in none "${feats[@]}" all; do
    if [ "$(cat "$d/$n.rc" 2>/dev/null)" != 0 ]; then
      case $n in
        none) echo "FAIL feature_matrix (--no-default-features; see $d/none.log)" ;;
        all) echo "FAIL feature_matrix (--all-features --release; see $d/all.log)" ;;
        *) echo "FAIL feature_matrix (--features $n; see $d/$n.log)" ;;
      esac
      tail -20 "$d/$n.log"
      return 1
    fi
  done
  echo "pass feature_matrix ($((${#feats[@]} + 2)) configurations: --no-default-features, ${#feats[@]} individual features, --all-features --release)"
}

run_mp_wal_crash() {
  local d=$out/run/mp_wal_crash
  mkdir -p "$d"
  "$bin" mp-wal-crash --dir "$d" > "$d/rust.out" 2>&1 || {
    echo "FAIL mp_wal_crash (Rust phase failed)"
    tail -20 "$d/rust.out"
    return 1
  }
  local expected c_crash
  expected=$(cat "$d/crash_count.txt")
  c_crash=$("$cshell" -batch -noheader "$d/crash.db" "PRAGMA integrity_check; SELECT count(*) FROM c;") || {
    echo "FAIL mp_wal_crash (C sqlite3 failed on crash.db)"
    return 1
  }
  if [ "$c_crash" != "$(printf 'ok\n%s' "$expected")" ]; then
    echo "FAIL mp_wal_crash (C parity on crash.db: got [$c_crash], expected [ok / $expected])"
    return 1
  fi
  # (on Linux C is kept out of a file of ours, also after a crash, by a folder in
  # the place of its journal: removed, as the README says, it is C's)
  if [ -d "$d/crash_raw_c.db-journal" ]; then
    if "$cshell" -batch "$d/crash_raw_c.db" "SELECT count(*) FROM c;" > /dev/null 2>&1; then
      echo "FAIL mp_wal_crash (C was not kept out of crash_raw_c.db)"
      return 1
    fi
    rmdir "$d/crash_raw_c.db-journal"
  fi
  # C recovers uncheckpointed crashed WAL FIRST from crash_raw_c.db, then checks integrity and row contiguity
  local raw_c
  raw_c=$("$cshell" -batch -noheader "$d/crash_raw_c.db" \
    "PRAGMA integrity_check; SELECT count(*), min(seq), max(seq), count(*) = max(seq) FROM c WHERE round = 1;") || {
    echo "FAIL mp_wal_crash (C sqlite3 failed recovering crash_raw_c.db)"
    return 1
  }
  if ! echo "$raw_c" | grep -q '^ok$' || ! echo "$raw_c" | grep -qE '^[0-9]+\|1\|[0-9]+\|1$'; then
    echo "FAIL mp_wal_crash (C recovery of uncheckpointed WAL mismatch: $raw_c)"
    return 1
  fi
  echo "pass mp_wal_crash ($(tr -s ' ' < "$d/rust.out"), C recovery of live SIGKILL WAL ok)"
}

# C and ox-sqlite on one file at the same time, by std's lock and by fcntl's
run_c_beside() {
  local d=$out/run/c_beside f
  for f in std fcntl; do
    mkdir -p "$d/$f"
    "$([ $f = std ] && echo "$bin" || echo "$bin_fcntl")" c-beside --dir "$d/$f" --c-shell "$cshell" > "$d/$f.out" 2>&1 || {
      echo "FAIL c_beside ($f)"
      tail -20 "$d/$f.out"
      return 1
    }
  done
  echo "pass c_beside ($(cat "$d/std.out"); $(cat "$d/fcntl.out"))"
}

run_c_interop() {
  local d=$out/run/c_interop
  mkdir -p "$d"
  "$bin" c-interop --dir "$d" --c-shell "$cshell" > "$d/rust.out" 2>&1 || {
    echo "FAIL c_interop"
    tail -20 "$d/rust.out"
    return 1
  }
  echo "pass c_interop ($(cat "$d/rust.out"))"
}

run_oom_ioerr() {
  local d=$out/run/oom_ioerr
  mkdir -p "$d"
  "$bin" oom-ioerr --dir "$d" > "$d/rust.out" 2>&1 || {
    echo "FAIL oom_ioerr"
    tail -20 "$d/rust.out"
    return 1
  }
  echo "pass oom_ioerr ($(cat "$d/rust.out"))"
}

run_fuzzcheck_deep() {
  local d=$out/fuzzcheck
  mkdir -p "$d"
  local reuse=""
  if [ -n "${SAFE_EXT_FUZZCHECK_DIR:-}" ] && [ -x "$SAFE_EXT_FUZZCHECK_DIR/fuzzcheck" ] && [ -x "$SAFE_EXT_FUZZCHECK_DIR/fuzzcheck.c" ]; then
    cp "$SAFE_EXT_FUZZCHECK_DIR/fuzzcheck" "$d/fuzzcheck"
    cp "$SAFE_EXT_FUZZCHECK_DIR/fuzzcheck.c" "$d/fuzzcheck.c"
    reuse=1
  fi
  FUZZCHECK_DEEP=1 FUZZCHECK_REUSE=$reuse FUZZCHECK_OUT="$d" \
    libs/sqlite/suites/fuzzcheck.sh > "$d/deep.log" 2>&1 || {
    echo "FAIL fuzzcheck_deep (see $d/deep.log)"
    tail -20 "$d/deep.log"
    return 1
  }
  grep -q '== SAME' "$d/deep.log" || {
    echo "FAIL fuzzcheck_deep (did not report SAME; see $d/deep.log)"
    tail -20 "$d/deep.log"
    return 1
  }
  local summary
  summary=$(grep '^C and Rust:' "$d/deep.log" | tail -1)
  echo "pass fuzzcheck_deep ($summary)"
}

# what needs no runner starts now
group fuzzcheck_deep run_fuzzcheck_deep
group dbfuzz_build run_dbfuzz
group feature_matrix run_feature_matrix

# Build C reference sqlite3 shell + stage & build libs/sqlite/tests/ext binary.
# (with SQLite's own file access, `unix`, as programs have it: the crates'
# options name `unix-excl`, which is another program's only by its choice)
"$cc" -O2 -march=x86-64 -w "-I$a" $SQLITE_CRATE_OPTIONS -USQLITE_DEFAULT_UNIX_VFS "$a/sqlite3.c" "$a/shell.c" -lpthread -ldl -lm \
  -o "$out/bin/sqlite3.c" > "$out/c_shell.log" 2>&1 &
cpid=$!

cp libs/sqlite/tests/ext/src/main.rs "$out/runner/src/main.rs"
sed "s|@CRATE_PATH@|$crate|g" libs/sqlite/tests/ext/Cargo.toml > "$out/runner/Cargo.toml"
(
  export CC=/bin/false CXX=/bin/false CARGO_TARGET_DIR="$out/target"
  cd "$out/runner" && cargo build --release $CARGO_OFFLINE --quiet --features byte_range_locks &&
    cp "$CARGO_TARGET_DIR/release/safe_ext" "$out/bin/safe_ext_fcntl" && cargo build --release $CARGO_OFFLINE --quiet
) > "$out/runner_build.log" 2>&1 || {
  wait $cpid 2>/dev/null || true
  echo "FAIL safe_ext (runner cargo build failed; see $out/runner_build.log)"
  tail -30 "$out/runner_build.log"
  kill $(jobs -p) 2>/dev/null
  exit 1
}
wait $cpid || { echo "FAIL safe_ext (C shell compile failed; see $out/c_shell.log)"; tail -20 "$out/c_shell.log"; kill $(jobs -p) 2>/dev/null; exit 1; }

bin=$out/target/release/safe_ext
bin_fcntl=$out/bin/safe_ext_fcntl
cshell=$out/bin/sqlite3.c

run_dbfuzz_api() {
  local d=$r/dbfuzz
  mkdir -p "$d"
  "$bin" dbfuzz-api --corpus "$t"/test/fuzzdata*.db "$t/test/dbfuzz2-seed1.db" > "$d/api.out" 2>&1 || {
    echo "FAIL dbfuzz (public API phase)"
    tail -20 "$d/api.out"
    return 1
  }
}

# what needs the runner, at once
group mp_wal_crash run_mp_wal_crash
group c_interop run_c_interop
group c_beside run_c_beside
group oom_ioerr run_oom_ioerr
group dbfuzz_api run_dbfuzz_api
wait

# the report, in a fixed order
fail=0
report() {   # NAME: its result, pass or fail
  cat "$r/$1.result"
  [ "$(cat "$r/$1.rc" 2>/dev/null)" = 0 ]
}
report mp_wal_crash || fail=$((fail + 1))
report c_interop || fail=$((fail + 1))
report c_beside || fail=$((fail + 1))
if [ "$(cat "$r/dbfuzz_api.rc")" = 0 ] && [ "$(cat "$r/dbfuzz_build.rc")" = 0 ]; then
  echo "pass dbfuzz (API + safe translated dbfuzz($(ls "$t"/test/fuzzdata*.db | wc -l) DBs) & dbfuzz2 match C)"
else
  cat "$r/dbfuzz_api.result" "$r/dbfuzz_build.result"
  fail=$((fail + 1))
fi
report oom_ioerr || fail=$((fail + 1))
report fuzzcheck_deep || fail=$((fail + 1))
report feature_matrix || fail=$((fail + 1))

echo "== $((7 - fail)) passed, $fail failed"
[ "$fail" -eq 0 ]
