#!/bin/bash
# The library's crates and its platform checks as its repository would hold
# them, made inside the image `gates`: what .github/workflows/gates.yml takes
# to the other platforms.
#
#   images/crates.sh OUT
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(realpath -m "$1")
export OXLIFT_CARGO_OFFLINE=
. core/env.sh
./oxlift fetch
mkdir -p "$out/docs"
cp "$LIB_DIR/oxlift.toml" "$out/"
OXLIFT_TOML=$out/oxlift.toml ./oxlift library -o "$out"
# (the READMEs are the repository's own there, written by hand: the crates'
# documentation stands for them, at the places the manifests name)
python3 core/repo.py fill "$LIB_DOCS" "$out/README.md"
python3 core/repo.py fill "$LIB_DOCS2" "$out/docs/$LIB_CRATE2.md"
