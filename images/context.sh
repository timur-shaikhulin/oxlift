#!/bin/bash
# What the images' first stage is built from (.llvm-ctx): only what the
# translator's build reads, so that the stage, which is LLVM's build and
# takes hours, is made again only when one of these files changes: the
# pinned toolchain, the setup scripts, the patch, the rules compiled into
# clang, and what core/env.sh reads of each library.
#   images/context.sh     (run before `docker build -f images/Dockerfile .`)
set -euo pipefail
cd "$(dirname "$0")/.."
rm -rf .llvm-ctx && mkdir .llvm-ctx
git ls-files -z -- toolchain.lock core/env.sh core/bootstrap.sh core/langs.py core/check_toolchain.sh core/libtoml.py core/rustc_mem.py \
    lang/c/env.sh lang/c/setup.sh lang/c/module.py lang/c/doctor.sh lang/c/llvm lang/c/rules \
    libs/DEFAULT 'libs/*/lib.sh' 'libs/*/oxlift.toml' 'libs/*/options' 'libs/*/*.rules.cpp' 'libs/*/sources.txt' 'libs/*/test' |
  while IFS= read -r -d '' f; do install -D -m "$(stat -c %a "$f")" "$f" ".llvm-ctx/$f"; done
echo "== .llvm-ctx: $(find .llvm-ctx -type f | wc -l) files, $(find .llvm-ctx -type f -print0 | sort -z | xargs -0 sha256sum | sha256sum | cut -c1-12)"
