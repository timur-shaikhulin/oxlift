#!/bin/bash
# A library's crates (docs/safe.md; libs/LIB/lib.sh): its sources translated
# with --lib into its packages side by side, as its repository has
# them:
#   LIB_CRATE    the library in safe Rust, its API from LIB_HEADER as
#                methods of Library (Level 1; it owns the library's memory)
#   LIB_CRATE2   (if the library has one) Level 2 over LIB_CRATE, a crate of
#                its own, depending on LIB_CRATE by path and
#                exact version
# Each package checked, sequentially:
# 1. no C sources, no cc build-dep, no path dependencies but LIB_CRATE2's
#    on LIB_CRATE (CC=/bin/false)
# 2. no unsafe: the root forbids unsafe_code, no Rust file of
#    the package (src, tests) has the keyword, the dependencies are its
#    allowed list (libs/LIB/lib.py SAFE_DEPS; none listed: the runtime's own)
# 3. cargo test --release (LIB_CRATE: the runtime's + LIB_TESTS; LIB_CRATE2:
#    LIB_TESTS2; both: the doctests); the examples run; a warning of
#    rustc's in one of the packages is an error
# 4. cargo package --list --allow-dirty + licence + the notice (LIB_NOTICE)
#    (LIB_CRATE: + the runtime's files)
# 5. minimum Rust (RUST_MIN_VERSION) cargo test --release
# 6. OTHER_TARGET refused with compile_error! (LIB_CRATE2: LIB_CRATE's)
# 7. docs (`cargo doc --no-deps` without a warning, LIB_DOCS as front page); LIB_CRATE2: also
#    its features (LIB_FEATURES2)
# CRATE_CHECK_ONLY=1 (the gates' tier smoke): 1, 2 and `cargo check` of
# the packages and their tests, no code generation.
# CRATE_TRANSLATE_ONLY=1: the translation only, then stop; CRATE_REUSE=1:
# the checks on the translation already there (the gates translate first,
# so what reads the crates starts while the checks run).
# Output in build/LIB/crate (LIB_CRATE_OUT: another): one folder per
# crate, package/ (READMEs and notice, made first), check/ (logs and the
# packaged copies), target/.
set -uo pipefail
cd "$(dirname "$0")/.."
. core/env.sh
out=$(realpath -m "${LIB_CRATE_OUT:-build/$OXLIFT_LIB/crate}")
pkgs=($LIB_CRATE ${LIB_CRATE2:-})
meta=$out/package
check=$out/check
copyright=$(sed -n '2p' NOTICE)     # the project's copyright line (NOTICE, at the root)
if [ -n "${CRATE_REUSE:-}" ] && [ -f "$out/$LIB_CRATE/src/lib.rs" ] && { [ -z "${LIB_CRATE2:-}" ] || [ -f "$out/$LIB_CRATE2/src/lib.rs" ]; }; then
  rm -rf "$check"; mkdir -p "$check"
else
rm -rf "$out"
mkdir -p "$meta" "$check"
args=(--no-build --lib -o "$out/$LIB_CRATE" --name "$LIB_CRATE"
  --package-version "$LIB_CRATE_VERSION" --package-license "MIT OR Apache-2.0" --package-rust-version "$RUST_MIN_VERSION"
  --package-file LICENSE-MIT=LICENSE-MIT --package-file LICENSE-APACHE=LICENSE-APACHE)
[ -n "${LIB_RULES:-}" ] && args+=(--rules "$LIB_RULES")
[ -n "${LIB_HEADER_DOCS:-}" ] && args+=(--header-docs "$LIB_HEADER_DOCS")
# (CRATE_LAYOUT=repo, core/library.sh: the crates as a library's repository
# holds them, crates/PKG: their README is the repository's, written by
# hand there, LIB_REPO_README from the package's folder. The documentation
# of a crate's root is the library's text LIB_DOCS in both layouts; without a
# repository around it, it is the README too)
if [ -n "${LIB_DOCS:-}" ]; then
  python3 core/repo.py fill "$LIB_DOCS" "$meta/$LIB_CRATE.md"
  args+=(--package-docs "$meta/$LIB_CRATE.md")
fi
if [ "${CRATE_LAYOUT:-}" = repo ] && [ -n "${LIB_REPO_README:-}" ]; then
  args+=(--package-readme-path "$LIB_REPO_README")
elif [ -n "${LIB_DOCS:-}" ]; then
  args+=(--package-readme "$meta/$LIB_CRATE.md")
fi
for m in "${LIB_META[@]}"; do args+=(--package-meta "$m"); done
# who made it and from what (D68): the copyright line is
# NOTICE's, here at the root; the authors are its holders; each generated
# Rust file's first line names the library and its version; each package
# has a NOTICE (an upstream of its own is told it is not theirs)
case $copyright in "Copyright "[0-9][0-9][0-9][0-9]" "?*) ;; *) echo "crate.sh: NOTICE's second line is not a copyright line: '$copyright'"; exit 2 ;; esac
authors="authors = [\"${copyright#Copyright [0-9][0-9][0-9][0-9] }\"]"
args+=(--package-meta "$authors" --origin "$LIB_TITLE $LIB_UPSTREAM_VERSION")
{
  printf '@PACKAGE@\n%s\n' "$copyright"
  [ -n "${LIB_REPO_URL:-}" ] && printf '%s\n' "$LIB_REPO_URL"
  printf '\nTranslated from %s %s by oxlift (https://github.com/timur-shaikhulin/oxlift).\n' "$LIB_TITLE" "$LIB_UPSTREAM_VERSION"
  [ -n "${LIB_NOTICE:-}" ] && printf 'Not affiliated with or endorsed by the %s developers.\n' "$LIB_TITLE"
} > "$meta/NOTICE"
args+=(--package-notice "$meta/NOTICE")
if [ -n "${LIB_NOTICE:-}" ]; then
  lib_notice > "$meta/$LIB_NOTICE"
  args+=(--package-file "$LIB_NOTICE=$meta/$LIB_NOTICE")
fi
[ -n "${LIB_TESTS:-}" ] && args+=(--crate-tests "$LIB_TESTS")
# (the examples: in a library's repository they are its own, written by
# hand beside the crates; else each crate carries its cookbook)
[ "${CRATE_LAYOUT:-}" != repo ] && [ -n "${LIB_EXAMPLES:-}" ] && args+=(--crate-examples "$LIB_EXAMPLES")
if [ -n "${LIB_CRATE2:-}" ]; then
  args+=(--level2-out "$out/$LIB_CRATE2" --level2-name "$LIB_CRATE2" --level2-tests "$LIB_TESTS2")
  python3 core/repo.py fill "$LIB_DOCS2" "$meta/$LIB_CRATE2.md"
  args+=(--level2-docs "$meta/$LIB_CRATE2.md")
  if [ "${CRATE_LAYOUT:-}" = repo ] && [ -n "${LIB_REPO_README2:-}" ]; then
    args+=(--level2-readme-path "$LIB_REPO_README2")
  else
    args+=(--level2-readme "$meta/$LIB_CRATE2.md" --level2-examples "$LIB_EXAMPLES2")
  fi
  for m in "${LIB_META2[@]}"; do args+=(--level2-meta "$m"); done
  args+=(--level2-meta "$authors")
fi
export CC=/bin/false CXX=/bin/false
./oxlift "$LIB_LANG" "${args[@]}" --api-header "$LIB_HEADER" $LIB_SOURCES -- $LIB_FLAGS || exit $?
fi
if [ -n "${CRATE_TRANSLATE_ONLY:-}" ]; then
  echo "== translated: $out (${pkgs[*]})"
  exit 0
fi

fail=0
n=0
pass() { echo "pass $*"; n=$((n + 1)); }
flunk() { echo "FAIL $*"; n=$((n + 1)); fail=$((fail + 1)); }

for p in "${pkgs[@]}"; do
  d=$out/$p
  # 1. no C sources, no cc, no path dependencies (LIB_CRATE2: on LIB_CRATE)
  csrc=$(find "$d/src" -name '*.c' -o -name '*.h' -o -name '*.cpp' | sed "s#^$d/##")
  paths=$(grep 'path = ' "$d/Cargo.toml" || true)
  want=""
  [ "$p" != "$LIB_CRATE" ] && want=$(grep -x "$LIB_CRATE = { version = \"=[0-9.]*\", path = \"../$LIB_CRATE\" }" "$d/Cargo.toml" || echo missing)
  if [ -z "$csrc" ] && ! grep -q '^cc = ' "$d/Cargo.toml" && [ "$paths" = "$want" ]; then
    pass "$p: no C (no C source, no cc build-dependency, no path dependencies${want:+ but the one on $LIB_CRATE}; CC=/bin/false)"
  else
    flunk "$p: no C: csrc=[$csrc] cc=[$(grep '^cc = ' "$d/Cargo.toml" || true)] path=[$paths]"
  fi

  # 2. no unsafe, the allowed dependencies, and file permissions
  mod_perm=644
  [ "$p" = "$LIB_CRATE" ] && mod_perm=$(stat -c '%a' "$d/src/$LANG_RUNTIME_IN_CRATE/mod.rs" 2>/dev/null || echo missing)
  if python3 - "$d" "$p" "$LIB_CRATE" <<'PY' > "$check/$p.unsafe.log" 2>&1 && [ "$mod_perm" = "644" ]; then
import os, re, sys

out, pkg, first = sys.argv[1:4]
src = os.path.join(out, "src")

def strip_comments_and_strings(s):
    res, i, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if s.startswith("//", i):
            j = s.find("\n", i)
            i = n if j < 0 else j
            res.append(" ")
        elif s.startswith("/*", i):
            d, j = 1, i + 2
            while j < n and d:
                if s.startswith("/*", j):
                    d, j = d + 1, j + 2
                elif s.startswith("*/", j):
                    d, j = d - 1, j + 2
                else:
                    j += 1
            i = j
            res.append(" ")
        elif (c in ('"',) or (s[i:i+2] in ('b"', 'c"') and (i == 0 or not (s[i-1].isalnum() or s[i-1] == '_')))):
            j = i + (2 if c != '"' else 1)
            while j < n and s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            i = j + 1
            res.append(" ")
        elif s[i:i+2] in ('r"', 'r#') or s[i:i+3] in ('br"', 'br#', 'cr"', 'cr#'):
            m = re.match(r'(?:b|c)?r(#*)"', s[i:])
            if m and (i == 0 or not (s[i-1].isalnum() or s[i-1] == '_')):
                hashes = m.group(1)
                j = s.find('"' + hashes, i + m.end())
                i = n if j < 0 else j + 1 + len(hashes)
                res.append(" ")
            else:
                res.append(c)
                i += 1
        elif c == "'" and i + 1 < n and (s[i+1] == '\\' or (i + 2 < n and s[i+2] == "'")):
            j = i + 1
            if s[j] == '\\':
                j = s.find("'", j + 2) + 1
            else:
                j += 2
            i = j
            res.append(" ")
        else:
            res.append(c)
            i += 1
    return "".join(res)

# no unsafe anywhere (D39): the root forbids it, so nothing in
# the crate can allow it again; no Rust file of the package has the keyword
lib = open(os.path.join(src, "lib.rs")).read()
if not re.search(r"^#!\[forbid\(unsafe_code\)\]$", lib, re.M):
    sys.exit("lib.rs: the root does not say #![forbid(unsafe_code)]")
rt = os.environ["LANG_RUNTIME_IN_CRATE"]
crt_files = [f"{rt}/{f}" for f in os.environ["LANG_RUNTIME_FILES"].split()] if pkg == first else []
for rel in crt_files:
    if not os.path.isfile(os.path.join(src, rel)):
        sys.exit(f"missing src/{rel}")
files = []
for top in ("src", "tests"):
    for d, dirs, fs in os.walk(os.path.join(out, top)):
        dirs[:] = sorted(x for x in dirs if x != "target")
        files += sorted(os.path.relpath(os.path.join(d, f), out) for f in fs if f.endswith(".rs"))
if os.path.isfile(os.path.join(out, "build.rs")):
    files.append("build.rs")
for rel in files:
    txt = open(os.path.join(out, rel)).read()
    cleaned = strip_comments_and_strings(txt)
    lvl = re.search(r"\b(allow|warn|deny|expect)\s*\(\s*unsafe_code\b", cleaned)
    if lvl:
        sys.exit(f"{rel}: {lvl.group(1)}(unsafe_code) under the root's forbid")
    if re.search(r"\bunsafe\b", cleaned):
        sys.exit(f"{rel} contains the keyword unsafe")
    if rel in [f"src/{f}" for f in crt_files if not f.endswith("/mod.rs")] and "crate::" in cleaned:
        sys.exit(f"{rel} still contains crate::")
print(f"{len(files)} Rust files without unsafe")

# the dependencies: the package's allowed list only (libs/LIB/lib.py,
# SAFE_DEPS; the first crate: the operating system)
sys.path.insert(0, "core")
from repo import check_deps
err = check_deps(pkg, open(os.path.join(out, "Cargo.toml")).read())
if err:
    sys.exit(f"Cargo.toml: {err}")

# the runtime's OS layer is posix.rs over std and a few crates: no
# module of the programs' (host.rs) or of the old OS calls (sys.rs)
if crt_files:
    extra = sorted(set(os.listdir(os.path.join(src, rt))) - {f[len(rt) + 1:] for f in crt_files})
    if extra:
        sys.exit(f"src/{rt} has files beyond the runtime's: {extra}")
PY
    pass "$p: no unsafe (the root forbids unsafe_code; $(head -1 "$check/$p.unsafe.log"); dependencies: the allowed list$([ "$p" = "$LIB_CRATE" ] && echo "; $LANG_RUNTIME_IN_CRATE/mod.rs mode $mod_perm"))"
  else
    flunk "$p: no unsafe ($LANG_RUNTIME_IN_CRATE/mod.rs mode $mod_perm): $(cat "$check/$p.unsafe.log")"
  fi
done

# The crates and their tests build without a warning, on the pinned Rust. (All
# that builds in $out/target has the flag: another one builds it all anew. Cargo
# gives it no say over the dependencies from crates.io.)
export RUSTFLAGS="-Dwarnings"

if [ -n "${CRATE_CHECK_ONLY:-}" ]; then
  for p in "${pkgs[@]}"; do
    if CARGO_TARGET_DIR=$out/target cargo check --tests --release $CARGO_OFFLINE --quiet --manifest-path "$out/$p/Cargo.toml" \
         > "$check/$p.check.log" 2>&1; then
      pass "$p: check (the crate and its tests: cargo check)"
    else
      flunk "$p: check (see $check/$p.check.log)"; tail -25 "$check/$p.check.log"
    fi
  done
  echo "== $((n - fail)) passed, $fail failed (checked only: $out)"
  [ "$fail" -eq 0 ]; exit
fi

# 3. tests (current rustc; one target folder: LIB_CRATE2 reuses LIB_CRATE's build)
for p in "${pkgs[@]}"; do
  if CARGO_TARGET_DIR=$out/target cargo test --release $CARGO_OFFLINE --quiet --manifest-path "$out/$p/Cargo.toml" > "$check/$p.test.log" 2>&1; then
    pass "$p: tests ($(grep -E '^test result' "$check/$p.test.log" | awk '{ s += $4 } END { print s }') passed)"
  else
    flunk "$p: tests (see $check/$p.test.log)"; tail -25 "$check/$p.test.log"
  fi
  # and with the runtime's own features, which change what is under everything
  if [ -n "${LANG_RUNTIME_FEATURES:-}" ]; then
    if CARGO_TARGET_DIR=$out/target cargo test --release $CARGO_OFFLINE --quiet --manifest-path "$out/$p/Cargo.toml" \
         --features "$LANG_RUNTIME_FEATURES" > "$check/$p.test.runtime.log" 2>&1; then
      pass "$p: tests with $LANG_RUNTIME_FEATURES ($(grep -E '^test result' "$check/$p.test.runtime.log" | awk '{ s += $4 } END { print s }') passed)"
    else
      flunk "$p: tests with $LANG_RUNTIME_FEATURES (see $check/$p.test.runtime.log)"; tail -25 "$check/$p.test.runtime.log"
    fi
  fi
  rm -f "$out/$p/Cargo.lock"
done

# 3b. the cookbook: every example runs
for p in "${pkgs[@]}"; do
  ok=0 bad=""
  compgen -G "$out/$p/examples/*.rs" > /dev/null || continue     # (a crate without examples)
  for e in "$out/$p"/examples/*.rs; do
    x=$(basename "$e" .rs)
    if CARGO_TARGET_DIR=$out/target cargo run --release $CARGO_OFFLINE --quiet --manifest-path "$out/$p/Cargo.toml" --example "$x" \
        >> "$check/$p.examples.log" 2>&1; then
      ok=$((ok + 1))
    else
      bad="$bad $x"
    fi
  done
  rm -f "$out/$p/Cargo.lock"
  if [ -z "$bad" ] && [ "$ok" -gt 0 ]; then
    pass "$p: examples ($ok run)"
  else
    flunk "$p: examples (failed:$bad; see $check/$p.examples.log)"; tail -25 "$check/$p.examples.log"
  fi
done

unset RUSTFLAGS     # (another Rust may warn of more: that is no fault)

# Stage clean package copies (only packaged crate files) for steps 4-7,
# side by side as in the repository (LIB_CRATE2's path dependency).
for p in "${pkgs[@]}"; do
  mkdir -p "$check/pkg/$p"
  for item in Cargo.toml README.md LICENSE-MIT LICENSE-APACHE NOTICE ${LIB_NOTICE:-} src tests examples; do
    [ -e "$out/$p/$item" ] && cp -r "$out/$p/$item" "$check/pkg/$p/$item"
  done
done

for p in "${pkgs[@]}"; do
  pd=$check/pkg/$p
  # 4. cargo package --list + licence + the notice (+ the folded runtime's files)
  ( cd "$pd" && cargo package --list $CARGO_OFFLINE --allow-dirty > "$check/$p.package-list.txt" 2>"$check/$p.package-list.err" )
  list_rc=$?
  rm -f "$pd/Cargo.lock"
  lic=$(sed -n 's/^license = "\(.*\)"$/\1/p' "$pd/Cargo.toml")
  files="LICENSE-MIT LICENSE-APACHE NOTICE ${LIB_NOTICE:-} src/lib.rs"
  [ -n "${LIB_DOCS:-}" ] && files="$files README.md"
  [ "$p" = "$LIB_CRATE" ] && files="$files src/api_consts.rs $(for f in $LANG_RUNTIME_FILES; do printf ' src/%s/%s' "$LANG_RUNTIME_IN_CRATE" "$f"; done)"
  nofile=$(for f in $files; do grep -qx "$f" "$check/$p.package-list.txt" || echo "$f"; done)
  if [ $list_rc -eq 0 ] && [ "$lic" = "MIT OR Apache-2.0" ] && [ -z "$nofile" ] &&
     { [ -z "${LIB_NOTICE:-}" ] || grep -q "$LIB_NOTICE_CHECK" "$pd/$LIB_NOTICE"; } &&
     [ "$(sed -n 1p "$pd/NOTICE")" = "$p" ] && grep -qxF "$copyright" "$pd/NOTICE" &&
     grep -q "^Translated from $LIB_TITLE $LIB_UPSTREAM_VERSION by oxlift " "$pd/NOTICE" &&
     grep -q "^authors = " "$pd/Cargo.toml" && ! grep -rL --include='*.rs' -m1 "@generated by oxlift" "$pd/src" | grep -v "/$LANG_RUNTIME_IN_CRATE/" | grep -q .; then
    pass "$p: package & licence ($lic; $(wc -l < "$check/$p.package-list.txt") files packaged incl. LICENSE-MIT, LICENSE-APACHE, NOTICE${LIB_NOTICE:+, $LIB_NOTICE}$([ "$p" = "$LIB_CRATE" ] && echo ", src/$LANG_RUNTIME_IN_CRATE/*"))"
  else
    flunk "$p: package & licence: list_rc=$list_rc license='$lic'; missing=[$nofile] (see $check/$p.package-list.err)"
    tail -10 "$check/$p.package-list.err" 2>/dev/null
  fi

  # 5. minimum Rust (RUST_MIN_VERSION)
  rv=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' "$pd/Cargo.toml")
  ( cd "$pd" && CARGO_TARGET_DIR=$check/min-target \
      cargo "+$RUST_MIN_VERSION" test --release $CARGO_OFFLINE --quiet > "$check/$p.test.min.log" 2>&1 )
  min_rc=$?
  rm -f "$pd/Cargo.lock"
  if [ "$rv" = "$RUST_MIN_VERSION" ] && [ "$min_rc" = 0 ]; then
    pass "$p: minimum Rust (rust-version $rv; tests pass with rustc $(rustup run "$RUST_MIN_VERSION" rustc --version | cut -d' ' -f2): $(grep -E '^test result' "$check/$p.test.min.log" | awk '{ s += $4 } END { print s }') passed)"
  else
    flunk "$p: minimum Rust: rust-version '$rv', lock $RUST_MIN_VERSION; tests exit $min_rc (see $check/$p.test.min.log)"
    tail -25 "$check/$p.test.min.log" 2>/dev/null
  fi

  # 6. other target (OTHER_TARGET refused by compile_error!)
  ( cd "$pd" && CARGO_TARGET_DIR=$check/other-target \
      cargo check --lib $CARGO_OFFLINE --quiet --target "$OTHER_TARGET" > "$check/$p.check.other.log" 2>&1 )
  other_rc=$?
  rm -f "$pd/Cargo.lock"
  first=$(grep -m1 '^error' "$check/$p.check.other.log" || true)
  if [ "$other_rc" != 0 ] && grep -q 'it cannot be built for another target' <<< "$first"; then
    pass "$p: other target ($OTHER_TARGET refused: ${first:0:80}...)"
  else
    flunk "$p: other target: $OTHER_TARGET exit $other_rc, first error: [$first] (see $check/$p.check.other.log)"
    tail -15 "$check/$p.check.other.log" 2>/dev/null
  fi

  # 7. documentation (cargo doc --no-deps) + LIB_CRATE2: its features (LIB_FEATURES2)
  ( cd "$pd" && CARGO_TARGET_DIR=$check/doc-target RUSTDOCFLAGS=-Dwarnings \
      cargo doc --no-deps --quiet $CARGO_OFFLINE > "$check/$p.doc.log" 2>&1 )
  doc_rc=$?
  rm -f "$pd/Cargo.lock"
  feat_rc=0 feats=""
  if [ "$p" = "${LIB_CRATE2:-}" ] && [ -n "${LIB_FEATURES2:-}" ]; then
    feats=$LIB_FEATURES2
    ( cd "$pd" && CARGO_TARGET_DIR=$check/feat-target \
        cargo check --lib $CARGO_OFFLINE --quiet --features "$feats" > "$check/$p.feat.log" 2>&1 )
    feat_rc=$?
    rm -f "$pd/Cargo.lock"
  fi
  if [ "$doc_rc" -eq 0 ] && [ -f "$check/doc-target/doc/${p//-/_}/index.html" ] &&
     { [ -z "${LIB_DOCS:-}" ] || tr '\n' ' ' < "$check/doc-target/doc/${p//-/_}/index.html" | grep -q 'translated to Rust by a program'; } && [ "$feat_rc" -eq 0 ]; then
    pass "$p: documentation${feats:+ & features} (cargo doc --no-deps OK${LIB_DOCS:+; its first screen the front page}${feats:+; $feats OK})"
  else
    flunk "$p: documentation${feats:+ & features}: doc_rc=$doc_rc feat_rc=$feat_rc (see $check/$p.doc.log${feats:+, $check/$p.feat.log})"
    tail -10 "$check/$p.doc.log" ${feats:+"$check/$p.feat.log"} 2>/dev/null
  fi
done

echo "== $((n - fail)) passed, $fail failed ($out: ${pkgs[*]}, $(du -sh --exclude=target "$check/pkg" | cut -f1))"
[ "$fail" -eq 0 ]
