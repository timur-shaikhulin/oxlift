# The C module's settings (sourced by core/env.sh): LLVM, clang, cir-rust,
# bindgen, the flags of the C side.
LLVM_ROOT=$WORK/llvm
export LLVM_ROOT
# The pinned CMake (lang/c/setup.sh puts it there), ahead of the system's.
CMAKE_DIR=$LLVM_ROOT/tools/cmake-$CMAKE_VERSION-linux-x86_64/bin
[ -d "$CMAKE_DIR" ] && case ":$PATH:" in *":$CMAKE_DIR:"*) ;; *) PATH=$CMAKE_DIR:$PATH;; esac
export PATH
# The LLVM sources (the pinned commit with oxlift's patch, or the branch
# oxlift-rust) and their build; OXLIFT_LLVM_SRC, OXLIFT_LLVM_BUILD: others.
LLVM_SRC=${OXLIFT_LLVM_SRC:-$LLVM_ROOT/llvm-latest}
LLVM_BUILD=${OXLIFT_LLVM_BUILD:-$LLVM_ROOT/build-latest}
export LLVM_SRC LLVM_BUILD
# The commit LLVM_COMMIT is in the sources at $1 (default HEAD): upstream's
# own commit, or its snapshot without history ("LLVM main at <commit>", the
# branch's repository's `main`; lang/c/llvm/rebase.sh). Prints it; fails if
# $1 is on neither.
llvm_base() {
  local at=${1:-HEAD} s
  if git -C "$LLVM_SRC" merge-base --is-ancestor "$LLVM_COMMIT" "$at" 2>/dev/null; then
    echo "$LLVM_COMMIT"; return 0
  fi
  s=$(git -C "$LLVM_SRC" log -n1 --format=%H --grep="^LLVM main at $LLVM_COMMIT\$" "$at" 2>/dev/null)
  [ -n "$s" ] && echo "$s"
}
# OXLIFT_CLANG_C, OXLIFT_LIBCLANG: another clang's (the gates replaying the
# translation store build their C with the machine's own: docs/ci-gates.md)
CLANG_C=${OXLIFT_CLANG_C:-$LLVM_BUILD/bin/clang}
# the translator (clang/tools/cir-rust); OXLIFT_TRANSLATOR: another build of
# it (the gates test a snapshot while the build changes)
export CIR_RUST=${OXLIFT_TRANSLATOR:-$LLVM_BUILD/bin/cir-rust}
# the translator of the optimized program (clang/tools/ir-rust, D66): the
# functions are made from clang -O2's LLVM IR with it
# (docs/safe.md). OXLIFT_TRANSLATOR_2: another build of it (the
# gates' snapshot)
export IR_RUST=${OXLIFT_TRANSLATOR_2:-$LLVM_BUILD/bin/ir-rust}
# what clang is given for it beside -O2: no vector types, no tables of
# relative addresses, the C library's character tests as calls; and C's
# names kept (-g: variables, fields and lines as debug information;
# -fno-discard-value-names: the compiler's own for temporaries), which
# ir-rust writes its Rust with. They change nothing in the optimized
# program (SQLite's IR with and without them is the same once the debug
# records are stripped).
IRFLAGS="-O2 -fno-vectorize -fno-slp-vectorize -fno-pic -D__NO_CTYPE -g -fno-discard-value-names -emit-llvm"
# bindgen (lang/c/setup.sh) with the pinned LLVM's libclang: a packaged
# library's declarations from its public header (oxlift c --lib)
BINDGEN=$WORK/tools/bindgen-$BINDGEN_VERSION/bin/bindgen
export LIBCLANG_PATH=${OXLIFT_LIBCLANG:-$LLVM_BUILD/lib}
# (and its clang, which bindgen asks for the headers' folders: the pinned
# one, not whichever the machine has, or none, as in an image)
[ -n "${OXLIFT_LIBCLANG:-}" ] || export CLANG_PATH=$LLVM_BUILD/bin/clang
# The GCC installation the lock names (its start files and libgcc), not
# whichever is newest on the machine.
GCC_INSTALL_DIR=/usr/lib/gcc/x86_64-linux-gnu/${GCC_VERSION%%.*}
CXXFLAGS_FIXED="-march=$TARGET_CPU -ffile-prefix-map=$WORK/=/ --gcc-install-dir=$GCC_INSTALL_DIR"
# -cir-oxlift-info: CIRGen records how the source was written (names,
# declared types, enumerators, macros) for cir-rust.
CIRFLAGS="-fclangir -emit-cir -mmlir -mlir-print-op-generic -mllvm -cir-oxlift-info"
# -cir-oxlift-safe: the classifier's facts on the CIR (allocators,
# deallocators, constant tables), which cir-rust reads.
CIRFLAGS="$CIRFLAGS -mllvm -cir-oxlift-safe"
# glibc's <ctype.h> as functions (isspace(c), not a lookup in the table
# __ctype_b_loc() returns), which crt's C library has; same results.
CIRFLAGS_C="-D__NO_CTYPE"
# for the shared tools (core/gates.py): the translator, the runtime, the
# tools whose builds decide the results
LANG_TRANSLATOR=$CIR_RUST
LANG_TRANSLATOR_2=$IR_RUST     # (a language's second translator, snapshot with the first)
LANG_RUNTIME=${OXLIFT_RUNTIME:-$OXLIFT/lang/c/crt}
LANG_TOOLS="$CLANG_C $LLVM_BUILD/bin/clang"
# the translator's repository and build (the commits a generated repository
# names, the paths it must not name)
LANG_SRC=$LLVM_SRC
LANG_BUILD=$LLVM_BUILD
# the runtime as a crate holds it: its folder in src/ and its files
LANG_RUNTIME_IN_CRATE=crt
LANG_RUNTIME_FILES="mod.rs c.rs fmt.rs linux_abi.rs objects.rs ops.rs posix.rs"
export LANG_TRANSLATOR LANG_TRANSLATOR_2 LANG_RUNTIME LANG_SRC LANG_BUILD LANG_RUNTIME_IN_CRATE LANG_RUNTIME_FILES
