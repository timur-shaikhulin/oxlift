#!/bin/bash
# Gates of oxlift itself inside its image `gates`, one group a machine: what
# .github/workflows/gates.yml runs for a pull request.
#
#   images/gates.sh GROUP OUT
#
# GROUP: one of `oxlift test --groups`, or `oxlift`: the gates of oxlift
# itself, which are in no library's group (lit, det, examples, the second
# library's crate). OUT gets, when a gate fails, the failed gates' logs and
# expected.diff: what the committed files the gates compare with (examples/,
# the lists of the APIs, the rules' registry) are with this translator, for
# `git apply`, if the change is meant.
set -uo pipefail
cd "$(dirname "$0")/.."
group=$1 out=$2
mkdir -p "$out"
compared=(examples README.md lang/c/rules/core/registry.txt libs/sqlite/tests/crate/sqlite3)
# (cargo may fetch the crates' dependencies: the image holds none)
export OXLIFT_CARGO_OFFLINE=
. core/env.sh
# (the files as committed, to see what a write changes)
was=$(mktemp -d)
cp -r --parents "${compared[@]}" "$was" && git -C "$was" init -q && git -C "$was" add -A

./oxlift fetch || exit 1
if [ "$group" = oxlift ]; then
  # lit is not in the image: LLVM's, at the pinned commit (that folder alone)
  lit=$(mktemp -d)
  git -C "$lit" init -q && git -C "$lit" sparse-checkout set --no-cone /llvm/utils/lit/ &&
    git -C "$lit" fetch -q --depth 1 --filter=blob:none https://github.com/llvm/llvm-project "$LLVM_COMMIT" &&
    git -C "$lit" checkout -q FETCH_HEAD || exit 1
  printf '#!/bin/bash\nexec python3 %q "$@"\n' "$lit/llvm/utils/lit/lit.py" > "$LLVM_BUILD/bin/llvm-lit"
  chmod +x "$LLVM_BUILD/bin/llvm-lit"
  OXLIFT_SKIP_GATES= ./oxlift test lit det examples tinyhash_crate
else
  ./oxlift test --group "$group"
fi
rc=$?
[ $rc = 0 ] && exit 0

G=build/gates/latest
for r in $(grep -ls '^FAIL' "$G"/*.result); do
  n=$(basename "$r" .result)
  [ -f "$G/$n.log" ] || continue       # (not run: a gate it needs failed)
  echo "::group::the end of $n's log"; tail -60 "$G/$n.log"; echo "::endgroup::"
  cp "$r" "$G/$n.log" "$out/"
done
echo "== what the compared files are with this translator"
case $group in
  oxlift) examples/run.sh --write > "$out/write.log" 2>&1
          "$CIR_RUST" --list-rules > lang/c/rules/core/registry.txt 2>> "$out/write.log" ;;
  crate) for r in api-coverage api-facts api-ux; do ./oxlift report $r --write; done > "$out/write.log" 2>&1 ;;
  rusqlite_api) ./oxlift report rusqlite-api --write > "$out/write.log" 2>&1 ;;
esac
cp -r --parents "${compared[@]}" "$was"
git -C "$was" diff > "$out/expected.diff"
if [ -s "$out/expected.diff" ]; then git -C "$was" diff --stat; else echo "the same"; rm -f "$out/expected.diff"; fi
exit $rc
