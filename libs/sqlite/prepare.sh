#!/bin/bash
# The gates' datasets (data/, libs/sqlite/data.sh) checked and unpacked
# where the gates read them, in $WORK: SQLite's sources in sqlite/, the
# sqllogictest check-out in sqlite/slt/, the crates in crates/. Once: a
# second call checks the stamp only. In the generated repository's gates/
# (docs/ci-gates.md); `run` calls it.
set -euo pipefail
cd "$(dirname "$0")/../.."
. core/env.sh
data=$PWD/data
stamp=$WORK/.gates-data
want=$(sha256sum "$data/SHA256SUMS" | cut -c1-16)
[ "$(cat "$stamp" 2>/dev/null)" = "$want" ] && exit 0
echo "== the datasets: checked, unpacked in $WORK" >&2
(cd "$data" && sha256sum -c --quiet SHA256SUMS) || { echo "gates_prepare.sh: data/ does not match SHA256SUMS" >&2; exit 1; }
mkdir -p "$WORK/sqlite" "$WORK/crates"
cp "$data"/sqlite/*.zip "$WORK/sqlite/"
slt=$WORK/sqlite/slt/${SLT_CHECKIN:0:10}
rm -rf "$slt"; mkdir -p "$slt"
cat "$data"/sqllogictest/sqllogictest-*.tar.zst.* | zstd -dc -q | tar -x -C "$slt"
[ "$(cat "$slt/manifest.uuid")" = "$SLT_CHECKIN" ] || { echo "gates_prepare.sh: sqllogictest is not $SLT_CHECKIN" >&2; exit 1; }
# (every file of the check-in by Fossil's manifest: F NAME HASH, SHA1 or SHA3-256)
python3 - "$slt" <<'P'
import hashlib, os, sys
root = sys.argv[1]
n = 0
for line in open(os.path.join(root, "manifest")):
    p = line.split()
    if not p or p[0] != "F":
        continue
    name = p[1].replace("\\s", " ")
    want = p[2]
    data = open(os.path.join(root, name), "rb").read()
    got = (hashlib.sha1 if len(want) == 40 else hashlib.sha3_256)(data).hexdigest()
    if got != want:
        sys.exit(f"gates_prepare.sh: sqllogictest {name}: not the check-in's")
    n += 1
print(f"sqllogictest: {n} files as the check-in's manifest", file=sys.stderr)
P
for c in "$data"/crates/*.crate; do
  tar -xzf "$c" -C "$WORK/crates"
done
core/fetch.sh >&2     # (each checked again, nothing fetched: the zips' SHA3 as sqlite.org lists them, unpacked)
echo "$want" > "$stamp"
