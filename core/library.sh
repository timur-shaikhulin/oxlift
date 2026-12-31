#!/bin/bash
# A library's repository's generated zones, made from its one input,
# oxlift.toml (core/libtoml.py): what is translated, with its sum, and the
# crates' version.
#
#   core/library.sh [--toml FILE] -o DIR     DIR/crates/PKG/...  the translation
#                                            DIR/platform/...    the platform checks' scripts and tests
#   core/library.sh [--toml FILE] --check DIR
#                                            translated again: DIR/crates and DIR/platform
#                                            must be byte-identical (an edit by hand shows too)
#
# FILE: default DIR/oxlift.toml when it is there, else the library's own
# here (libs/LIB/oxlift.toml). The library is the input's [source] name.
# The source is fetched and its sum checked first (libs/LIB/fetch.sh).
# Nothing else of DIR is touched: its README, docs/ and examples/ are
# written by hand there, reports/ by the pipeline.
set -euo pipefail
from=${OXLIFT_FROM:-$PWD}       # (a relative path is from the caller's folder)
cd "$(dirname "$0")/.."
toml= out= check=
while [ $# -gt 0 ]; do
  case $1 in
    --toml) toml=$2; shift 2 ;;
    -o) out=$2; shift 2 ;;
    --check) check=$2; shift 2 ;;
    -h|--help) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "library.sh: $1 (--help)" >&2; exit 2 ;;
  esac
done
dir=${out:-$check}
[ -n "$dir" ] || { echo "library.sh: -o DIR or --check DIR (--help)" >&2; exit 2; }
dir=$(cd "$from" && realpath -m "$dir")
if [ -z "$toml" ]; then
  if [ -f "$dir/oxlift.toml" ]; then toml=$dir/oxlift.toml; else toml=; fi
fi
if [ -n "$toml" ]; then
  toml=$(cd "$from" && realpath "$toml")
  python3 core/libtoml.py check "$toml"
  OXLIFT_LIB=$(python3 core/libtoml.py get "$toml" source.name)
  export OXLIFT_TOML=$toml OXLIFT_LIB
fi
. core/env.sh
echo "== $LIB_TITLE $OXLIFT_SOURCE_VERSION (${OXLIFT_TOML})"
echo "== 1. the source, its sum checked"
FETCH_ONLY=source core/fetch.sh
work=$(mktemp -d "${TMPDIR:-/tmp}/oxlift-library.XXXXXX")
trap 'rm -rf "$work"' EXIT
echo "== 2. the translation"
CRATE_LAYOUT=repo CRATE_TRANSLATE_ONLY=1 LIB_CRATE_OUT=$work/crate core/crate.sh > "$work/crate.log" 2>&1 ||
  { tail -20 "$work/crate.log"; echo "library.sh: the translation failed" >&2; exit 1; }
mkdir -p "$work/tree/crates" "$work/tree/platform"
for p in $LIB_CRATE ${LIB_CRATE2:-}; do
  mkdir -p "$work/tree/crates/$p"
  for item in Cargo.toml LICENSE-MIT LICENSE-APACHE NOTICE ${LIB_NOTICE:-} src tests; do
    [ -e "$work/crate/$p/$item" ] && cp -r "$work/crate/$p/$item" "$work/tree/crates/$p/$item"
  done
done
echo "== 3. the platform checks"
# (the script, the pinned toolchain, and what of the library's tests and
# data the checks on the other platforms read: LIB_PLATFORM_FILES)
cp core/platform_gates.py toolchain.lock "$work/tree/platform/"
for f in ${LIB_PLATFORM_FILES:-}; do
  mkdir -p "$work/tree/platform/$(dirname "$f")"
  cp -r "$LIB_DIR/$f" "$work/tree/platform/$f"
done
declare -F lib_platform_data > /dev/null && lib_platform_data > "$work/tree/platform/data.lock"
find "$work/tree" -name target -prune -o -name __pycache__ -prune -exec rm -rf {} + 2> /dev/null || true
python3 core/repo.py check-public "$work/tree"
python3 core/confidential.py tree "$work/tree"
if [ -n "$check" ]; then
  bad=0
  for z in crates platform; do
    # (not a build's products, which git ignores there)
    if ! diff -r -x target -x Cargo.lock -x __pycache__ "$dir/$z" "$work/tree/$z" > "$work/$z.diff" 2>&1; then
      echo "FAIL $z/ is not the translation $OXLIFT_TOML names:"; head -20 "$work/$z.diff"; bad=1
    fi
  done
  [ $bad = 0 ] && echo "== $dir: crates/ and platform/ are byte-identical to the translation"
  exit $bad
fi
mkdir -p "$dir"
rm -rf "${dir:?}/crates" "${dir:?}/platform"
cp -r "$work/tree/crates" "$work/tree/platform" "$dir/"
echo "== $dir: crates/ ($LIB_CRATE${LIB_CRATE2:+, $LIB_CRATE2}), platform/"
