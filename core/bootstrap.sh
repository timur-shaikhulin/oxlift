#!/bin/bash
# Set up a fresh Ubuntu 24.04 x86-64 machine for oxlift, everything at the
# versions in toolchain.lock: system packages (the shared ones, each
# language's PACKAGES in lang/LANG/module.py, each library's LIB_PACKAGES
# in its lib.sh), rustc, then the language module's toolchain (lang/LANG/setup.sh;
# the longest step, about 1 h on 8 cores for its compiler). The
# libraries' sources come with core/fetch.sh. Work directory:
# $OXLIFT_WORK, default the directory containing this repo. Safe to re-run:
# finished steps are skipped.
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
. "$here/core/env.sh"
echo "== work directory: $WORK"
SUDO=; [ "$(id -u)" = 0 ] || SUDO="sudo -E"     # (root, as in an image's build: no sudo)

echo "== 1. system packages"
pkgs="build-essential git python3 python3-yaml gdb curl zlib1g-dev unzip"
pkgs="$pkgs $(python3 -c 'import sys; sys.path.insert(0, sys.argv[1]); import langs; print(" ".join(p for m in langs.modules() for p in m.PACKAGES))' "$here/core")"
for l in "$here"/libs/*/lib.sh; do
  pkgs="$pkgs $(OXLIFT_LIB=$(basename "$(dirname "$l")") bash -c '. "$1/core/env.sh" && echo "${LIB_PACKAGES:-}"' _ "$here")"
done
# (non-interactive: no package's dialog, e.g. needrestart's, may wait for input)
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=l
$SUDO apt-get update -q
# shellcheck disable=SC2086
$SUDO apt-get install -y -q $pkgs

echo "== 2. rustc $RUSTC_VERSION"
if ! command -v rustup > /dev/null; then
  curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$RUSTC_VERSION"
  . "$HOME/.cargo/env"
fi
rustup toolchain install "$RUSTC_VERSION" --profile minimal --component rustfmt --component llvm-tools   # rustfmt: bindgen's output; llvm-tools: PGO (bench --pgo)
rustup default "$RUSTC_VERSION"
rustup toolchain install "$RUST_MIN_VERSION" --profile minimal   # the crates' minimum (gate crate)
rustup target add "$OTHER_TARGET" --toolchain "$RUSTC_VERSION"     # a target the crates refuse (gate crate)
rustup target add $CRATE_TARGETS --toolchain "$RUSTC_VERSION"      # the targets they build for (gate no_unsafe)

echo "== 3. the translator's toolchain"
for s in "$here"/lang/*/setup.sh; do
  [ -x "$s" ] && "$s"
done

echo "== 4. check"
"$here/core/check_toolchain.sh" || echo "(mismatches above: results may differ from the recorded ones)"
echo "== done. Try: ./oxlift fetch && ./oxlift test --tier smoke"
