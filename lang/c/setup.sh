#!/bin/bash
# The C module's toolchain (core/bootstrap.sh runs this): LLVM + ClangIR
# with oxlift's patch (CIRGen info, cir-rust, ir-rust: lang/c/llvm/setup.sh),
# bindgen. Takes
# about 1 h on 8 cores (LLVM). Safe to re-run: finished steps are skipped.
set -euo pipefail
here=$(cd "$(dirname "$0")/../.." && pwd)
. "$here/core/env.sh"
echo "== C: LLVM + ClangIR (long)"
"$here/lang/c/llvm/setup.sh"
. "$here/core/env.sh"      # (the pinned CMake is there now)
echo "== C: bindgen-cli $BINDGEN_VERSION (a library's constants from its header; the pinned LLVM's libclang)"
[ -x "$BINDGEN" ] || cargo install bindgen-cli --version "$BINDGEN_VERSION" --locked --root "$(dirname "$(dirname "$BINDGEN")")"
