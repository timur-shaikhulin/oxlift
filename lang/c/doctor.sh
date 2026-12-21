#!/bin/bash
# The C module's part of the machine check (core/check_toolchain.sh runs
# it): prints each mismatch, exit 1 if any. The LLVM sources ($LLVM_SRC)
# are the pinned commit with the patch applied (lang/c/llvm/setup.sh) or
# the branch on top of it whose diff the patch is (development); the build
# ($LLVM_BUILD) is up to date with them.
here=$(cd "$(dirname "$0")/../.." && pwd)
. "$here/core/env.sh"
bad=0
check() { if [ "$2" != "$3" ]; then echo "toolchain: $1 is '$2', lock says '$3'"; bad=1; fi; }
llvm_base > /dev/null || { echo "toolchain: $LLVM_SRC is not at or on top of $LLVM_COMMIT (or its snapshot)"; bad=1; }
# rustfmt (bindgen's output): the pinned rustc's (its own version differs)
check "rustfmt's commit" "$(rustfmt --version 2>/dev/null | grep -oE '\([0-9a-f]{10}' | tr -d '(')" "$(rustc -vV | sed -n 's/^commit-hash: \(.\{10\}\).*/\1/p')"
check bindgen "$("$BINDGEN" --version 2>/dev/null | cut -d' ' -f2)" "$BINDGEN_VERSION"
[ -e "$LIBCLANG_PATH/libclang.so" ] || { echo "toolchain: no libclang in $LIBCLANG_PATH (ninja libclang)"; bad=1; }
check cmake "$(cmake --version | head -1 | cut -d' ' -f3)" "$CMAKE_VERSION"
rev=$("$CLANG_C" --version 2>/dev/null | grep -o '[0-9a-f]\{40\}' | head -1)
[ -n "$rev" ] && llvm_base "$rev" > /dev/null || { echo "toolchain: clang ($CLANG_C) is built from '$rev', not from $LLVM_COMMIT or the branch on it"; bad=1; }
llvm_head=$(git -C "$LLVM_SRC" rev-parse HEAD 2>/dev/null || true)
if [ -n "$rev" ] && [ -n "$llvm_head" ] && [ "$rev" != "$llvm_head" ]; then
  echo "toolchain: clang ($CLANG_C) is built from '$rev', behind $LLVM_SRC HEAD '$llvm_head' (ninja -C $LLVM_BUILD clang cir-rust ir-rust libclang)"; bad=1
fi
[ -x "$CIR_RUST" ] || { echo "toolchain: no cir-rust ($CIR_RUST)"; bad=1; }
# The build has this repository's rules compiled in (the libraries' and the
# rules' tests' demos), and is not older than the translator's or
# compiler's sources.
check "the build's rules folders" "$(sed -n 's/^OXLIFT_RULES_DIR:PATH=//p' "$LLVM_BUILD/CMakeCache.txt" 2>/dev/null)" "$here/libs;$here/lang/c/rules"
newer_than() {   # binary, dirs...
  local bin; bin=$(readlink -f "$1" 2>/dev/null || printf '%s' "$1"); shift
  [ -e "$bin" ] || return 0
  local n; n=$(find "$@" -type f -newer "$bin" 2>/dev/null | sort | head -3)
  [ -z "$n" ] || { echo "toolchain: $bin is older than its sources (ninja -C $LLVM_BUILD clang cir-rust ir-rust libclang):"; echo "$n"; bad=1; }
}
if [ -x "$CIR_RUST" ]; then
  newer=$(
    { find "$LLVM_SRC/clang/lib/CIR" "$LLVM_SRC/clang/include/clang/CIR" "$LLVM_SRC/clang/tools/cir-rust" \
           -type f -newer "$CIR_RUST"; find "$here/libs" "$here/lang/c/rules" -name '*.rules.cpp' -newer "$CIR_RUST"; } 2>/dev/null | sort | head -3)
  [ -z "$newer" ] || { echo "toolchain: $CIR_RUST is older than its sources (ninja -C $LLVM_BUILD clang cir-rust ir-rust libclang):"; echo "$newer"; bad=1; }
fi
[ -x "$CLANG_C" ] && newer_than "$CLANG_C" "$LLVM_SRC/clang/lib/CIR" "$LLVM_SRC/clang/include/clang/CIR"
[ -e "$LIBCLANG_PATH/libclang.so" ] && newer_than "$LIBCLANG_PATH/libclang.so" "$LLVM_SRC/clang/tools/libclang" "$LLVM_SRC/clang/include/clang-c"
check libgcc-14-dev "$(dpkg-query -W -f='${Version}' libgcc-14-dev 2>/dev/null | cut -d- -f1)" "$GCC_VERSION"
for p in $LLVM_PATCHES; do
  git -C "$LLVM_SRC" apply --reverse --check "$here/lang/c/llvm/$p" 2>/dev/null ||
    { echo "toolchain: patch $p is not what $LLVM_SRC holds on top of $LLVM_COMMIT"; bad=1; }
done
exit $bad
