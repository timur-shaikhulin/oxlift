#!/usr/bin/env python3
"""The edits the factory and the release make to a library's repository
besides the translation: its input, its changelog and, at a release, what
its hand-written texts say from then on, as text (comments kept).

  factory.py images DIR OXLIFT GATES        [images]: the two, NAME@sha256:DIGEST
  factory.py source DIR VERSION URL SHA3    [source]: another release of the source
  factory.py crates DIR VERSION             [crates] version
  factory.py next DIR patch|minor|major     the crates' next version (printed)
  factory.py changelog DIR LINE             a line under "## Unreleased" of CHANGELOG.md
  factory.py release DIR VERSION DATE       "Unreleased" becomes "VERSION (DATE)", a new empty one above it;
                                            README.md and docs/**/*.md say what is true at the release
  factory.py unreleased DIR                 the unreleased part's lines (printed; exit 1 if none)

A text that is true only until the release, with the one that takes its
place, is a block of a Markdown file, each of its three marks a line:

  <!-- until the release -->
  It is not on crates.io yet.
  <!-- at the release
  It is on crates.io.
  -->

A reader sees the first text; `release` leaves the second one alone.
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


UNTIL, AT, END = "<!-- until the release -->", "<!-- at the release", "-->"


def at_release(text, name):
    """A Markdown text as the release makes it: of each block the second
    text only, everything else to the letter. Anything that is nearly a
    block is an error (ValueError, with its line), since it would stay as it
    is without a word. In a code block the marks are code."""
    out, part, start, fence = [], None, 0, None
    for n, line in enumerate(text.split("\n"), 1):
        def bad(why):
            return ValueError(f"{name}:{n}: {why}")
        if part == AT:
            # (inside the comment: it ends at the first `-->`, wherever that is)
            if line == END:
                part = None
            elif END in line:
                raise bad(f"`{END}` inside the text for the release ends its comment there")
            else:
                out.append(line)
            continue
        m = re.match(r" {0,3}(`{3,}|~{3,})(.*)", line)
        if m and fence is None:
            fence = m.group(1)
        elif m and m.group(1).startswith(fence) and not m.group(2).strip():
            fence = None
        elif fence is None and re.match(r"\s*<!--\s*(until|at)\s+(the\s+)?release\b", line, re.I):
            if line not in (UNTIL, AT):
                raise bad(f"not a mark: the line is `{UNTIL}` or `{AT}`, and nothing else")
            if (line == UNTIL) != (part is None):
                raise bad(f"`{line}` " + (f"inside the block of line {start}" if part else f"without `{UNTIL}` before it"))
            part, start = line, start if part else n
            continue
        if part is None:
            out.append(line)
    if part is not None:
        raise ValueError(f"{name}:{start}: the block `{UNTIL}` is not closed")
    return "\n".join(out)


def release_texts(d):
    """The files a release changes: README.md and docs/**/*.md with a block,
    each path with its new text."""
    paths = [os.path.join(d, "README.md")]
    for folder, dirs, files in os.walk(os.path.join(d, "docs")):
        dirs[:] = sorted(x for x in dirs if x not in ("target", ".git"))
        paths += [os.path.join(folder, f) for f in sorted(files) if f.endswith(".md")]
    out = {}
    for p in paths:
        if os.path.isfile(p):
            with open(p, encoding="utf-8", newline="") as f:
                old = f.read()
            new = at_release(old, os.path.relpath(p, d))
            if new != old:
                out[p] = new
    return out


def is_a_release(d):
    """Is this the commit of a release: the crates' version is closed in the
    changelog, and nothing after it?"""
    with open(os.path.join(d, "oxlift.toml"), "rb") as f:
        version = tomllib.load(f).get("crates", {}).get("version")
    _, text, m = changelog(d)
    closed = version and re.search(r"^## " + re.escape(version) + r" \(", text, re.M)
    return bool(closed) and not m.group(1).strip()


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
        open(p, "w").write(text[:m.start()] + "## Unreleased\n\n" + body + "\n\n" + text[m.end():])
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
        try:
            texts = release_texts(d)
        except ValueError as e:
            sys.exit(f"factory.py: {e}")
        for path, new in texts.items():
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(new)
            print(f"factory.py: {os.path.relpath(path, d)} as it is from the release on")
        open(p, "w").write(text[:m.start()] + f"## Unreleased\n\n## {a[3]} ({a[4]})\n\n{body}\n\n" + text[m.end():])
    else:
        sys.exit(__doc__)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
