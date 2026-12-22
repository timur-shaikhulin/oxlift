#!/bin/bash
# Fetch and build the pinned toolchain from toolchain.lock: LLVM with ClangIR,
# oxlift's clang patch (ClangIR fixes, CIRGen source info, the cir-rust
# translator; branch oxlift-rust).
# Usage: lang/c/llvm/setup.sh   (into $OXLIFT_WORK/llvm, default: the repo's
# parent dir: sources llvm-latest, build build-latest; core/env.sh)
# An existing checkout that already holds the patch (a development
# checkout of the branch) is left as it is and only built.
# Reads toolchain.lock (LLVM_*, CMAKE_VERSION), lang/c/llvm/ and the
# *.rules.cpp files, and nothing else of oxlift: images/context.sh gives an
# image's build only these. OXLIFT_COMPILER_LAUNCHER: a compiler cache
# (sccache) a new build's compilations go through.
set -euo pipefail
here=$(cd "$(dirname "$0")/../../.." && pwd)
. "$here/toolchain.lock"
WORK=${OXLIFT_WORK:-$(dirname "$here")}
. "$here/lang/c/llvm/env.sh"
echo "== CMake $CMAKE_VERSION"
if [ ! -x "$CMAKE_DIR/cmake" ]; then
  tmp=$(mktemp -d)
  base=https://github.com/Kitware/CMake/releases/download/v$CMAKE_VERSION
  curl -sSfL -o "$tmp/cmake.tar.gz" "$base/cmake-$CMAKE_VERSION-linux-x86_64.tar.gz"
  curl -sSfL -o "$tmp/sums.txt" "$base/cmake-$CMAKE_VERSION-SHA-256.txt"
  (cd "$tmp" && grep "linux-x86_64.tar.gz" sums.txt | sed "s/cmake-$CMAKE_VERSION-linux-x86_64.tar.gz/cmake.tar.gz/" | sha256sum -c -)
  mkdir -p "$LLVM_ROOT/tools" && tar -xzf "$tmp/cmake.tar.gz" -C "$LLVM_ROOT/tools" && rm -rf "$tmp"
  . "$here/lang/c/llvm/env.sh"
fi
cmake --version | head -1
src=$LLVM_SRC
if [ ! -e "$src/.git" ]; then      # (a worktree's .git is a file)
  mkdir -p "$src" && git -C "$src" init -q && git -C "$src" remote add origin https://github.com/llvm/llvm-project
fi
# (HEAD is the pinned commit, or a branch on top of it or of its snapshot:
# a checkout of the branch's repository, lang/c/llvm/rebase.sh)
if ! llvm_base > /dev/null; then
  git -C "$src" fetch --depth 1 origin "$LLVM_COMMIT"
  git -C "$src" checkout -q FETCH_HEAD
fi
# Patches, idempotently.
for p in $LLVM_PATCHES; do
  git -C "$src" apply --check "$here/lang/c/llvm/$p" 2>/dev/null && git -C "$src" apply "$here/lang/c/llvm/$p"
done
mkdir -p "$LLVM_BUILD"
cd "$LLVM_BUILD"
[ -f build.ninja ] || cmake -G Ninja "$src/llvm" \
  -DCMAKE_BUILD_TYPE=Release -DLLVM_ENABLE_PROJECTS="clang;mlir" -DCLANG_ENABLE_CIR=ON \
  -DLLVM_TARGETS_TO_BUILD=X86 -DLLVM_ENABLE_ASSERTIONS=OFF \
  -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ -DLLVM_USE_LINKER=lld \
  -DLLVM_PARALLEL_LINK_JOBS=1 -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF \
  -DLLVM_INCLUDE_EXAMPLES=OFF -DMLIR_INCLUDE_TESTS=OFF -DCLANG_INCLUDE_TESTS=OFF \
  -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF \
  ${OXLIFT_COMPILER_LAUNCHER:+-DCMAKE_C_COMPILER_LAUNCHER="$OXLIFT_COMPILER_LAUNCHER" -DCMAKE_CXX_COMPILER_LAUNCHER="$OXLIFT_COMPILER_LAUNCHER"} \
  -DOXLIFT_RULES_DIR="$here/libs;$here/lang/c/rules"     # the libraries' rules and the rules' tests' demos, compiled into clang and cir-rust
# (an existing build, made from another checkout of this repository: its
# rules folders made this checkout's)
rules="$here/libs;$here/lang/c/rules"
[ "$(sed -n 's/^OXLIFT_RULES_DIR:PATH=//p' CMakeCache.txt)" = "$rules" ] || cmake -DOXLIFT_RULES_DIR="$rules" . > /dev/null
# FileCheck, not: the lit gate (lang/c/rules/; bin/llvm-lit is written by CMake);
# libclang: bindgen's
ninja clang cir-rust ir-rust FileCheck not libclang
