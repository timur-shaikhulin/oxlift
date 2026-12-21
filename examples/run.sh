#!/bin/bash
# The examples (examples/README.md): each NAME.c is translated and built,
# then run beside its C build with the arguments and the input its first
# lines name (`// args: ...`, `// stdin: ...`), and the two must print the
# same and end with the same code (an example with a `// differs:` line is
# a bug shown on purpose: there they must not). The translation's
# functions must be the committed NAME.rs, and README.md at the root must
# show list.rs as it is.
#
#   examples/run.sh [--write] [NAME ...]
#
# --write: NAME.rs and NAME.out are written from this run instead of checked
# (after a change of the translator). The whole generated program of each
# is left in build/examples/NAME (EXAMPLES_OUT: another folder), src/ its
# Rust. In parallel (JOBS).
cd "$(dirname "$0")/.."
write=0; names=()
for a in "$@"; do
  case $a in
    --write) write=1 ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) names+=("${a%.c}") ;;
  esac
done
[ ${#names[@]} -gt 0 ] || for c in examples/*.c; do names+=("$(basename "$c" .c)"); done
OUT=${EXAMPLES_OUT:-build/examples}
mkdir -p "$OUT"
export OUT write

one() {
  local n=$1 c=examples/$1.c o=$OUT/$1 args input rrc crc
  rm -rf "${o:?}"
  if ! ./oxlift c -o "$o" --name "$n" --c "$c" > "$o.log" 2>&1; then
    echo "FAIL $n: translation or build (see $o.log)" > "$o.verdict"; return
  fi
  args=$(sed -n 's#^// args: \{0,1\}##p' "$c" | head -1)
  input=$(sed -n 's#^// stdin: ##p' "$c" | head -1)
  # (in a shell of its own, without core files: a program that is killed says nothing here)
  # shellcheck disable=SC2086
  (ulimit -c 0; printf '%b' "$input" | "$o/$n" $args > "$o.rs.out" 2> "$o.rs.err") 2> /dev/null; rrc=$?
  # shellcheck disable=SC2086
  (ulimit -c 0; printf '%b' "$input" | "$o/$n.c" $args > "$o.c.out" 2> "$o.c.err") 2> /dev/null; crc=$?
  {
    if [ -n "$input" ]; then echo "\$ printf '$input' | $n${args:+ $args}"; else echo "\$ $n${args:+ $args}"; fi
    cat "$o.rs.out"
    grep -h "outside the memory\|panicked" "$o.rs.err" | sed -E 's/^thread .* panicked at .*$/(a panic)/'
  } > "$o.out"
  if grep -q '^// differs:' "$c"; then
    if [ $rrc -eq $crc ]; then echo "FAIL $n: meant to differ from its C build, and both end with $rrc" > "$o.verdict"; return; fi
  elif [ $rrc -ne $crc ] || ! cmp -s "$o.rs.out" "$o.c.out"; then
    { echo "FAIL $n: differs from its C build (exit $rrc, C $crc)"; diff "$o.c.out" "$o.rs.out" | head -5; } > "$o.verdict"; return
  fi
  if [ "$write" = 1 ]; then
    cp "$o/src/fns/f0.rs" "examples/$n.rs"; cp "$o.out" "examples/$n.out"
  elif ! cmp -s "$o/src/fns/f0.rs" "examples/$n.rs" || ! cmp -s "$o.out" "examples/$n.out"; then
    echo "FAIL $n: examples/$n.rs or $n.out is not what the translator gives now (examples/run.sh --write $n)" > "$o.verdict"; return
  fi
  echo "pass $n (exit $rrc, C $crc)" > "$o.verdict"
}
export -f one
printf '%s\n' "${names[@]}" | xargs -P "${JOBS:-$(nproc)}" -I{} bash -c 'one "$1"' _ {}
fail=0
for n in "${names[@]}"; do
  cat "$OUT/$n.verdict"
  grep -q '^pass' "$OUT/$n.verdict" || fail=$((fail + 1))
done
# the README's show case is list.rs, as it is
if [ -f examples/list.rs ] && ! python3 - <<'PY'
import sys
rs = open("examples/list.rs").read().split("\n", 3)[3].strip()   # (after the file's three heading lines)
sys.exit(0 if rs in open("README.md").read() else 1)
PY
then
  echo "FAIL README.md does not show examples/list.rs as it is"; fail=$((fail + 1))
fi
echo "== $((${#names[@]} - fail)) passed, $fail failed"
[ $fail -eq 0 ]
