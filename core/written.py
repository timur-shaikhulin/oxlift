#!/usr/bin/env python3
"""The checks of a library's repository's hand-written zone (README.md,
docs/, examples/): what people and agents write there, beside the
generated crates/ and platform/.

  written.py DIR [--no-build]

1. Markdown: every relative link of README.md, docs/**/*.md and
   examples/**/*.md leads to a file of the repository; no heading is
   empty; no line ends in spaces. A block "until the release"
   (core/factory.py) is well formed, and the text the release puts there
   is checked the same way. A full address into the repository itself
   leads to a file of it too.
   In the commit of a release also: no block "until the release" is left,
   and each relative link of a README a crate is published with leads
   somewhere on crates.io, which takes it from the crate's folder, not from
   the README's. (Before that it is said, and is no fault.)
2. The source's version: where the text names the library with a version
   ("SQLite 3.55.0"), it is oxlift.toml's.
3. The examples: examples/ is a Cargo package over crates/ (by path):
   it builds, its tests pass, each example runs.
4. The READMEs' code: docs/readme-tests/ is a small crate that includes
   each README as documentation, so `cargo test` builds and runs every
   code block.
(--no-build: 1 and 2 only.) Python's standard library only."""
import os
import re
import subprocess
import sys
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from factory import at_release, is_a_release, release_texts  # noqa: E402

TITLES = {"sqlite": "SQLite"}     # a library's name in prose, by [source] name


def markdown(root):
    out = []
    for folder, dirs, files in os.walk(root):
        rel = os.path.relpath(folder, root)
        top = rel.split(os.sep)[0]
        if rel != "." and top not in ("docs", "examples"):
            dirs[:] = []
            continue
        dirs[:] = [d for d in dirs if d not in ("target", ".git")]
        out += [os.path.join(folder, f) for f in files if f.endswith(".md")]
    return sorted(out)


def texts(root, bad=None):
    """Each Markdown file's text, by the name a message gives it and its path;
    one with a block "until the release" also as the release makes it."""
    for path in markdown(root):
        rel = os.path.relpath(path, root)
        with open(path, encoding="utf-8") as f:
            text = f.read()
        yield rel, path, text
        try:
            later = at_release(text, rel)
        except ValueError as e:
            if bad is not None:
                bad.append(str(e))
            continue
        if later != text:
            if bad is not None and rel != "README.md" and rel.split(os.sep)[0] != "docs":
                bad.append(f"{rel}: a block \"until the release\" is for README.md and docs/: no release changes it here")
            yield rel + " (at the release)", path, later


def links(text):
    """(line, target) of each link and picture of a Markdown text outside its
    code: [a](b), [a]: b, and the HTML ones."""
    fenced = False
    for n, line in enumerate(text.split("\n"), 1):
        if line.lstrip().startswith("```"):
            fenced = not fenced
        elif not fenced:
            found = re.findall(r"\]\(([^)\s]+)(?:\s+\"[^\"]*\")?\)", line)
            found += re.findall(r"^ {0,3}\[[^\]]+\]:\s*(\S+)", line)
            found += re.findall(r"\b(?:src|href)=\"([^\"]+)\"", line)
            for several in re.findall(r"\bsrcset=\"([^\"]+)\"", line):
                found += [one.split()[0] for one in several.split(",") if one.strip()]
            for target in found:
                yield n, target


def crates(root):
    """Each crate's folder and its manifest's [package]."""
    d = os.path.join(root, "crates")
    for c in sorted(os.listdir(d)) if os.path.isdir(d) else []:
        if os.path.isfile(os.path.join(d, c, "Cargo.toml")):
            with open(os.path.join(d, c, "Cargo.toml"), "rb") as f:
                yield os.path.join(d, c), tomllib.load(f)["package"]


def own_file(target, repositories):
    """The path a full address into the repository itself names, or None."""
    for r in repositories:
        m = re.match(re.escape(r.rstrip("/")) + r"/(?:blob|tree|raw)/(?:main|HEAD)/([^#?]*)", target)
        if m:
            return m.group(1)
    return None


def published_links(root, folder, text):
    """What of a crate's README leads nowhere on crates.io: it takes a
    relative link from the crate's folder in the repository."""
    return [f"{n}: the link {t} leads to {os.path.relpath(os.path.join(folder, t.split('#')[0]), root)} on crates.io, "
            "which is not there: write the full address"
            for n, t in links(text)
            if not re.match(r"[a-z][a-z0-9+.-]*:|#", t) and not os.path.exists(os.path.join(folder, t.split("#")[0]))]


def check_release(root, bad):
    """What a release may not have, since crates.io keeps a README as it was
    published. In any other commit it is returned, not a fault."""
    try:
        found = [f"{os.path.relpath(p, root)}: still says what is true until the release" for p in release_texts(root)]
    except ValueError:
        return []       # (check_markdown has said it)
    for folder, package in crates(root):
        path = os.path.normpath(os.path.join(folder, package.get("readme", "README.md")))
        if os.path.isfile(path):
            with open(path, encoding="utf-8") as f:
                text = f.read()
            found += [f"{os.path.relpath(path, root)}:{b}" for b in published_links(root, folder, at_release(text, path))]
    if is_a_release(root):
        bad += found
        return []
    return found


def check_markdown(root, bad):
    own = {p["repository"] for _, p in crates(root) if p.get("repository")}
    for rel, path, text in texts(root, bad):
        fenced = False
        for n, line in enumerate(text.split("\n"), 1):
            if line.lstrip().startswith("```"):
                fenced = not fenced
                continue
            if fenced:
                continue
            if line != line.rstrip():
                bad.append(f"{rel}:{n}: the line ends in spaces")
            if re.fullmatch(r"#+\s*", line):
                bad.append(f"{rel}:{n}: an empty heading")
        for n, target in links(text):
            file = own_file(target, own)
            if file is not None:
                there = os.path.join(root, file)
            elif re.match(r"[a-z][a-z0-9+.-]*:", target) or target.startswith("#"):
                continue
            else:
                there = os.path.normpath(os.path.join(os.path.dirname(path), target.split("#")[0]))
            if not os.path.exists(there):
                bad.append(f"{rel}:{n}: the link {target} leads nowhere")


def check_version(root, bad):
    with open(os.path.join(root, "oxlift.toml"), "rb") as f:
        src = tomllib.load(f)["source"]
    title = TITLES.get(src["name"], src["name"])
    for rel, path, text in texts(root):
        if os.path.basename(path) == "CHANGELOG.md":
            continue
        for n, line in enumerate(text.split("\n"), 1):
            for m in re.finditer(re.escape(title) + r" (\d+\.\d+(?:\.\d+)?)\b", line):
                if m.group(1) != src["version"]:
                    bad.append(f"{rel}:{n}: {title} {m.group(1)}, and oxlift.toml translates {src['version']}")


def cargo(root, folder, what, bad, *args):
    d = os.path.join(root, folder)
    if not os.path.isfile(os.path.join(d, "Cargo.toml")):
        return False
    r = subprocess.run(["cargo", *args], cwd=d, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        bad.append(f"{folder}: {what} failed:\n" + "\n".join(r.stdout.splitlines()[-25:]))
    return True


def main(argv):
    if len(argv) < 2:
        sys.exit(__doc__)
    root = os.path.abspath(argv[1])
    bad = []
    check_markdown(root, bad)
    check_version(root, bad)
    for later in check_release(root, bad):
        print("note: a release would refuse " + later)
    done = [f"{len(markdown(root))} Markdown files: links, headings, the source's version"]
    if "--no-build" not in argv:
        if cargo(root, "examples", "the examples' build and tests", bad, "test", "--release"):
            # (the manifest's [[example]]s, or Cargo's own folder of them)
            with open(os.path.join(root, "examples", "Cargo.toml"), "rb") as f:
                names = sorted(e["name"] for e in tomllib.load(f).get("example", []))
            ex = os.path.join(root, "examples", "examples")
            if not names and os.path.isdir(ex):
                names = sorted(f[:-3] for f in os.listdir(ex) if f.endswith(".rs"))
            for n in names:
                cargo(root, "examples", f"the example {n}", bad, "run", "--release", "--quiet", "--example", n)
            done.append(f"examples/: built, tested, {len(names)} examples run")
        if cargo(root, os.path.join("docs", "readme-tests"), "the READMEs' code blocks", bad, "test", "--release"):
            done.append("the READMEs' code blocks: built and run")
    for b in bad:
        print("FAIL " + b)
    for d in done:
        print("checked " + d)
    print(f"== the hand-written zone: {len(bad)} failed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
