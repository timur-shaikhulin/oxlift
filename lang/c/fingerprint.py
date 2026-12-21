#!/usr/bin/env python3
"""The safe translations of a gates run, fingerprinted: one line per file
the translator wrote (Rust, its JSON reports), its SHA-256 and its path
relative to the run. Two fingerprints are compared with `diff`: the guard
of a change that must not change the output (as when the other mode was
removed: it changed nothing the crates and programs are made of).

  lang/c/fingerprint.py [RUN]     RUN: a gates run (default build/gates/latest)

The run's own name (its timestamp), which C's __FILE__ strings carry, is
taken out before hashing.

What it reads of the run: crate/ox-sqlite and crate/ox-rusqlite (the
crates' sources and reports), safe_progs, safe_fuzz, safe_ext/run/dbfuzz
(the safe programs), and build/safe_test (the C tests, as lang/c/test.sh
leaves them). Built files (target/) and the copies the gates add (tests/,
examples/, README.md) are not the translator's and are left out."""
import hashlib
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PARTS = ("crate/ox-sqlite", "crate/ox-rusqlite", "safe_progs", "safe_fuzz", "safe_ext/run/dbfuzz")
KINDS = (".rs", ".json")
SKIP_DIRS = {"target", "tests", "examples", "check", "package", "slt", "shell", "speed", "runner", "cases"}


def normal(data, run):
    """The file's bytes with the run's own name (its timestamp) as `RUN`:
    in text, and as a C string's bytes (`__FILE__`: `47, 99, ...`)."""
    name = os.path.basename(run).encode()
    data = data.replace(name, b"RUN")
    return data.replace(", ".join(str(c) for c in name).encode(), b"RUN")


def walk(base, rel, run):
    out = []
    for d, dirs, files in os.walk(base):
        dirs[:] = sorted(x for x in dirs if x not in SKIP_DIRS and not x.startswith("."))
        for f in sorted(files):
            if f.endswith(KINDS) and not f.endswith(".syms.json"):
                p = os.path.join(d, f)
                h = hashlib.sha256(normal(open(p, "rb").read(), run)).hexdigest()
                out.append(f"{h}  {rel}/{os.path.relpath(p, base)}")
    return out


def main():
    run = os.path.realpath(sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "build", "gates", "latest"))
    lines = []
    for part in PARTS:
        p = os.path.join(run, part)
        if not os.path.isdir(p):
            sys.exit(f"safe_fingerprint.py: {p}: not in this run")
        lines += walk(p, part, run)
    lines += walk(os.path.join(ROOT, "build", "safe_test"), "safe_test", run)
    print("\n".join(lines))


if __name__ == "__main__":
    main()
