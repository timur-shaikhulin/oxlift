#!/bin/bash
# SQLite's inputs that are not in this repository (core/fetch.sh runs
# this), fetched once into $WORK and checked against lib.sh:
#   $WORK/sqlite/sqlite-amalgamation-VERSION, sqlite-src-VERSION
#       SQLite's release (its zips' SHA3-256 as sqlite.org lists them)
#   $WORK/sqlite/slt/CHECKIN
#       sqllogictest at SLT_CHECKIN: the archive the other platforms' checks
#       take too (lib.sh, lib_platform_data), or, where it cannot be had, a
#       clone of its Fossil repository
#   $WORK/crates/rusqlite-VERSION
#       rusqlite's source, for its test suite (gates rusqlite_api, api_ux;
#       its .crate's SHA-256 as the crates.io index lists it)
# What is already there is checked, not fetched again. A server that does not
# answer is asked again for some minutes.
set -euo pipefail
cd "$(dirname "$0")/../.."
. core/env.sh
dir=$WORK/sqlite
mkdir -p "$dir" "$WORK/crates"
get() {   # url, file: whole, or not there
  curl -sSfL -A "oxlift-setup" --connect-timeout 20 --retry 6 --retry-all-errors --retry-max-time 300 -o "$2.part" "$1" &&
    mv "$2.part" "$2"
}
zip() {   # name, sha3
  [ -d "$dir/${1%.zip}" ] && return
  # (a zip already here, a cache's, is taken when its sum is the pinned one)
  [ -f "$dir/$1" ] && [ "$(openssl dgst -sha3-256 -r "$dir/$1" | cut -d' ' -f1)" = "$2" ] ||
    get "$SQLITE_URL/$1" "$dir/$1"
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
tree=$dir/slt/${SLT_CHECKIN:0:10}
if [ ! -f "$tree/src/sqllogictest.c" ]; then
  mkdir -p "$dir/slt"
  tmp=$(mktemp -d "$dir/slt/new.XXXXXX")     # (moved to its place when it is whole)
  read -r _ url sum < <(lib_platform_data | grep '^sqllogictest ')
  if get "$url" "$tmp/slt.tar.xz" && echo "${sum#sha256:}  $tmp/slt.tar.xz" | sha256sum -c --quiet; then
    mkdir "$tmp/tree" && tar xJf "$tmp/slt.tar.xz" -C "$tmp/tree"
    # (the sum is of this check-in's tree)
    echo "$SLT_CHECKIN" > "$tmp/tree/manifest.uuid"
  else
    echo "fetch.sh: no archive of sqllogictest: from its Fossil repository" >&2
    command -v fossil > /dev/null || { echo "fetch.sh: no fossil (core/bootstrap.sh installs it)" >&2; exit 2; }
    for n in 1 2 3 4 5; do
      rm -rf "$tmp/slt.fossil" "$tmp/tree"
      fossil clone https://sqlite.org/sqllogictest "$tmp/slt.fossil" > /dev/null && break
      [ $n = 5 ] && { echo "fetch.sh: sqllogictest cannot be cloned" >&2; exit 1; }
      sleep $((n * 20))
    done
    mkdir "$tmp/tree" && (cd "$tmp/tree" && fossil open "$tmp/slt.fossil" "$SLT_CHECKIN" > /dev/null)
  fi
  rm -rf "$tree" && mv "$tmp/tree" "$tree" && rm -rf "$tmp"
fi
[ "$(cat "$tree/manifest.uuid")" = "$SLT_CHECKIN" ] || { echo "fetch.sh: $tree is not $SLT_CHECKIN" >&2; exit 1; }
src=$WORK/crates/rusqlite-$RUSQLITE_VERSION
if [ ! -f "$src/Cargo.toml" ]; then
  tmp=$(mktemp -d)
  get "https://static.crates.io/crates/rusqlite/rusqlite-$RUSQLITE_VERSION.crate" "$tmp/r.crate"
  echo "$RUSQLITE_SHA256  $tmp/r.crate" | sha256sum -c --quiet || { echo "fetch.sh: rusqlite: checksum" >&2; exit 1; }
  tar xzf "$tmp/r.crate" -C "$WORK/crates"; rm -rf "$tmp"
fi
echo "== fetched and checked: SQLite $SQLITE_VERSION, sqllogictest ${SLT_CHECKIN:0:10}, rusqlite $RUSQLITE_VERSION"
