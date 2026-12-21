#!/bin/bash
# The C module's toolchain (core/bootstrap.sh runs this): CMake (LLVM needs
# a newer one than the distribution's), LLVM + ClangIR with oxlift's
# branch (CIRGen info, cir-rust: lang/c/llvm/setup.sh), bindgen. Takes
# about 1 h on 8 cores (LLVM). Safe to re-run: finished steps are skipped.
set -euo pipefail
here=$(cd "$(dirname "$0")/../.." && pwd)
. "$here/core/env.sh"
echo "== C: CMake $CMAKE_VERSION"
if [ ! -x "$CMAKE_DIR/cmake" ]; then
  tmp=$(mktemp -d)
  base=https://github.com/Kitware/CMake/releases/download/v$CMAKE_VERSION
  curl -sSfL -o "$tmp/cmake.tar.gz" "$base/cmake-$CMAKE_VERSION-linux-x86_64.tar.gz"
  curl -sSfL -o "$tmp/sums.txt" "$base/cmake-$CMAKE_VERSION-SHA-256.txt"
  (cd "$tmp" && grep "linux-x86_64.tar.gz" sums.txt | sed "s/cmake-$CMAKE_VERSION-linux-x86_64.tar.gz/cmake.tar.gz/" | sha256sum -c -)
  mkdir -p "$LLVM_ROOT/tools" && tar -xzf "$tmp/cmake.tar.gz" -C "$LLVM_ROOT/tools" && rm -rf "$tmp"
  . "$here/core/env.sh"
fi
cmake --version | head -1
echo "== C: LLVM + ClangIR (long)"
"$here/lang/c/llvm/setup.sh"
echo "== C: bindgen-cli $BINDGEN_VERSION (a library's constants from its header; the pinned LLVM's libclang)"
[ -x "$BINDGEN" ] || cargo install bindgen-cli --version "$BINDGEN_VERSION" --locked --root "$(dirname "$(dirname "$BINDGEN")")"
