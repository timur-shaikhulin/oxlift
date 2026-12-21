#!/bin/bash
# Pure-API SQLite TCL evaluation harness:
# Builds libox_sqlite_tcl.so against ox-sqlite's public API (keeping ox-sqlite
# 100% #![forbid(unsafe_code)]), then drives SQLite's official test/*.test
# suite via /usr/bin/tclsh8.6 + ox_tester_shim.tcl to collect factual
# pure-API pass counts, assertions, and missing testfixture C-hook blockers.
# Output in TCL_EVAL_OUT (default build/safe_tcl_eval); TCL_EVAL_CRATE: the folder
# of the safe crates (ox-sqlite, ox-rusqlite; core/crate.sh).
# Sharded: every script is a job of its own, JOBS at once (default: two
# for each core, as some scripts wait rather than compute); a script gets
# TCL_EVAL_CPU seconds of CPU (default 60).
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
crate=$(realpath -m "${TCL_EVAL_CRATE:-build/gates/latest/crate}")
out=$(realpath -m "${TCL_EVAL_OUT:-build/safe_tcl_eval}")
src=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
tclsh=${TCLSH:-/usr/bin/tclsh8.6}
[ -f "$crate/ox-sqlite/src/lib.rs" ] && [ -f "$crate/ox-rusqlite/src/lib.rs" ] || { echo "error: no safe crates (ox-sqlite, ox-rusqlite) in $crate"; exit 2; }
[ -d "$src/test" ] || { echo "error: fetch first: core/fetch.sh"; exit 2; }
[ -x "$tclsh" ] || { echo "error: no tclsh8.6 at $tclsh"; exit 2; }

rm -rf "$out/ext" "$out/results"
mkdir -p "$out/ext/src" "$out/results" "$out/target"
cp libs/sqlite/tests/tcl_eval/src/lib.rs "$out/ext/src/lib.rs"
cp libs/sqlite/tests/tcl_eval/build.rs "$out/ext/build.rs"
cp libs/sqlite/tests/tcl_eval/ox_tester_shim.tcl "$out/ox_tester_shim.tcl"
sed "s|@CRATE_PATH@|$crate|g" libs/sqlite/tests/tcl_eval/Cargo.toml > "$out/ext/Cargo.toml"

(
  export CC=/bin/false CXX=/bin/false CARGO_TARGET_DIR="$out/target"
  cd "$out/ext" && cargo build --release $CARGO_OFFLINE --quiet
) > "$out/build.log" 2>&1 || {
  echo "FAIL safe_tcl_eval (cargo build failed; see $out/build.log)"
  tail -30 "$out/build.log"
  exit 1
}

so=$out/target/release/libox_sqlite_tcl.so
[ -f "$so" ] || { echo "FAIL safe_tcl_eval: missing $so"; exit 1; }
shim=$(realpath "$out/ox_tester_shim.tcl")

pattern=${1:-}
(cd "$src/test" && find . -maxdepth 1 -name '*.test' | sed 's#^\./##' | sort) | grep -- "$pattern" > "$out/files.txt"

one() {
  local f=$1 k wd rc
  k=${f%.test}
  wd=$(mktemp -d "$out/results/run.XXXXXX")
  (
    cd "$wd" && ulimit -t "${TCL_EVAL_CPU:-60}" &&
      OX_SQLITE_TCL_SO="$so" OX_SQLITE_TEST_SCRIPT="$src/test/$f" \
      exec "$tclsh" - <<TCL
if {[catch {
  set ::argv0 "$src/test/$f"
  set ::argv [list]
  source "$shim"
} err]} {
  puts stderr \$::errorInfo
  exit 2
}
source "$src/test/$f"
TCL
  ) > "$out/results/$k.out" 2>&1
  rc=$?
  rm -rf "$wd"
  echo "$rc" > "$out/results/$k.rc"
}
export -f one; export out src so shim tclsh

xargs -a "$out/files.txt" -P "${JOBS:-$((2 * $(nproc)))}" -L 1 bash -c 'one "$1"' _

python3 - "$out/files.txt" "$out/results" "$out/summary.txt" <<'PY'
import collections, os, re, sys

files_path, res_dir, out_path = sys.argv[1:4]
files = [l.strip() for l in open(files_path) if l.strip()]

total_scripts = len(files)
passed_scripts = []
failed_missing_cmd = collections.Counter()
failed_missing_scripts = []
failed_other = []
total_assertions_passed = 0
total_errors_reported = 0

for f in files:
    k = f[:-5] if f.endswith(".test") else f
    rc_p = os.path.join(res_dir, k + ".rc")
    out_p = os.path.join(res_dir, k + ".out")
    rc = int(open(rc_p).read().strip()) if os.path.exists(rc_p) else -1
    txt = open(out_p, errors="replace").read() if os.path.exists(out_p) else ""

    m = re.search(r"(\d+)\s+errors out of\s+(\d+)\s+tests", txt)
    n_err = int(m.group(1)) if m else None
    n_tests = int(m.group(2)) if m else 0
    m_missing = re.search(r'invalid command name "([^"]+)"', txt)

    if rc == 0 and m and n_err == 0:
        passed_scripts.append((f, n_tests))
        total_assertions_passed += n_tests
    elif m_missing:
        cmd = m_missing.group(1)
        failed_missing_cmd[cmd] += 1
        failed_missing_scripts.append((f, cmd))
        if m and n_err is not None:
            total_assertions_passed += max(0, n_tests - n_err)
    else:
        if m and n_err is not None:
            total_errors_reported += n_err
            total_assertions_passed += max(0, n_tests - n_err)
        tail = [line.strip() for line in txt.splitlines() if line.strip()][-3:]
        failed_other.append((f, rc, n_err, n_tests, " | ".join(tail)))

lines = [
    f"TCL evaluation summary ({total_scripts} official .test files):",
    f"  Passed (0 errors): {len(passed_scripts)} scripts ({total_assertions_passed} total assertions passed)",
    f"  Blocked by missing testfixture-private Tcl commands: {len(failed_missing_scripts)} scripts",
    f"  Other/partial failures: {len(failed_other)} scripts",
    "",
    "Top missing testfixture-private Tcl commands:",
]
for cmd, cnt in failed_missing_cmd.most_common(30):
    lines.append(f"  {cnt:4d}  {cmd}")
lines.append("")
lines.append(f"Sample passing scripts ({len(passed_scripts)}):")
for f, nt in passed_scripts[:40]:
    lines.append(f"  pass {f} ({nt} assertions)")
if len(passed_scripts) > 40:
    lines.append(f"  ... ({len(passed_scripts) - 40} more)")
lines.append("")
lines.append(f"Other/partial failures ({len(failed_other)}):")
for f, rc, ne, nt, tail in failed_other[:80]:
    lines.append(f"  OTHER {f} rc={rc} err={ne}/{nt}: {tail[:160]}")

report = "\n".join(lines) + "\n"
open(out_path, "w").write(report)
print(report, end="")
PY
