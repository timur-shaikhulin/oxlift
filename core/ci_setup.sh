#!/bin/bash
# A machine for the gates without the translator (docs/ci-gates.md): GitHub's
# ubuntu-24.04 runner, or any Ubuntu 24.04 x86-64. The system's packages
# (the language module's CI_PACKAGES, lang/LANG/module.py: the compiler of the
# builds the translations are compared with; zstd for the datasets) and
# Rust at toolchain.lock's versions: rustc, the crates' minimum, and a
# target the crates refuse.
# The datasets come from the repository (data/, libs/LIB/prepare.sh).
set -euo pipefail
cd "$(dirname "$0")/.."
. ./toolchain.lock
SUDO=; [ "$(id -u)" = 0 ] || SUDO="sudo -E"     # (root, as in an image's build: no sudo)
echo "== 1. system packages" >&2
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_MODE=l
$SUDO apt-get update -q >&2
pkgs=$(python3 -c 'import sys; sys.path.insert(0, "core"); import langs; print(" ".join(p for m in langs.modules() for p in m.CI_PACKAGES))')
# shellcheck disable=SC2086
$SUDO apt-get install -y -q build-essential zlib1g-dev zstd python3-yaml $pkgs >&2
echo "== 2. rustc $RUSTC_VERSION, $RUST_MIN_VERSION" >&2
command -v rustup > /dev/null || { curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >&2; . "$HOME/.cargo/env"; }
rustup toolchain install "$RUSTC_VERSION" --profile minimal >&2
rustup default "$RUSTC_VERSION" >&2
rustup toolchain install "$RUST_MIN_VERSION" --profile minimal >&2
rustup target add "$OTHER_TARGET" --toolchain "$RUSTC_VERSION" >&2
