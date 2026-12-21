#!/bin/bash
# The programs that share one translation of SQLite: the
# shell, speedtest1 and sqllogictest's driver translated together with
# sqlite3.c once, as one program (libs/sqlite/tests/progs/progs.c runs the one named by
# the name it was started under), instead of SQLite translated with each.
# SQLite's options are the crate's (libs/sqlite/options, with the safe engine's
# section), the shell's own features that SQLite's shell
# scripts need (percentile, .recover's dbpage, ...) and SQLITE_NO_SYNC
# (sqllogictest's); the C builds they are compared with use the same. Fuzzcheck and testfixture keep builds
# of their own (their options are SQLite's fuzzing and test configurations).
# Makes in PROGS_OUT (default build/progs): progs (the translation),
# progs.c (the C build, -O0), progs.O2 (C at -O2, speedtest1's reference),
# and the programs by their old names, hard links to these, for the scripts:
#   shell/sqlite3, shell/sqlite3.c        (libs/sqlite/suites/shell.sh: SQLITE_OUT)
#   speed/speedtest1{,.c,.O2}             (libs/sqlite/suites/speed.sh: SPEED_OUT, SPEED_REUSE=1)
#   slt/sqllogictest{,.c}                 (libs/sqlite/suites/slt.sh: SLT_OUT, SLT_REUSE=1)
# OXLIFT_CHECK_ONLY=1: translated and checked by the compiler's front end
# only (no programs).
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
out=$(realpath -m "${PROGS_OUT:-build/progs}")
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
t=$WORK/sqlite/sqlite-src-$SQLITE_VERSION
tree=$WORK/sqlite/slt/${SLT_CHECKIN:0:10}
[ -f "$a/sqlite3.c" ] && [ -f "$t/test/speedtest1.c" ] || { echo "fetch first: core/fetch.sh"; exit 2; }
[ "$(cat "$tree/manifest.uuid" 2>/dev/null)" = "$SLT_CHECKIN" ] || { echo "fetch first: libs/sqlite/suites/slt.sh"; exit 2; }
rm -rf "$out"; mkdir -p "$out/units/driver"
u=$out/units
cp "$tree"/src/{sqllogictest.c,sqllogictest.h,md5.c,slt_sqlite.c,slt_odbc3.c} "$u/driver/"
printf '#define main oxlift_shell_main\n#include "%s/shell.c"\n' "$a" > "$u/shell_main.c"
printf '#define main oxlift_speedtest1_main\n#include "%s/test/speedtest1.c"\n' "$t" > "$u/speedtest1_main.c"
printf '#define main oxlift_sqllogictest_main\n#include "driver/sqllogictest.c"\n' > "$u/sqllogictest_main.c"
src=("$a/sqlite3.c" "$u/shell_main.c" "$u/speedtest1_main.c" "$u/sqllogictest_main.c" "$u/driver/md5.c" libs/sqlite/tests/progs/progs.c)
# (only what SQLite's shell scripts need beyond the crate's options: the
# percentile function, and the dbpage table .recover reads; the others the
# shell used to enable, explain comments above all, slow every statement)
shell=(-DSQLITE_ENABLE_PERCENTILE -DSQLITE_ENABLE_DBPAGE_VTAB)
opt=(-w "-I$a" "-I$u" -DSQLITE_NO_SYNC=1 -DOMIT_ODBC=1 $SQLITE_CRATE_OPTIONS "${shell[@]}")
if [ -z "${OXLIFT_CHECK_ONLY:-}" ]; then
  # C at -O2, speedtest1's reference, while the translation is made
  "$CLANG_C" -O2 $CXXFLAGS_FIXED "${opt[@]}" "${src[@]}" -lm -o "$out/progs.O2" > "$out/O2.log" 2>&1 & o2=$!
fi
./oxlift c -o "$out" --name progs --c -l m --rules sqlite "${src[@]}" -- "${opt[@]}" || exit $?
[ -n "${OXLIFT_CHECK_ONLY:-}" ] && exit 0
wait $o2 || { echo "error: the C -O2 build failed (see $out/O2.log)"; exit 1; }
mkdir -p "$out/shell" "$out/speed" "$out/slt"
# (hard links: the scripts resolve symbolic ones, and the name picks the program)
ln "$out/progs" "$out/shell/sqlite3";          ln "$out/progs.c" "$out/shell/sqlite3.c"
ln "$out/progs" "$out/speed/speedtest1";       ln "$out/progs.c" "$out/speed/speedtest1.c"
ln "$out/progs.O2" "$out/speed/speedtest1.O2"
ln "$out/progs" "$out/slt/sqllogictest";       ln "$out/progs.c" "$out/slt/sqllogictest.c"
echo "== built: $out (shell, speed, slt)"
