#!/bin/bash
# What the images' two long stages are built from, each a folder of its own,
# so that a stage is made again only when something it is built from changes
# (Docker compares the folder's files with the ones it built from before):
#   .llvm-ctx    LLVM with the translators (about 50 minutes on GitHub's 4
#                cores): the pinned LLVM and CMake, the patch, the rules
#                compiled in, lang/c/llvm/setup.sh. No comment of
#                toolchain.lock, no other script.
#   .tools-ctx   rustc and bindgen: their pinned versions
#   images/context.sh     (run before `docker build -f images/Dockerfile .`)
set -euo pipefail
cd "$(dirname "$0")/.."
rm -rf .llvm-ctx .tools-ctx && mkdir .llvm-ctx .tools-ctx
pins() { sed -nE "s/^(($1)=(\"[^\"]*\"|[^ #]*)).*/\1/p" toolchain.lock; }
pins 'LLVM_[A-Z]*|CMAKE_VERSION' > .llvm-ctx/toolchain.lock
pins 'RUSTC_VERSION|BINDGEN_VERSION' > .tools-ctx/versions
{ git ls-files -z -- lang/c/llvm/setup.sh lang/c/llvm/env.sh lang/c/llvm/oxlift-clang.patch 'libs/*.rules.cpp' 'lang/c/rules/*.rules.cpp'; } |
  while IFS= read -r -d '' f; do install -D -m "$(stat -c %a "$f")" "$f" ".llvm-ctx/$f"; done
for d in .llvm-ctx .tools-ctx; do
  echo "== $d: $(find $d -type f | wc -l) files, $(find $d -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum | cut -c1-12)"
done
