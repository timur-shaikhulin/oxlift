#!/bin/bash
# The crates' weight: each package's size as crates.io
# gets it (the files `cargo package --list` names, gzip-packed as a .crate
# is; crates.io's limit is 10 MB) and unpacked, and the time and peak
# memory of a cold release build of each (`cargo build --release` in a target folder of its own, the machine's
# cores, no memory budget: as a user builds it).
#   SIZE_CRATE  the folder of the generated crates (default build/gates/latest/crate)
#   SIZE_OUT    the work folder (default build/size)
# Output: SIZE_OUT/size.txt, a line a crate.
set -uo pipefail
cd "$(dirname "$0")/../../.."
. core/env.sh
crate=$(realpath -m "${SIZE_CRATE:-build/gates/latest/crate}")
out=$(realpath -m "${SIZE_OUT:-build/size}")
rm -rf "$out"; mkdir -p "$out"
# (each crate as the generated repository holds it, core/repo.py assemble:
# not the translator's reports and ClangIR beside it)
for p in $LIB_CRATE ${LIB_CRATE2:-}; do
  mkdir -p "$out/$p"
  for item in Cargo.toml README.md LICENSE-MIT LICENSE-APACHE ${LIB_NOTICE:-} src tests examples; do
    [ -e "$crate/$p/$item" ] && cp -r "$crate/$p/$item" "$out/$p/"
  done
done
: > "$out/size.txt"
for p in $LIB_CRATE ${LIB_CRATE2:-}; do
  rm -rf "$out/$p/target" "$out/$p/Cargo.lock"
  # (the files `cargo package` would put in the .crate, packed the same way:
  # a gzip tar; packing itself needs the first crate published for the second)
  ( cd "$out/$p" && cargo package --list --allow-dirty $CARGO_OFFLINE > "$out/$p.list" ) 2> "$out/$p.package.log" ||
    { echo "size.sh: cargo package --list $p failed ($out/$p.package.log)"; exit 1; }
  grep -vx 'Cargo.toml.orig\|Cargo.lock\|.cargo_vcs_info.json' "$out/$p.list" > "$out/$p.files"
  ( cd "$out/$p" && tar czf "$out/$p.tar.gz" -T "$out/$p.files" )
  packed=$(stat -c %s "$out/$p.tar.gz")
  unpacked=$(cd "$out/$p" && xargs -a "$out/$p.files" stat -c %s | awk '{s += $1} END {print s}')
  /usr/bin/time -f '%e %M' -o "$out/$p.time" env CARGO_TARGET_DIR="$out/build-$p" RUSTC_WRAPPER= \
    cargo build --release $CARGO_OFFLINE --quiet --manifest-path "$out/$p/Cargo.toml" > "$out/$p.build.log" 2>&1 ||
    { echo "size.sh: the build of $p failed ($out/$p.build.log)"; exit 1; }
  read -r secs kb < "$out/$p.time"
  awk -v p="$p" -v a="$packed" -v b="$unpacked" -v s="$secs" -v k="$kb" -v c="$(nproc)" 'BEGIN {
    printf "%s: package %.1f MB (unpacked %.1f MB; crates.io limit 10 MB); cold release build %.0f s on %d cores, peak %.1f GB in one process\n",
      p, a / 1e6, b / 1e6, s, c, k / 1048576 }' | tee -a "$out/size.txt"
done
