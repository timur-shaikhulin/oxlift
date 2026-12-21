#!/usr/bin/env python3
"""The edits the factory makes to a library's repository besides the
translation: its input and its changelog, as text (comments kept).

  factory.py images DIR OXLIFT GATES        [images]: the two, NAME@sha256:DIGEST
  factory.py source DIR VERSION URL SHA3    [source]: another release of the source
  factory.py crates DIR VERSION             [crates] version
  factory.py next DIR patch|minor|major     the crates' next version (printed)
  factory.py changelog DIR LINE             a line under "## Unreleased" of CHANGELOG.md
  factory.py release DIR VERSION DATE       "Unreleased" becomes "VERSION (DATE)", a new empty one above it
  factory.py unreleased DIR                 the unreleased part's lines (printed; exit 1 if none)

Python's standard library only."""
import os
import re
import sys
import tomllib


def set_key(text, table, key, value):
    """KEY = "VALUE" inside [TABLE], the rest of the line (a comment) kept."""
    m = re.search(r"^\[" + re.escape(table) + r"\]\s*$(.*?)(?=^\[|\Z)", text, re.M | re.S)
    if not m:
        sys.exit(f"factory.py: no [{table}]")
    body, n = re.subn(r'^(' + re.escape(key) + r'\s*=\s*)"[^"]*"', lambda k: k.group(1) + '"' + value + '"', m.group(1), count=1, flags=re.M)
    if n != 1:
        sys.exit(f"factory.py: no {key} in [{table}]")
    return text[:m.start(1)] + body + text[m.end(1):]


def toml_edit(d, edits):
    p = os.path.join(d, "oxlift.toml")
    text = open(p).read()
    for table, key, value in edits:
        text = set_key(text, table, key, value)
    tomllib.loads(text)
    open(p, "w").write(text)


def changelog(d):
    p = os.path.join(d, "CHANGELOG.md")
    text = open(p).read()
    m = re.search(r"^## Unreleased\s*\n(.*?)(?=^## |\Z)", text, re.M | re.S)
    if not m:
        sys.exit("factory.py: CHANGELOG.md has no \"## Unreleased\"")
    return p, text, m


def main(a):
    if len(a) < 3:
        sys.exit(__doc__)
    cmd, d = a[1], a[2]
    if cmd == "images":
        toml_edit(d, [("images", "oxlift", a[3]), ("images", "gates", a[4])])
    elif cmd == "source":
        toml_edit(d, [("source", "version", a[3]), ("source", "url", a[4]), ("source", "sha3", a[5])])
    elif cmd == "crates":
        toml_edit(d, [("crates", "version", a[3])])
    elif cmd == "next":
        with open(os.path.join(d, "oxlift.toml"), "rb") as f:
            x, y, z = (int(n) for n in tomllib.load(f)["crates"]["version"].split("."))
        print({"patch": f"{x}.{y}.{z + 1}", "minor": f"{x}.{y + 1}.0", "major": f"{x + 1}.0.0"}[a[3]])
    elif cmd == "changelog":
        p, text, m = changelog(d)
        body = m.group(1).strip("\n")
        line = "- " + a[3].strip()
        if line not in body.split("\n"):
            body = (body + "\n" if body else "") + line
        open(p, "w").write(text[:m.start(1)] + "\n" + body + "\n\n" + text[m.end(1):])
    elif cmd == "unreleased":
        _, _, m = changelog(d)
        body = m.group(1).strip()
        print(body)
        return 0 if body else 1
    elif cmd == "release":
        p, text, m = changelog(d)
        body = m.group(1).strip("\n")
        if not body.strip():
            sys.exit("factory.py: nothing is unreleased")
        open(p, "w").write(text[:m.start()] + f"## Unreleased\n\n## {a[3]} ({a[4]})\n\n{body}\n\n" + text[m.end():])
    else:
        sys.exit(__doc__)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
