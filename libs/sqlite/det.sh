#!/bin/bash
# SQLite's own part of the determinism check (core/determinism.sh): the
# SQLite shell (sqlite3.c + shell.c) translated as a program, with the
# features of SQLite's own configure and the common extensions, into $1
# (nothing built). Sourced settings: core/env.sh.
set -uo pipefail
cd "$(dirname "$0")/../.."
. core/env.sh
features=(-DSQLITE_ENABLE_MATH_FUNCTIONS -DSQLITE_ENABLE_PERCENTILE -DSQLITE_ENABLE_FTS4 -DSQLITE_ENABLE_FTS5
  -DSQLITE_ENABLE_RTREE -DSQLITE_ENABLE_GEOPOLY -DSQLITE_ENABLE_SESSION -DSQLITE_ENABLE_PREUPDATE_HOOK
  -DSQLITE_ENABLE_DBPAGE_VTAB -DSQLITE_ENABLE_DBSTAT_VTAB -DSQLITE_ENABLE_STMTVTAB -DSQLITE_ENABLE_BYTECODE_VTAB
  -DSQLITE_ENABLE_EXPLAIN_COMMENTS -DSQLITE_ENABLE_STAT4 -DSQLITE_SOUNDEX $SQLITE_SAFE_OPTIONS)
exec ./oxlift c -o "$1" --name sqlite3 --c -l m --rules sqlite --no-build "$LIB_SRC/sqlite3.c" "$LIB_SRC/shell.c" \
  -- -w "-I$LIB_SRC" "${features[@]}"
