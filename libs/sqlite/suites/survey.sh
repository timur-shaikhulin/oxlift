#!/bin/bash
# The measurements behind docs/api.md, reproducible: what sqlite3.h and
# sqlite3.c tell an API generator (objects, result codes, names). Text-level
# prototypes of the API's facts and of its generator, and the baseline the
# API's lock tracks (agreement with rusqlite's names). Output: build/api_survey
# (API_SURVEY_OUT): survey.txt, flow.txt, names.txt (C name -> Rust path),
# names.out (counts, the comparison). RUSQLITE_SRC: rusqlite's src directory
# for the comparison (default: the rusqlite crate's, $WORK/crates, if there).
set -euo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
a=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
O=${API_SURVEY_OUT:-build/api_survey}
mkdir -p "$O"
features=$SQLITE_CRATE_OPTIONS
echo "$a/sqlite3.h" > "$O/header.path"
# shellcheck disable=SC2086
"$CLANG_C" $features -fsyntax-only -Xclang -ast-dump=json -w "$a/sqlite3.h" > "$O/ast.json"
$PY -I libs/sqlite/suites/survey/survey.py "$O" > "$O/survey.txt"
$PY -I libs/sqlite/suites/survey/flow.py "$O" "$a/sqlite3.c" > "$O/flow.txt"
r=${RUSQLITE_SRC:-$WORK/crates/rusqlite-$RUSQLITE_VERSION/src}
[ -d "$r" ] || r=
# shellcheck disable=SC2086
$PY -I libs/sqlite/suites/survey/names.py "$O" $r > "$O/names.out"
head -3 "$O/survey.txt"
sed -n 2p "$O/flow.txt"
grep -E '^in the idiomatic layer|same name' "$O/names.out"
