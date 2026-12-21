#!/bin/bash
# The translator's C tests (docs/safe.md): each lang/c/tests/*.c translated
# (the whole program in safe Rust over crt::Runtime) must behave as its C
# build (output and exit code). In parallel (JOBS). Output in
# build/safe_test/NAME. A test's `// env: VAR=VALUE ...` line sets the
# translation's environment.
cd "$(dirname "$0")/../.."
. core/env.sh
mkdir -p build/safe_test
one() {   # c: translate and build it, run it and its C build (in parallel)
  local c=$1 n o rrc nrc
  n=$(basename "$c" .c); o=build/safe_test/$n
  rm -rf "$o"
  local envs; envs=$(sed -n 's#^// env: ##p' "$c")
  if ! env $envs ./oxlift c -o "$o" --name "$n" --c "$c" > "$o.log" 2>&1; then
    echo "FAIL $n: translation or build (see $o.log)" > "$o.verdict"; return
  fi
  "$o/$n" a b > "$o.rs.out" 2>&1; rrc=$?
  "$o/$n.c" a b > "$o.c.out" 2>&1; nrc=$?
  if [ $rrc -ne $nrc ] || ! cmp -s "$o.rs.out" "$o.c.out"; then
    { echo "FAIL $n: differs from its C build (exit $rrc vs $nrc)"; diff "$o.c.out" "$o.rs.out" | head -5; } > "$o.verdict"
  else
    echo "pass $n" > "$o.verdict"
  fi
}
export -f one
ls lang/c/tests/*.c | xargs -P "${JOBS:-$(nproc)}" -I{} bash -c 'one "$1"' _ {}
pass=0 fail=0
for c in lang/c/tests/*.c; do
  v=build/safe_test/$(basename "$c" .c).verdict
  cat "$v"
  if grep -q '^pass' "$v"; then pass=$((pass + 1)); else fail=$((fail + 1)); fi
done
echo "== $pass passed, $fail failed"
[ $fail -eq 0 ]
