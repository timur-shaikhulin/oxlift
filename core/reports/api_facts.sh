#!/bin/bash
# The API's pointer facts (core/reports/api_facts.py).
#   core/reports/api_facts.sh           the report: FACTS_OUT/report.md, lock.txt
#   core/reports/api_facts.sh --check   also: the lock equals the committed one
#                                (LIB_LOCKS/api-facts.txt;
#                                part of gate `api`)
#   core/reports/api_facts.sh --write   also: the lock, and the report into
#                                docs/api-facts.md (below "## Summary")
# Needs the safe crate's api.json: FACTS_CRATE (default build/gates/latest/crate/LIB_CRATE).
set -uo pipefail
cd "$(dirname "$0")/../.."
. core/env.sh
crate=${FACTS_CRATE:-build/gates/latest/crate/$LIB_CRATE}
out=${FACTS_OUT:-build/api_facts}; mkdir -p "$out"
lock=$LIB_LOCKS/api-facts.txt
doc=${LIB_REPORT_DOCS:-docs}/api-facts.md
[ -f "$crate/api.json" ] || { echo "error: no api.json in $crate (run ./oxlift crate)"; exit 2; }
python3 core/reports/api_facts.py "$crate/api.json" "$out/lock.txt" > "$out/report.md" || exit 1
sed -n '1,/^$/p' "$out/report.md"
case "${1:-}" in
  --write)
    cp "$out/lock.txt" "$lock"
    { sed -n '1,/^## Summary$/p' "$doc"; echo; cat "$out/report.md"; } > "$out/doc.md" && cp "$out/doc.md" "$doc"
    echo "== wrote $lock and $doc" ;;
  --check)
    if diff -u "$lock" "$out/lock.txt" > "$out/lock.diff"; then
      echo "== pass: the API's pointer facts are the committed ones ($(grep -vc 'missing=' "$lock") of $(wc -l < "$lock") complete)"
    else
      echo "== FAIL: the pointer facts differ from $lock (core/reports/api_facts.sh --write commits a change that is meant):"
      grep '^[-+][a-z]' "$out/lock.diff" | head -40
      exit 1
    fi ;;
esac
