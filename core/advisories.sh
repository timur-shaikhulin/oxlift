#!/bin/bash
# Are there known problems in the crates under the library's (the RustSec
# database, read by cargo-deny), in the newest versions a user's cargo takes?
#   core/advisories.sh check CRATES     CRATES holds the library's packages
#   core/advisories.sh test             a crate with a known problem is found
# With the default features everything counts: a vulnerability, an unsound or
# an unmaintained crate anywhere in the tree, a version its author withdrew.
# With every feature an unmaintained crate does not: a feature for such a
# crate is there for the programs that use the crate already.
# It asks the network, so no gate runs it: .github/workflows/dependencies.yml
# does, every night. Exit 0: nothing; 1: something; 2: it could not look.
set -euo pipefail
. "$(dirname "$0")/env.sh"
V=0.22.3 SHA=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
B=$OXLIFT/build/cargo-deny/$V
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT

could_not() { echo "== FAIL: the check itself: $*"; exit 2; }

if [ ! -x "$B/cargo-deny" ]; then
  [ "$(uname -sm)" = "Linux x86_64" ] || could_not "cargo-deny is pinned for Linux x86-64 only"
  n=cargo-deny-$V-x86_64-unknown-linux-musl
  curl -sSfL --retry 3 -o "$t/deny.tar.gz" "https://github.com/EmbarkStudios/cargo-deny/releases/download/$V/$n.tar.gz" || could_not "no cargo-deny"
  echo "$SHA  $t/deny.tar.gz" | sha256sum -c --quiet || could_not "cargo-deny is not the pinned one"
  mkdir -p "$B" "$t/deny" && tar xzf "$t/deny.tar.gz" -C "$t/deny" --strip-components=1
  mv "$t/deny/cargo-deny" "$B/cargo-deny.$$" && mv "$B/cargo-deny.$$" "$B/cargo-deny"
fi

# look NAME UNMAINTAINED DEPENDENCY: a package of nothing over the dependency
# (no lock file: the newest versions). 0, 1 or 2 as above.
look() {
  local d=$t/$1 r
  mkdir -p "$d/src"; : > "$d/src/lib.rs"
  printf '[package]\nname = "advisories-probe"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n[dependencies]\n%s\n' "$3" > "$d/Cargo.toml"
  printf '[advisories]\nunmaintained = "%s"\nunsound = "all"\nyanked = "deny"\n' "$2" > "$d/deny.toml"
  for _ in 1 2 3; do
    r=0; "$B/cargo-deny" --manifest-path "$d/Cargo.toml" --config "$d/deny.toml" check advisories > "$d/log" 2>&1 || r=$?
    # (its last line is the verdict; without one it did not get that far)
    if [ "$r" = 0 ] && grep -qx "advisories ok" "$d/log"; then return 0; fi
    if grep -qx "advisories FAILED" "$d/log"; then return 1; fi
    sleep "${ADVISORIES_WAIT:-20}"
  done
  tail -15 "$d/log"
  return 2
}
# what was found, a line each: the crate and the problem, then its number
found() {
  sed -nE 's/^error\[([a-z-]+)\]: (.*)/\1: \2/p; s/^ *├ ID: (.*)/  \1/p' "$1" | awk '/^  /{print l $0; l=""; next} {if (l) print l; l=$0} END{if (l) print l}' | sort -u
}

case "${1:-} $#" in
"check 2")
  bad=0; last=$(cd "$2/${LIB_CRATE2:-$LIB_CRATE}" && pwd); p=$(basename "$last")
  all=$(python3 - "$OXLIFT" "$last" <<'PY'
import json, sys
sys.path.insert(0, sys.argv[1] + "/core")
import no_unsafe
print(json.dumps(no_unsafe.features(sys.argv[2])))
PY
  )
  for w in "default all" "all none"; do
    read -r name unmaintained <<< "$w"
    f='[]'; [ "$name" = default ] || f=$all
    r=0; look "$name" "$unmaintained" "$p = { path = \"$last\", features = $f }" || r=$?
    case $r in
      0) echo "$p, $name features: nothing known" ;;
      1) found "$t/$name/log" | sed "s/^/FAIL $p, $name features: /"; bad=1 ;;
      *) could_not "cargo-deny gave no verdict" ;;
    esac
  done
  [ "$bad" = 0 ] && echo "== pass: no known problem" || echo "== FAIL: known problems"
  exit $bad ;;
"test 1")
  # atty 0.2.14: unsound (RUSTSEC-2021-0145), unmaintained (RUSTSEC-2024-0375)
  bad=0
  r=0; look all all 'atty = "=0.2.14"' || r=$?
  [ $r = 1 ] && found "$t/all/log" | grep -q RUSTSEC-2021-0145 && found "$t/all/log" | grep -q RUSTSEC-2024-0375 || { echo "FAIL: a crate with two known problems (exit $r)"; bad=1; }
  r=0; look none none 'atty = "=0.2.14"' || r=$?
  [ $r = 1 ] && found "$t/none/log" | grep -q RUSTSEC-2021-0145 && ! found "$t/none/log" | grep -q RUSTSEC-2024-0375 || { echo "FAIL: only the unsound one (exit $r)"; bad=1; }
  r=0; ADVISORIES_WAIT=0 look gone all 'atty = "=99.0.0"' > /dev/null || r=$?
  [ $r = 2 ] || { echo "FAIL: a look that cannot be made says so (exit $r)"; bad=1; }
  [ "$bad" = 0 ] && echo "== pass: the planted problems are found" || echo "== FAIL"
  exit $bad ;;
*) sed -n '2,5p' "$0"; exit 2 ;;
esac
