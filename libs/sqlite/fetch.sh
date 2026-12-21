#!/bin/bash
# SQLite's inputs that are not in this repository (core/fetch.sh runs
# this), fetched once into $WORK and checked against lib.sh:
#   $WORK/sqlite/sqlite-amalgamation-VERSION, sqlite-src-VERSION
#       SQLite's release (its zips' SHA3-256 as sqlite.org lists them)
#   $WORK/sqlite/slt/CHECKIN
#       sqllogictest at SLT_CHECKIN (its Fossil repository, cloned once)
#   $WORK/crates/rusqlite-VERSION
#       rusqlite's source, for its test suite (gates rusqlite_api, api_ux;
#       its .crate's SHA-256 as the crates.io index lists it)
# What is already there is checked, not fetched again (the generated
# repository's gates/run unpacks its own copies first: prepare.sh).
set -euo pipefail
cd "$(dirname "$0")/../.."
. core/env.sh
dir=$WORK/sqlite
mkdir -p "$dir" "$WORK/crates"
zip() {   # name, sha3
  [ -d "$dir/${1%.zip}" ] && return
  # (a zip already here, a cache's, is taken when its sum is the pinned one)
  [ -f "$dir/$1" ] && [ "$(openssl dgst -sha3-256 -r "$dir/$1" | cut -d' ' -f1)" = "$2" ] ||
    curl -sSfL -A "oxlift-setup" -o "$dir/$1" "$SQLITE_URL/$1"
  [ "$(openssl dgst -sha3-256 -r "$dir/$1" | cut -d' ' -f1)" = "$2" ] || { echo "fetch.sh: $1: checksum mismatch" >&2; exit 1; }
  # (with the files' modes: configure and its helpers are executables)
  python3 -I -c "
import os, sys, zipfile
z = zipfile.ZipFile(sys.argv[1])
for i in z.infolist():
    p = z.extract(i, sys.argv[2])
    if i.external_attr >> 16 & 0o111:
        os.chmod(p, i.external_attr >> 16 & 0o777)" "$dir/$1" "$dir"
}
zip sqlite-amalgamation-$SQLITE_VERSION.zip $SQLITE_AMALGAMATION_SHA3
# (FETCH_ONLY=source, core/library.sh: what is translated, and no more)
[ "${FETCH_ONLY:-}" = source ] && { echo "== fetched and checked: SQLite $SQLITE_VERSION (the amalgamation)"; exit 0; }
if [ -z "$SQLITE_SRC_SHA3" ]; then
  # (a release sources.txt does not list: its sum as sqlite.org's download
  # page lists it today; said, because nothing here vouches for it)
  SQLITE_SRC_SHA3=$(python3 "$LIB_DIR/latest.py" | awk -v z="sqlite-src-$SQLITE_VERSION.zip" '$1 == "tests" && index($2, z) { print $3 }')
  [ -n "$SQLITE_SRC_SHA3" ] || { echo "fetch.sh: SQLite $SQLITE_VERSION's test sources: no sum in libs/sqlite/sources.txt, and sqlite.org lists another release" >&2; exit 1; }
  echo "fetch.sh: sqlite-src-$SQLITE_VERSION.zip: sum taken from sqlite.org's list ($SQLITE_SRC_SHA3): add it to libs/sqlite/sources.txt" >&2
fi
zip sqlite-src-$SQLITE_VERSION.zip $SQLITE_SRC_SHA3
repo=$dir/slt/sqllogictest.fossil
tree=$dir/slt/${SLT_CHECKIN:0:10}
if [ ! -f "$tree/src/sqllogictest.c" ]; then
  command -v fossil > /dev/null || { echo "fetch.sh: no fossil (core/bootstrap.sh installs it)" >&2; exit 2; }
  mkdir -p "$dir/slt"
  [ -f "$repo" ] || fossil clone https://sqlite.org/sqllogictest "$repo" > /dev/null
  mkdir -p "$tree" && (cd "$tree" && fossil open "$repo" "$SLT_CHECKIN" > /dev/null)
fi
[ "$(cat "$tree/manifest.uuid")" = "$SLT_CHECKIN" ] || { echo "fetch.sh: $tree is not $SLT_CHECKIN" >&2; exit 1; }
src=$WORK/crates/rusqlite-$RUSQLITE_VERSION
if [ ! -f "$src/Cargo.toml" ]; then
  tmp=$(mktemp -d)
  curl -sSfL -A "oxlift-setup" -o "$tmp/r.crate" "https://static.crates.io/crates/rusqlite/rusqlite-$RUSQLITE_VERSION.crate"
  echo "$RUSQLITE_SHA256  $tmp/r.crate" | sha256sum -c --quiet || { echo "fetch.sh: rusqlite: checksum" >&2; exit 1; }
  tar xzf "$tmp/r.crate" -C "$WORK/crates"; rm -rf "$tmp"
fi
echo "== fetched and checked: SQLite $SQLITE_VERSION, sqllogictest ${SLT_CHECKIN:0:10}, rusqlite $RUSQLITE_VERSION"
