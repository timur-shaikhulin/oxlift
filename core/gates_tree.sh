#!/bin/bash
# The generated repository's gates/ (docs/ci-gates.md): everything its full
# gates need, without the translator.
# Usage: core/gates_tree.sh STORE OUT
#   STORE  the translation store of a passing `core/gates.py --record STORE`
#          made by the translator's HEAD (LANG_SRC) from the same translation inputs
#          as this repository's HEAD (core/tstore.py INPUTS: the same
#          commit, or a later one that changed nothing the translation
#          reads), neither with uncommitted changes (its STORE.json says so;
#          GATES_DIRTY=1: the working tree's files and any store, for trying
#          it here)
#   OUT    made anew:
#     run, README.md        the one command, and what it runs
#     oxlift core/ lang/ libs/DEFAULT libs/LIB/ docs/ci-gates.md
#     toolchain.lock LICENSE-* NOTICE
#                           the gates' sources as here (not the translator's:
#                           lang/*/llvm, lang/*/rules, the library's rules; of libs/, the run's library)
#     translations/         STORE (core/tstore.py)
#     data/                 the datasets (libs/LIB/data.sh; GATES_DATA=DIR:
#                           one made before)
set -euo pipefail
cd "$(dirname "$0")/.."
. core/env.sh
store=$(realpath "$1"); out=$(realpath -m "$2")
[ -f "$store/STORE.json" ] || { echo "gates_tree.sh: $store is no translation store" >&2; exit 1; }
if [ "${GATES_DIRTY:-0}" != 1 ]; then
  python3 - "$store/STORE.json" "$(git rev-parse HEAD)" "$(git -C "$LANG_SRC" rev-parse HEAD)" <<'P' || exit 1
import json, sys
sys.path.insert(0, "core")
import tstore
s = json.load(open(sys.argv[1]))
bad = []
same = s["oxlift"] == sys.argv[2] or s.get("inputs") == tstore.inputs(".")
if not same or s["oxlift_changes"]:
    bad.append(f"made from oxlift {s['oxlift'][:10]} with {s['oxlift_changes']} changes; HEAD {sys.argv[2][:10]} "
               "translates other inputs")
if s["translator"] != sys.argv[3] or s["translator_changes"]:
    bad.append(f"made by translator {s['translator'][:10]} with {s['translator_changes']} changes, its HEAD is {sys.argv[3][:10]}")
if bad:
    sys.exit("gates_tree.sh: the store is not this commit's (core/gates.py --record again): " + "; ".join(bad))
P
  [ -z "$(git status --porcelain)" ] || { echo "gates_tree.sh: uncommitted changes here" >&2; exit 1; }
fi
# (NOTICE: core/crate.sh takes the copyright line of the crates' notices from it)
parts=(oxlift core lang libs/DEFAULT "libs/$OXLIFT_LIB" docs/ci-gates.md toolchain.lock LICENSE-MIT LICENSE-APACHE NOTICE)
rm -rf "$out"; mkdir -p "$out"
if [ "${GATES_DIRTY:-0}" = 1 ]; then
  git ls-files -z --cached --others --exclude-standard -- "${parts[@]}" | while IFS= read -r -d '' f; do
    [ -f "$f" ] && install -D -m "$(stat -c %a "$f")" "$f" "$out/$f"
  done
else
  git archive HEAD -- "${parts[@]}" | tar -x -C "$out"
fi
# (not the translator's own: its LLVM branch's patch and setup, the rules,
# which are compiled into it)
rm -rf "$out"/lang/*/llvm "$out"/lang/*/rules "$out/libs/$OXLIFT_LIB"/*.rules.cpp "$out/libs/$OXLIFT_LIB/test"
c=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["oxlift"])' "$store/STORE.json")
l=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["translator"])' "$store/STORE.json")
python3 core/repo.py fill "$LIB_DIR/templates/repo/gates-README.md" "$out/README.md" "OXLIFT_COMMIT=$c" "LLVM_BRANCH_COMMIT=$l"
install -m 755 "$LIB_DIR/templates/repo/gates-run" "$out/run"
cp -r "$store" "$out/translations"
find "$out/translations" -name '*.tmp*' -prune -exec rm -rf {} +
if [ -n "${GATES_DATA:-}" ]; then
  cp -r "$GATES_DATA" "$out/data"
else
  "$LIB_DIR/data.sh" "$out/data" > /dev/null
fi
echo "== $out: $(du -sh "$out" | cut -f1) (translations $(du -sh "$out/translations" | cut -f1), data $(du -sh "$out/data" | cut -f1))"
