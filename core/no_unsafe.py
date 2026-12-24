#!/usr/bin/env python3
"""No `unsafe` in the crates, and none under them but what a list names.

  no_unsafe.py check CRATES [--write] [--newest] [--target T ...]
        CRATES holds the library's packages side by side. For each target in
        toolchain.lock's CRATE_TARGETS the last package (LIB_CRATE2, or
        LIB_CRATE) is checked by cargo with its default features and every
        crate of its tree is counted (core/no_unsafe: after macro expansion);
        what is found must be the library's list to the letter. Then the
        packages themselves with all their features, on each target. The
        first look is at the debug build and at the release build: code can
        be in one of them only.
        --write   the list as found (to be read before it is committed)
        --newest  the dependencies' newest versions, not the list's: more
                  `unsafe` than the list has, or a new crate with some, fails
  no_unsafe.py shorter OLD NEW
        two lists: no package may have more `unsafe` in NEW than in OLD
  no_unsafe.py test
        this check, tried on small crates made for it

The list (libs/LIB/unsafe.txt), for each target a line for each crate:
`PACKAGE VERSION crate|build COUNT`; `build` is what runs while the crate is
built. The library's own packages have the version `own`. A crate that is not
in the list, another version, another count, and a line for what is no longer
there all fail. The versions are also what the check is made with, so it gives
the same answer tomorrow. The aim is a list of zeros; it only gets shorter.

What it cannot see: Rust's own library and compiler, which are trusted; the
optional features' crates; and the versions a user's cargo takes, which
--newest looks at. Python's standard library only."""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOL = os.path.join(ROOT, "core", "no_unsafe")
HEAD = """# Every crate under this library's crates, for each target, and how many times
# `unsafe` is in it after macro expansion (core/no_unsafe.py; the gate
# `no_unsafe` compares). The aim is a list of zeros. It only gets shorter: a
# change that adds `unsafe` is refused.
# PACKAGE VERSION crate|build COUNT
"""


class Failed(Exception):
    pass


def run(cmd, cwd=None, env=None):
    r = subprocess.run(cmd, cwd=cwd, env=dict(os.environ, **(env or {})), stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise Failed(f"{' '.join(cmd[:4])}: exit {r.returncode}\n" + "\n".join(r.stdout.splitlines()[-25:]))
    return r.stdout


def offline():
    return os.environ.get("CARGO_OFFLINE", "").split()


def tool():
    out = os.path.join(os.environ.get("NO_UNSAFE_BUILD") or os.path.join(ROOT, "build", "no_unsafe"))
    run(["cargo", "build", "--release", "--quiet", "--locked", *offline(), "--target-dir", out], cwd=TOOL)
    return os.path.join(out, "release", "no-unsafe")


def read_list(path):
    """{target: {(package, version, kind): count}}"""
    out, at = {}, None
    with open(path) as f:
        for n, line in enumerate(f, 1):
            line = line.split("#")[0].strip()
            if not line:
                continue
            m = re.fullmatch(r"\[(\S+)\]", line)
            if m:
                at = out.setdefault(m[1], {})
                continue
            m = re.fullmatch(r"(\S+) (\S+) (crate|build) (\d+)", line)
            if not m or at is None or (m[1], m[2], m[3]) in at:
                raise Failed(f"{path}:{n}: not a line of the list: {line}")
            at[m[1], m[2], m[3]] = int(m[4])
    return out


def write_list(path, found):
    with open(path, "w") as f:
        f.write(HEAD)
        for target, crates in found.items():
            f.write(f"\n[{target}]\n" + "".join(f"{' '.join(k)} {n}\n" for k, n in sorted(crates.items())))


def package(d):
    with open(os.path.join(d, "Cargo.toml"), "rb") as f:
        return tomllib.load(f)["package"]["name"]


def features(d):
    """Every feature of the package in d, those its optional dependencies make included."""
    with open(os.path.join(d, "Cargo.toml"), "rb") as f:
        m = tomllib.load(f)
    out = set(m.get("features", {}))
    named = {x[4:] for v in m.get("features", {}).values() for x in v if x.startswith("dep:")}
    for table in [m, *m.get("target", {}).values()]:
        out |= {k for k, v in table.get("dependencies", {}).items() if isinstance(v, dict) and v.get("optional")} - named
    return sorted(out)


def look(wrapper, dirs, target, pins, every=False):
    """{(package, version, kind): count} of dirs' last package and all under
    it, with its default features or with every one."""
    own = [package(d) for d in dirs]
    with tempfile.TemporaryDirectory(prefix="no-unsafe-") as t:
        # a package of nothing, which holds the versions: `=` for each
        # crate of the list
        deps = (f'{own[-1]} = {{ path = {json.dumps(os.path.abspath(dirs[-1]))}, '
                f'features = {json.dumps(features(dirs[-1]) if every else [])} }}\n')
        deps += "".join(f'pin{i} = {{ package = "{p}", version = "={v}", default-features = false }}\n'
                        for i, (p, v) in enumerate(sorted({k[:2] for k in pins if k[1] != "own"})))
        os.makedirs(os.path.join(t, "src"))
        open(os.path.join(t, "src", "lib.rs"), "w").close()
        with open(os.path.join(t, "Cargo.toml"), "w") as f:
            f.write(f'[package]\nname = "no-unsafe-probe"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n[dependencies]\n{deps}')
        log = os.path.join(t, "log")
        os.makedirs(log)
        run(["cargo", "generate-lockfile", "--quiet", *offline()], cwd=t)
        what = ["-p", own[-1], "--target", target]
        # (with every feature only our own packages are judged, so only they
        # are expanded, once: what of them is in one build only has been seen)
        for profile in ([],) if every else ([], ["--release"]):
            run(["cargo", "check", "--quiet", "--locked", *offline(), *what, *profile], cwd=t,
                env={"RUSTC_WRAPPER": wrapper, "NO_UNSAFE_LOG": log, "NO_UNSAFE_ONLY": " ".join(own) if every else "", "CARGO_TARGET_DIR": os.path.join(t, "target"),
                     "RUSTFLAGS": "", "CARGO_ENCODED_RUSTFLAGS": "", "CARGO_INCREMENTAL": "0"})
        found = {}
        for name in os.listdir(log):
            with open(os.path.join(log, name)) as f:
                p, v, kind, n = f.read().split()
            k = (p, "own" if p in own else v, kind)
            found[k] = max(found.get(k, 0), int(n))
        # nothing passes unseen: cargo's own word on what is in the tree
        tree = run(["cargo", "tree", "--quiet", "--locked", *offline(), *what, "-e", "normal", "--prefix", "none",
                    "--format", "{p}"], cwd=t)
        want = set(own) if every else {l.split()[0] for l in tree.splitlines() if l.strip()}
        # (a procedural macro is in the tree and runs while the crate is built)
        missed = want - {k[0] for k in found}
        if missed or not want:
            raise Failed(f"{target}: not looked at: {', '.join(sorted(missed)) or 'anything'}")
        # a native library is code nobody here has looked at
        meta = json.loads(run(["cargo", "metadata", "--quiet", "--format-version", "1", "--locked", *offline(),
                               "--filter-platform", target], cwd=t))
        native = {p["name"]: p["links"] for p in meta["packages"] if p.get("links") and p["name"] in want}
        for (p, v, kind) in [k for k in found if k[0] in native and k[2] == "crate"]:
            found[p, v, kind] += 1
    return found


def differences(target, listed, found):
    out = []
    for k in sorted(set(listed) | set(found)):
        if k not in listed:
            out.append(f"{target}: {' '.join(k)}: {found[k]}, and not in the list")
        elif k not in found:
            out.append(f"{target}: {' '.join(k)}: in the list and not in the tree")
        elif listed[k] != found[k]:
            out.append(f"{target}: {' '.join(k)}: {found[k]}, the list says {listed[k]}")
    return out


def by_package(crates):
    out = {}
    for (p, _, kind), n in crates.items():
        out[p, kind] = out.get((p, kind), 0) + n
    return out


def longer(old, new):
    """What of `unsafe` new has beyond old: whatever the versions."""
    out = []
    for target, crates in new.items():
        was = by_package(old.get(target, {}))
        if target not in old and old:
            # (a target added: what the others have is the measure)
            for o in old.values():
                for k, n in by_package(o).items():
                    was[k] = max(was.get(k, 0), n)
        for (p, kind), n in sorted(by_package(crates).items()):
            if n > was.get((p, kind), 0):
                out.append(f"{target}: {p} {kind}: {n}, was {was.get((p, kind), 0)}")
    out += [f"{t}: no longer checked" for t in old if t not in new]
    return out


def check(dirs, listfile, targets, write=False, newest=False, wrapper=None):
    """The problems found (none: as the list says)."""
    wrapper = wrapper or tool()
    listed = read_list(listfile) if os.path.exists(listfile) else {}
    own = {package(d) for d in dirs}
    with ThreadPoolExecutor(max(1, int(os.environ.get("JOBS") or 2) // 2)) as pool:
        found = dict(zip(targets, pool.map(lambda t: look(wrapper, dirs, t, {} if newest or write else listed.get(t, {})), targets)))
    for t, crates in found.items():
        some = {k[0]: n for k, n in crates.items() if n}
        print(f"{t}: {len(crates)} looked at, `unsafe` {sum(crates.values())} times"
              + (f" ({', '.join(f'{p} {n}' for p, n in sorted(some.items()))})" if some else ""))
    if write:
        write_list(listfile, found)
        return []
    bad = longer({t: listed.get(t, {}) for t in targets}, found) if newest else \
        [d for t in targets for d in differences(t, listed.get(t, {}), found[t])]
    if not newest:
        bad += [f"{t}: in the list, and not a target of toolchain.lock" for t in listed if t not in targets]
    # our own packages: every feature, and nothing the default ones do not have
    with ThreadPoolExecutor(max(1, int(os.environ.get("JOBS") or 2) // 2)) as pool:
        every = dict(zip(targets, pool.map(lambda t: look(wrapper, dirs, t, {}, every=True), targets)))
    for t, crates in every.items():
        for (p, v, kind), n in sorted(crates.items()):
            if p in own and n > found[t].get((p, v, kind), 0):
                bad.append(f"{t}, all features: {p} {kind}: {n}")
    return bad


def test():
    """Small crates: what must pass passes, and each planted fault is seen."""
    wrapper, host = tool(), run(["rustc", "-vV"]).split("host: ")[1].split()[0]
    n = bad = 0

    def crate(d, name, text, deps="", more=()):
        links = 'links = "z"\n' if any(rel == "build.rs" and "link-lib" in s for rel, s in more) else ""
        os.makedirs(os.path.join(d, name, "src"))
        with open(os.path.join(d, name, "Cargo.toml"), "w") as f:
            f.write(f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n{links}[features]\nmore = []\n[dependencies]\n{deps}')
        for rel, s in (("src/lib.rs", text), *more):
            with open(os.path.join(d, name, rel), "w") as f:
                f.write(s)

    CLEAN = "#![forbid(unsafe_code)]\n#[derive(Clone, Copy, PartialEq)] pub enum E { A(u8), B(u8) }\n"
    CELL = "::std::cell::UnsafeCell<u8>"
    cases = [
        ("nothing planted", CLEAN, "pub fn g() {}", (), None),
        ("unsafe in a dependency", CLEAN, "pub fn g() { unsafe { std::hint::unreachable_unchecked() } }", (), "under"),
        ("unsafe by a dependency's macro, under forbid", CLEAN + "under::m!();",
         f"#[macro_export] macro_rules! m {{ () => {{ pub struct S({CELL}); unsafe impl Sync for S {{}} }} }}", (), "top"),
        ("unsafe by std's macro, under forbid", CLEAN + "thread_local!(static T: String = String::new());", "", (), "top"),
        ("a foreign block of an older edition", CLEAN, "extern \"C\" { pub fn abs(x: i32) -> i32; }", (), "under"),
        ("unsafe in a build script", CLEAN, "", (("build.rs", "fn main() { unsafe { std::hint::assert_unchecked(true) } }"),), "under"),
        ("a native library", CLEAN, "", (("build.rs", "fn main() { println!(\"cargo:rustc-link-lib=z\") }"),), "under own crate"),
        ("unsafe in the release build only", CLEAN, "#[cfg(not(debug_assertions))] pub fn f() { unsafe { std::hint::assert_unchecked(true) } }", (), "under"),
        ("unsafe in the debug build only", CLEAN, "#[cfg(debug_assertions)] pub fn f() { unsafe { std::hint::assert_unchecked(true) } }", (), "under"),
        ("the process's own memory written as a file", CLEAN + "pub fn f() { let _ = std::fs::write(\"/proc/self/mem\", [0]); }", "", (), "top"),
        ("unsafe behind a feature of our own", "#[cfg(feature = \"more\")] pub fn f() { unsafe { std::hint::assert_unchecked(true) } }", "", (), "top"),
    ]
    for what, top, under, more, where in cases:
        with tempfile.TemporaryDirectory(prefix="no-unsafe-test-") as t:
            crate(t, "under", under, more=more)
            crate(t, "top", top, 'under = { path = "../under" }\n')
            lst = os.path.join(t, "unsafe.txt")
            write_list(lst, {host: {("top", "own", "crate"): 0, ("under", "own", "crate"): 0}})
            sys.stdout.flush()
            got = check([os.path.join(t, "under"), os.path.join(t, "top")], lst, [host], wrapper=wrapper)
            ok = not got if where is None else any(where in g for g in got)
        n, bad = n + 1, bad + (not ok)
        print(f"{'pass' if ok else 'FAIL'} {what}: {got or 'as the list'}")
    a, b = ("nix", "0.32.0", "crate"), ("nix", "0.33.0", "crate")
    for what, ok in (
            ("the same amount in another version", not longer({"t": {a: 5}}, {"t": {b: 5}})),
            ("more in another version", longer({"t": {a: 5}}, {"t": {b: 6}})),
            ("a new crate with some", longer({"t": {}}, {"t": {a: 1}})),
            ("a new crate without", not longer({"t": {}}, {"t": {a: 0}})),
            ("a target dropped", longer({"t": {a: 5}, "u": {}}, {"t": {a: 5}})),
            ("another version is a difference", differences("t", {a: 5}, {b: 5})),
            ("less is a difference too", differences("t", {a: 5}, {a: 4}))):
        n, bad = n + 1, bad + (not ok)
        print(f"{'pass' if ok else 'FAIL'} the lists: {what}")
    print(f"== {n - bad} passed, {bad} failed")
    return bad


def main(a):
    if a == ["test"]:
        return 1 if test() else 0
    if len(a) == 3 and a[0] == "shorter":
        bad = longer(read_list(a[1]), read_list(a[2]))
    elif len(a) >= 2 and a[0] == "check":
        opts, targets = a[2:], []
        while "--target" in opts:
            i = opts.index("--target")
            targets.append(opts[i + 1])
            del opts[i:i + 2]
        if set(opts) - {"--write", "--newest"}:
            sys.exit(__doc__)
        env = os.environ
        dirs = [os.path.join(a[1], p) for p in (env["LIB_CRATE"], env.get("LIB_CRATE2")) if p]
        lst = os.path.join(ROOT, "libs", env["OXLIFT_LIB"], "unsafe.txt")
        bad = check(dirs, lst, targets or env["CRATE_TARGETS"].split(), "--write" in opts, "--newest" in opts)
    else:
        sys.exit(__doc__)
    for b in bad:
        print(f"FAIL {b}")
    print("== FAIL: `unsafe` that the list does not have, or a list that is out of date" if bad else
          "== pass: no `unsafe` but what the list says")
    return 1 if bad else 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Failed as e:
        print(e)
        print("== FAIL: the check itself")
        sys.exit(2)
