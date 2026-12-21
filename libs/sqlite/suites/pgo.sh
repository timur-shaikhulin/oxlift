#!/bin/bash
# speedtest1 with profile-guided optimization, on both
# sides, beside the plain builds: the translation (the programs the gates
# built, PGO_PROGS: their src/ and manifest, built again by cargo with
# rustc's -Cprofile-generate, trained, then -Cprofile-use) and C (SQLite and
# speedtest1 with the crates' options by clang 18, plain and with
# -fprofile-instr-generate/-use: the pinned clang has no profile runtime).
# The training runs speedtest1's test sets other than the measured one
# (main): cte orm fp json star app rtree trigger parsenumber, at --size 30.
# Each PGO build is checked to give its plain build's results first.
#   PGO_PROGS   the gates' programs (default build/gates/latest/safe_progs)
#   PGO_OUT     the work folder (default build/pgo)
#   PGO_RUNS    runs of each, in turns (default 3); PGO_CPU (2); PGO_SIZE (100)
# Needs rustc's llvm-tools (`rustup component add llvm-tools`; core/bootstrap.sh)
# and clang-18 with its profile runtime (libclang-rt-18-dev).
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
progs=$(realpath -m "${PGO_PROGS:-build/gates/latest/safe_progs}")
out=$(realpath -m "${PGO_OUT:-build/pgo}")
runs=${PGO_RUNS:-3} cpu=${PGO_CPU:-2} size=${PGO_SIZE:-100}
t=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
train=(cte orm fp json star app rtree trigger parsenumber)
profdata=$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-profdata
[ -x "$profdata" ] || { echo "pgo.sh: no llvm-profdata in rustc's sysroot (rustup component add llvm-tools)"; exit 2; }
command -v clang-18 > /dev/null || { echo "pgo.sh: no clang-18 (its profile runtime: libclang-rt-18-dev)"; exit 2; }
[ -f "$progs/Cargo.toml" ] || { echo "pgo.sh: no programs in $progs (./oxlift test safe_progs_build)"; exit 2; }
rm -rf "$out"; mkdir -p "$out/rs-gen/prof" "$out/rs-use" "$out/c"
# the translation, instrumented then optimized by its profile
for k in rs-gen rs-use; do cp -r "$progs/src" "$progs/Cargo.toml" "$progs/Cargo.lock" "$out/$k/"; done
name=$(sed -n 's/^name = "\(.*\)"/\1/p' "$progs/Cargo.toml" | head -1)
build() {   # folder, RUSTFLAGS
  ( cd "$out/$1" && RUSTFLAGS="$2" CARGO_TARGET_DIR="$out/$1/target" cargo build --release $CARGO_OFFLINE --quiet ) \
    > "$out/$1.log" 2>&1 || { echo "pgo.sh: the $1 build failed ($out/$1.log)"; exit 1; }
  ln -f "$out/$1/target/release/$name" "$out/$1/speedtest1"     # (the program is speedtest1 by its name)
}
build rs-gen "-Cprofile-generate=$out/rs-gen/prof"
for s in "${train[@]}"; do "$out/rs-gen/speedtest1" --memdb --size 30 --testset "$s" > /dev/null 2>&1; done
"$profdata" merge -o "$out/rs.profdata" "$out/rs-gen/prof" || exit 1
build rs-use "-Cprofile-use=$out/rs.profdata -Cllvm-args=-pgo-warn-missing-function=false"
# C by clang 18, plain and by its profile
copt=(-O2 -march=$TARGET_CPU -w "-I$LIB_SRC" $SQLITE_CRATE_OPTIONS "$LIB_SRC/sqlite3.c" "$t/test/speedtest1.c" -lm)
clang-18 "${copt[@]}" -o "$out/c/plain" || exit 1
clang-18 "${copt[@]}" -fprofile-instr-generate="$out/c/p-%p.profraw" -o "$out/c/gen" || exit 1
for s in "${train[@]}"; do "$out/c/gen" --memdb --size 30 --testset "$s" > /dev/null 2>&1; done
/usr/lib/llvm-18/bin/llvm-profdata merge -o "$out/c.profdata" "$out"/c/p-*.profraw || exit 1
clang-18 "${copt[@]}" -fprofile-instr-use="$out/c.profdata" -Wno-profile-instr-unprofiled -Wno-profile-instr-out-of-date \
  -o "$out/c/pgo" || exit 1
# the same results first (speedtest1's --verify hash of the measured set)
same() { cmp -s <("$1" --memdb --size 10 --verify 2>&1 | grep -v '[0-9]\.[0-9]*s$') <("$2" --memdb --size 10 --verify 2>&1 | grep -v '[0-9]\.[0-9]*s$'); }
same "$progs/speed/speedtest1" "$out/rs-use/speedtest1" || { echo "pgo.sh: the translation's PGO build gives other results"; exit 1; }
same "$out/c/plain" "$out/c/pgo" || { echo "pgo.sh: C's PGO build gives other results"; exit 1; }
total() { taskset -c "$cpu" "$1" --memdb --size "$size" | sed -nE 's/^ +TOTAL\.+ +([0-9.]+)s$/\1/p'; }
for k in $(seq "$runs"); do
  for b in "$progs/speed/speedtest1" "$out/rs-use/speedtest1" "$out/c/plain" "$out/c/pgo"; do total "$b" >> "$out/$(basename "$(dirname "$b")")-$(basename "$b").t"; done
done
med() { sort -n "$1" | awk '{a[NR]=$1} END {print a[int((NR+1)/2)]}'; }
rp=$(med "$out/speed-speedtest1.t") ru=$(med "$out/rs-use-speedtest1.t") cp=$(med "$out/c-plain.t") cu=$(med "$out/c-pgo.t")
awk -v rp="$rp" -v ru="$ru" -v cp="$cp" -v cu="$cu" -v size="$size" -v runs="$runs" 'BEGIN {
  printf "speedtest1 --size %s --memdb, median of %s: the translation %.3fs, with PGO %.3fs (%+.1f%%); C (clang 18) %.3fs, with PGO %.3fs (%+.1f%%); PGO against PGO %.2fx\n",
    size, runs, rp, ru, 100 * (ru / rp - 1), cp, cu, 100 * (cu / cp - 1), ru / cu }' | tee "$out/pgo.txt"
