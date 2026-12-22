#!/bin/bash
# core/no_unsafe.py with what it needs of the library and of toolchain.lock:
#   core/no_unsafe.sh check CRATES [--write] [--newest] | test | shorter OLD NEW
set -euo pipefail
. "$(dirname "$0")/env.sh"
export LIB_CRATE LIB_CRATE2="${LIB_CRATE2:-}" OXLIFT_LIB CRATE_TARGETS CARGO_OFFLINE="${CARGO_OFFLINE:-}"
exec python3 "$(dirname "$0")/no_unsafe.py" "$@"
