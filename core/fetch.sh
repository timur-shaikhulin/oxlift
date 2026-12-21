#!/bin/bash
# The libraries' inputs that are not in this repository, fetched once into
# $WORK and checked: each library's libs/LIB/fetch.sh, if it has one (its
# lib.sh names what and their sums). What is already there is checked,
# not fetched again.
set -euo pipefail
cd "$(dirname "$0")/.."
for f in libs/*/fetch.sh; do
  [ -x "$f" ] || continue
  OXLIFT_LIB=$(basename "$(dirname "$f")") "$f"
done
