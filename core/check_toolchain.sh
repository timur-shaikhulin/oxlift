#!/bin/bash
# Verify the machine matches toolchain.lock; prints each mismatch, exit 1 if
# any: the shared part (rustc, Python, the C library the targets are built
# against), then the language module's own check (lang/LANG/doctor.sh).
here=$(cd "$(dirname "$0")/.." && pwd)
. "$here/core/env.sh"
bad=0
check() { if [ "$2" != "$3" ]; then echo "toolchain: $1 is '$2', lock says '$3'"; bad=1; fi; }
check rustc "$(rustc --version | cut -d' ' -f2)" "$RUSTC_VERSION"
rustup target list --installed --toolchain "$RUSTC_VERSION" 2>/dev/null | grep -qx "$OTHER_TARGET" ||
  { echo "toolchain: no std for $OTHER_TARGET (rustup target add $OTHER_TARGET)"; bad=1; }
for t in $CRATE_TARGETS; do
  rustup target list --installed --toolchain "$RUSTC_VERSION" 2>/dev/null | grep -x "$t" > /dev/null ||
    { echo "toolchain: no std for $t (rustup target add $t)"; bad=1; }
done
check "the crates' minimum rustc" "$(rustup run "$RUST_MIN_VERSION" rustc --version 2>/dev/null | cut -d' ' -f2)" "$RUST_MIN_VERSION"
python3 -c "import sys; sys.exit(sys.version_info[:2] < tuple(map(int, '$PYTHON_MIN'.split('.'))))" ||
  { echo "toolchain: python3 is older than $PYTHON_MIN"; bad=1; }
check glibc "$(ldd --version | head -1 | grep -oE '[0-9]+\.[0-9]+$')" "$GLIBC_VERSION"
for d in "$here"/lang/*/doctor.sh; do
  [ -x "$d" ] && { "$d" || bad=1; }
done
exit $bad
