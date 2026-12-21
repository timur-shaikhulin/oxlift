#!/bin/bash
# A Rust application's SQLite work (tests/bench/rusqlite: insert, index,
# lookup, aggregate, json, update, fts, integrity, on a file in WAL mode),
# timed on ox-rusqlite and on rusqlite over SQLite's C.
# The C is this SQLite release built by the pinned clang at -O2 with the
# crates' options (options), linked statically under rusqlite
# RUSQLITE_VERSION; both programs are the same source. Each phase prints a
# checksum of its results: they must be the same in both.
#   APP_CRATE   the folder of the generated crates (ox-rusqlite in it;
#               default build/gates/latest/crate)
#   APP_OUT     the work folder (default build/app)
#   APP_RUNS    runs of each, in turns (default 5); APP_CPU the core (2)
# Output: APP_OUT/app.txt, a line a phase and the total: the medians of
# both, the ratio; exit 1 if a checksum differs.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
crate=$(realpath -m "${APP_CRATE:-build/gates/latest/crate}")
out=$(realpath -m "${APP_OUT:-build/app}")
runs=${APP_RUNS:-5} cpu=${APP_CPU:-2}
[ -f "$crate/ox-rusqlite/Cargo.toml" ] || { echo "app.sh: no ox-rusqlite in $crate (./oxlift crate)"; exit 2; }
mkdir -p "$out/lib" "$out/c/src" "$out/ox/src"
"$CLANG_C" -O2 $CXXFLAGS_FIXED $LIB_FLAGS -c "$LIB_SOURCES" -o "$out/lib/sqlite3.o" || exit 1
ar rcs "$out/lib/libsqlite3.a" "$out/lib/sqlite3.o"
for side in c ox; do
  cp "$LIB_DIR/tests/bench/rusqlite/main.rs" "$out/$side/src/main.rs"
  if [ $side = c ]; then dep="rusqlite = { version = \"=$RUSQLITE_VERSION\" }"
  else dep="rusqlite = { package = \"$LIB_CRATE2\", path = \"$crate/$LIB_CRATE2\" }"; fi
  printf '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2024"\n[dependencies]\n%s\n[profile.release]\npanic = "abort"\n' "$dep" > "$out/$side/Cargo.toml"
  ( cd "$out/$side" && SQLITE3_LIB_DIR="$out/lib" SQLITE3_STATIC=1 CARGO_TARGET_DIR="$out/$side/target" \
      cargo build --release $CARGO_OFFLINE --quiet ) > "$out/$side.build.log" 2>&1 ||
    { echo "app.sh: the $side build failed ($out/$side.build.log)"; tail -5 "$out/$side.build.log"; exit 1; }
done
for k in $(seq "$runs"); do        # (in turns: a disturbance slows both alike)
  for side in c ox; do
    taskset -c "$cpu" "$out/$side/target/release/app" "$out/$side.db" > "$out/$side.$k.txt" || { echo "app.sh: $side failed"; exit 1; }
  done
done
python3 - "$out" "$runs" <<'P'
import statistics as st, sys
out, runs = sys.argv[1], int(sys.argv[2])
def load(p):
    return {l.split("\t")[0]: (float(l.split("\t")[1]), l.split("\t")[2].strip()) for l in open(p)}
C = [load(f"{out}/c.{k}.txt") for k in range(1, runs + 1)]
O = [load(f"{out}/ox.{k}.txt") for k in range(1, runs + 1)]
lines, bad, tc, to = [], 0, 0.0, 0.0
for ph in C[0]:
    c = st.median(x[ph][0] for x in C); o = st.median(x[ph][0] for x in O); tc += c; to += o
    same = all(x[ph][1] == C[0][ph][1] for x in C + O)
    bad += not same
    lines.append(f"{ph:10} C {c:7.3f} s  ox {o:7.3f} s  {o / c:5.2f}x{'' if same else '  RESULTS DIFFER'}")
lines.append(f"{'total':10} C {tc:7.3f} s  ox {to:7.3f} s  {to / tc:5.2f}x")
open(f"{out}/app.txt", "w").write("\n".join(lines) + "\n")
print("\n".join(lines))
sys.exit(1 if bad else 0)
P
