# Where LLVM is and what it is built with (sourced by lang/c/env.sh, and by
# lang/c/llvm/setup.sh alone in the images' build: nothing of oxlift but
# toolchain.lock and $WORK is needed here, so that a change elsewhere does
# not build LLVM again).
LLVM_ROOT=$WORK/llvm
export LLVM_ROOT
# The pinned CMake (setup.sh puts it there), ahead of the system's.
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
