#!/usr/bin/env python3
"""A library's crates, looked at as crates.io and docs.rs will take them,
before a release publishes them.

  publish_check.py DIR [--no-docs]

DIR is a checkout of the library's repository (crates/, README.md, docs/);
nothing in it is changed. A copy of its committed files is made a workspace,
so that a crate finds the other one that is not on crates.io yet, and there:

1. The dry run: `cargo publish --workspace --dry-run`: every crate is packed,
   and built from its package, against the other one's package.
2. Each package: the README the manifest names, to the letter; the licences
   and the notices; nothing but Rust under src/ and tests/ beside them; no
   private file (core/confidential.py); under crates.io's 10 MB. The links
   of the README lead somewhere on crates.io (core/written.py).
3. Each manifest: what crates.io refuses and a dry run does not look at (a
   description too long, more than 5 keywords or one of more than 20
   characters, a category it does not have), and that nothing a reader looks
   for is left out: description, licence, repository, homepage, README.
4. The documentation, as docs.rs builds it: the packages, not the checkout,
   with [package.metadata.docs.rs]'s target and features, by a nightly Rust
   with `--cfg docsrs` (the present Rust without that, if there is no
   nightly, and it is said); a warning is an error here.

If README.md or docs/ still have a block "until the release" (core/factory.py)
that is said: the commit is not the one a release publishes. In the commit of
a release, whose changelog has the crates' version closed, it is a fault.
It takes the network (crates.io's index), some minutes and about 3 GB of
memory. CARGO_BUILD_JOBS limits its builds. Python's standard library only."""
import json
import os
import re
import resource
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "core"))
from factory import is_a_release, release_texts  # noqa: E402
from written import published_links  # noqa: E402

LIMIT = 10 * 1024 * 1024        # crates.io's, for a package
# what a package has beside its Rust: Cargo's own files, the licences, the notices
CARGOS = {"Cargo.toml", "Cargo.toml.orig", "Cargo.lock", ".cargo_vcs_info.json"}
LICENCES = {"LICENSE-MIT", "LICENSE-APACHE", "NOTICE"}
CODE = re.compile(r"(src|tests)/(\w+/)*\w+\.rs")


def run(cmd, cwd, env=None):
    """The command's exit code and what it says."""
    r = subprocess.run(cmd, cwd=cwd, env=dict(os.environ, **(env or {})), stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, text=True)
    return r.returncode, r.stdout


def tail(text, n=25):
    return "\n".join(text.splitlines()[-n:])


def known_categories():
    """crates.io's categories, or None when it does not answer."""
    ask = urllib.request.Request("https://crates.io/api/v1/category_slugs", headers={"User-Agent": "publish-check"})
    try:
        with urllib.request.urlopen(ask, timeout=30) as r:
            return {c["slug"] for c in json.load(r)["category_slugs"]}
    except (OSError, ValueError, KeyError) as e:
        print(f"note: crates.io does not tell its categories ({e}): the manifests' are not compared with them")
        return None


def manifest_faults(package, categories=None):
    """What crates.io would refuse in a [package] table, and what is left
    out. categories: the ones it has (None: not looked at)."""
    bad = [f"no {k}" for k in ("description", "license", "repository", "homepage", "readme", "keywords", "categories")
           if not package.get(k)]
    if len(package.get("description", "").encode()) > 1000:
        bad.append("the description has more than crates.io's 1000 characters")
    words = package.get("keywords", [])
    if len(words) > 5:
        bad.append(f"{len(words)} keywords, crates.io takes 5")
    bad += [f"the keyword {w!r}: crates.io takes at most 20 of a-z, 0-9, _, - and +, the first a letter or a digit" for w in words
            if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_+-]{0,19}", w)]
    if len(package.get("categories", [])) > 5:
        bad.append(f"{len(package['categories'])} categories, crates.io takes 5")
    if categories is not None:
        bad += [f"crates.io has no category {c!r}" for c in package.get("categories", []) if c not in categories]
    return bad


def package_faults(names, readme, notices):
    """What is missing in a package's files or does not belong there."""
    need = {"Cargo.toml", "src/lib.rs", readme} | LICENCES | set(notices)
    bad = [f"{n} is missing" for n in sorted(need - set(names))]
    bad += [f"{n} does not belong there" for n in sorted(set(names) - need - CARGOS) if not CODE.fullmatch(n)]
    return bad


def nightly():
    """The newest nightly Rust of this machine (rustup), or None."""
    try:
        code, out = run(["rustup", "toolchain", "list"], ROOT)
    except OSError:
        return None
    found = [l.split()[0] for l in out.splitlines() if l.startswith("nightly")] if code == 0 else []
    # (`nightly` itself is the one kept up to date; the others carry their date)
    return max(found, key=lambda n: (not re.match(r"nightly-\d", n), n), default=None)


def main(argv):
    args = [a for a in argv[1:] if not a.startswith("-")]
    opts = [a for a in argv[1:] if a.startswith("-")]
    if len(args) != 1 or set(opts) - {"--no-docs"}:
        sys.exit(__doc__)
    d = os.path.abspath(args[0])
    bad = []

    def say(what, faults):
        print(("FAIL " if faults else "pass ") + what + "".join(f"\n  {f}" for f in faults), flush=True)
        bad.extend(faults)

    with tempfile.TemporaryDirectory(prefix="publish-check-") as tmp:
        ws = os.path.join(tmp, "workspace")
        os.mkdir(ws)
        # (the commit, as a publication from a clean checkout takes it: not a
        # build's products, nor a file git does not know)
        tar = os.path.join(tmp, "tree.tar")
        code, out = run(["git", "-C", d, "archive", "-o", tar, "HEAD"], d)
        if code:
            sys.exit(f"publish_check.py: {d}: {out.strip()}")
        with tarfile.open(tar) as t:
            t.extractall(ws, filter="data")
        commit = run(["git", "-C", d, "log", "-1", "--format=%h %s"], d)[1].strip()
        print(f"== {d}: {commit}")
        if run(["git", "-C", d, "status", "--porcelain"], d)[1].strip():
            print("note: the checkout has changes that are not committed: they are not looked at")
        try:
            until = [f"{os.path.relpath(p, ws)} still says what is true until the release" for p in release_texts(ws)]
            if is_a_release(ws):
                say("the texts say what is true from the release on", until)
            else:
                print("note: not the commit of a release: the changelog's unreleased part is not closed under the crates' version")
                print("".join(f"note: {u}\n" for u in until), end="")
        except ValueError as e:
            say("the texts that change with the release", [str(e)])

        crates = sorted(os.listdir(os.path.join(ws, "crates")))
        manifests = {}
        for c in crates:
            with open(os.path.join(ws, "crates", c, "Cargo.toml"), "rb") as f:
                manifests[c] = tomllib.load(f)
        with open(os.path.join(ws, "Cargo.toml"), "w") as f:
            f.write('[workspace]\nresolver = "3"\nmembers = ["crates/*"]\n')

        categories = known_categories()
        for c in crates:
            p = manifests[c]["package"]
            say(f"{c}: the manifest (keywords: {', '.join(p.get('keywords', []))}; categories: {', '.join(p.get('categories', []))})",
                manifest_faults(p, categories))

        start = time.time()
        code, out = run(["cargo", "publish", "--workspace", "--dry-run"], ws, {"CARGO_TARGET_DIR": os.path.join(tmp, "target")})
        # (the members' [profile.release] is for who builds them alone)
        warned = [l for l in out.splitlines() if l.startswith("warning:") and "profiles for the non root package" not in l
                  and "aborting upload due to dry run" not in l]
        say(f"cargo publish --workspace --dry-run ({', '.join(crates)}; {time.time() - start:.0f} s)",
            ([f"exit {code}:\n" + tail(out)] if code else []) + warned)
        if code:
            print(f"== {len(bad)} failed: {d}")
            return 1

        packed = os.path.join(tmp, "packages")
        os.mkdir(packed)
        folders = {}
        for c in crates:
            p = manifests[c]["package"]
            stem = f"{c}-{p['version']}"
            # (the one the dry run would have sent: Cargo keeps it in a folder of its own)
            found = [os.path.join(f, stem + ".crate") for f, _, names in os.walk(os.path.join(tmp, "target", "package"))
                     if stem + ".crate" in names]
            if not found:
                sys.exit(f"publish_check.py: the dry run left no {stem}.crate")
            file = found[0]
            with tarfile.open(file) as t:
                names = [m.name.removeprefix(stem + "/") for m in t.getmembers() if not m.isdir()]
                t.extractall(packed, filter="data")
            folders[c] = os.path.join(packed, stem)
            # (Cargo packs a README of outside the package under its own name)
            source = os.path.normpath(os.path.join(ws, "crates", c, p["readme"]))
            readme = os.path.basename(source)
            faults = package_faults(names, readme, [n for n in os.listdir(os.path.join(ws, "crates", c)) if n.startswith("NOTICE")])
            if readme in names and open(source, "rb").read() != open(os.path.join(folders[c], readme), "rb").read():
                faults.append(f"{readme} is not {p['readme']}")
            if readme in names:
                with open(os.path.join(folders[c], readme), encoding="utf-8") as f:
                    faults += [f"{readme}:{b}" for b in published_links(ws, os.path.join(ws, "crates", c), f.read())]
            size = os.path.getsize(file)
            if size >= LIMIT:
                faults.append(f"{size} bytes, crates.io takes {LIMIT}")
            say(f"{c}: the package ({len(names)} files, {size / 1e6:.2f} MB of {LIMIT / 1e6:.1f}, README {p['readme']})", faults)
        code, out = run([sys.executable, os.path.join(ROOT, "core", "confidential.py"), "tree", packed], ROOT)
        say("the packages: nothing confidential", [tail(out)] if code else [])

        if "--no-docs" not in opts:
            tool = nightly()
            if not tool:
                print("note: no nightly Rust here: the documentation is built by the present one, without `--cfg docsrs`")
            # (each package finds the other one here instead of on crates.io)
            with open(os.path.join(packed, "Cargo.toml"), "w") as f:
                f.write('[workspace]\nresolver = "3"\nmembers = ["*/"]\n\n[patch.crates-io]\n' +
                        "".join(f'{c} = {{ path = "{os.path.basename(folders[c])}" }}\n' for c in crates))
            flags = "--cfg docsrs" if tool else ""
            env = {"CARGO_TARGET_DIR": os.path.join(tmp, "docs"), "RUSTFLAGS": flags, "RUSTDOCFLAGS": f"{flags} -Dwarnings".strip()}
            for c in crates:
                meta = manifests[c]["package"].get("metadata", {}).get("docs", {}).get("rs", {})
                cmd = ["cargo", *([f"+{tool}"] if tool else []), "doc", "--lib", "--no-deps", "-p", c]
                target = (meta.get("targets") or [None])[0]
                cmd += ["--target", target] if target else []
                cmd += ["--all-features"] if meta.get("all-features") else []
                start = time.time()
                code, out = run(cmd, packed, env)
                page = os.path.join(tmp, "docs", *([target] if target else []), "doc", c.replace("-", "_"), "index.html")
                peak = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 1e6
                say(f"{c}: the documentation ({' '.join(cmd[1:])}; {time.time() - start:.0f} s, the largest process so far {peak:.1f} GB)",
                    [f"exit {code}:\n" + tail(out)] if code else [] if os.path.isfile(page) else ["no front page"])
    print(f"== {len(bad)} failed: {d}" if bad else f"== every check passed: {d}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
