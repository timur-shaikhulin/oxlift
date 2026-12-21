#!/bin/bash
# The gates' datasets, for the generated repository's gates/data
# (docs/ci-gates.md): every input of the gates that is not generated, as
# its origin publishes it, with its hash and licence (DATA.md, SHA256SUMS);
# libs/sqlite/prepare.sh unpacks them where the gates read them.
#   sqlite/     SQLite's release zips (amalgamation, sources): public domain
#   sqllogictest/  the suite at SLT_CHECKIN (its check-out with Fossil's
#               manifest, without Fossil's own files), as zstd chunks under
#               45 MB (GitHub refuses files over 100 MB)
#   crates/     rusqlite's .crate file, as crates.io serves it (its sum:
#               toolchain.lock)
# Usage: libs/sqlite/data.sh OUT (made anew). Reads $WORK as core/fetch.sh
# leaves it (everything fetched and checked).
set -euo pipefail
cd "$(dirname "$0")/../.."
. core/env.sh
out=$(realpath -m "$1")
rm -rf "$out"; mkdir -p "$out/sqlite" "$out/sqllogictest" "$out/crates"
for z in sqlite-amalgamation-$SQLITE_VERSION.zip sqlite-src-$SQLITE_VERSION.zip; do
  [ -f "$WORK/sqlite/$z" ] || { echo "gates_data.sh: no $WORK/sqlite/$z (core/fetch.sh)" >&2; exit 1; }
  cp "$WORK/sqlite/$z" "$out/sqlite/"
done
[ "$(openssl dgst -sha3-256 -r "$out/sqlite/sqlite-amalgamation-$SQLITE_VERSION.zip" | cut -d' ' -f1)" = "$SQLITE_AMALGAMATION_SHA3" ]
[ "$(openssl dgst -sha3-256 -r "$out/sqlite/sqlite-src-$SQLITE_VERSION.zip" | cut -d' ' -f1)" = "$SQLITE_SRC_SHA3" ]
slt=$WORK/sqlite/slt/${SLT_CHECKIN:0:10}
[ "$(cat "$slt/manifest.uuid")" = "$SLT_CHECKIN" ] || { echo "gates_data.sh: $slt is not $SLT_CHECKIN" >&2; exit 1; }
# (sorted, owners and times fixed: the same check-in makes the same bytes)
tar -C "$slt" --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 --exclude=.fslckout --exclude=_FOSSIL_ \
    -cf - . | zstd -19 -T0 -q | split -b 45M -d -a 2 - "$out/sqllogictest/sqllogictest-${SLT_CHECKIN:0:10}.tar.zst."
fetch() {   # crate version sha256
  local f=$out/crates/$1-$2.crate
  curl -sSfL -A "oxlift-setup" -o "$f" "https://static.crates.io/crates/$1/$1-$2.crate"
  echo "$3  $f" | sha256sum -c --quiet || { echo "gates_data.sh: $1 $2: checksum" >&2; exit 1; }
}
fetch rusqlite "$RUSQLITE_VERSION" "$RUSQLITE_SHA256"
(cd "$out" && find sqlite sqllogictest crates -type f | sort | xargs sha256sum > SHA256SUMS)
python3 core/repo.py fill libs/sqlite/templates/repo/gates-DATA.md "$out/DATA.md" "SLT_CHECKIN_SHORT=${SLT_CHECKIN:0:10}"
echo "== $out: $(du -sh "$out" | cut -f1)"
