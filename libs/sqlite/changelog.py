"""The ox-sqlite repository's CHANGELOG.md (core/repo.py): each
entry is computed from the previous tree and the new one, never written by
hand. An entry says which SQLite the new version holds (its release date
from SQLITE_SOURCE_ID, a link to SQLite's release notes), what changed in
ox-sqlite's C API (functions and constants added and removed, and
parameters whose types changed) and in ox-rusqlite, the rusqlite-shaped API
(its public types), rusqlite's test results, and the translator's commits
in between.
Given the same two trees and the same commits, the text is the same: a
tree that is unchanged but for CHANGELOG.md gets no entry."""
import os
import re
import subprocess

HEADER = """# Changelog

What changed in each version of this repository. Every version is a
translation of one SQLite release by one version of the translator,
oxlift. This file is generated: each entry compares a version with the
one before it.

The crates' versions name the SQLite they hold: `0.1.0+sqlite.3.55.0` is
SQLite 3.55.0.
"""


def read(tree, path):
    p = os.path.join(tree, path)
    return open(p).read() if os.path.isfile(p) else ""


def same_tree(a, b):
    """The two trees hold the same files, CHANGELOG.md aside."""
    def files(t):
        out = {}
        for d, dirs, names in os.walk(t):
            dirs[:] = [x for x in dirs if x != ".git"]
            for n in names:
                p = os.path.join(d, n)
                r = os.path.relpath(p, t)
                if r != "CHANGELOG.md":
                    out[r] = open(p, "rb").read()
        return out
    return files(a) == files(b)


def split_params(sig):
    """`a: T, b: U<V, W>` as [(a, T), (b, U<V, W>)]: commas at the top level only."""
    out, depth, cur = [], 0, ""
    for c in sig:
        if c in "<([":
            depth += 1
        elif c in ">)]":
            depth -= 1
        if c == "," and depth == 0:
            out.append(cur)
            cur = ""
        else:
            cur += c
    if cur.strip():
        out.append(cur)
    params = []
    for p in out:
        n, _, t = p.strip().partition(":")
        params.append((n.strip(), t.strip()))
    return params


def facts(tree):
    """What an entry compares, read from a generated tree."""
    f = {}
    consts = read(tree, "ox-sqlite/src/api_consts.rs")
    m = re.search(r'SQLITE_VERSION: &[^=]*= c"([^"]+)"', consts)
    f["sqlite"] = m.group(1) if m else None
    m = re.search(r'SQLITE_SOURCE_ID: &[^=]*= c"(\S+)', consts)
    f["released"] = m.group(1) if m else None
    m = re.search(r'^version = "([^"]+)"', read(tree, "ox-sqlite/Cargo.toml"), re.M)
    f["version"] = m.group(1) if m else None
    f["consts"] = set(re.findall(r"^pub const (\w+):", consts, re.M))
    lib = read(tree, "ox-sqlite/src/lib.rs")
    # (Level 2 is ox-rusqlite; before, it followed capi here)
    m = re.search(r"\n(?:pub )?mod capi \{", lib)    # (private: re-exported at the root)
    a, b = (m.start() if m else -1), lib.find("\n// ---- Level 2")
    capi = lib[a:b if b >= 0 else len(lib)] if a >= 0 else ""
    f["fns"] = {m.group(1): split_params(m.group(2))
                for m in re.finditer(r"^    pub fn (\w+)(?:<[^>(]*>)?\(&(?:'a )?mut self(?:, )?(.*)\)(?: -> [^{]+)? \{$", capi, re.M)}
    f["split"] = bool(read(tree, "ox-rusqlite/Cargo.toml"))
    level2 = read(tree, "ox-rusqlite/src/lib.rs") if f["split"] else lib[b:] if b >= 0 else ""
    f["types"] = set(re.findall(r"^\s*pub (?:struct|enum|trait|type) (\w+)", level2, re.M))
    m = re.search(r"passes (\d+) of the (\d+)\s+tests", read(tree, "ox-rusqlite/README.md" if f["split"] else "ox-sqlite/README.md"))
    f["rusqlite"] = (int(m.group(1)), int(m.group(2))) if m else None
    readme = read(tree, "README.md")
    m = re.search(r"^\| oxlift \| `([0-9a-f]+)` \|", readme, re.M)
    f["oxlift"] = m.group(1) if m else None
    m = re.search(r"^\| the translator[^|]*\| `([0-9a-f]+)`", readme, re.M)
    f["llvm"] = m.group(1) if m else None
    return f


def names(items):
    return ", ".join(f"`{x}`" for x in sorted(items))


def subjects(repo, old, new):
    """The commits from old to new, their subjects (None: not known here)."""
    if not (repo and old and new) or old == new:
        return []
    r = subprocess.run(["git", "-C", repo, "log", "--no-merges", "--reverse", "--format=%s", f"{old}..{new}"],
                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    return r.stdout.splitlines() if r.returncode == 0 else None


def api_changes(old, new, label, params):
    """The lines saying what changed in one crate's API: old and new hold
    "fns" (names, or names to parameters when params) and "consts"."""
    lines = []
    for what, key in (("functions", "fns"), ("constants", "consts")):
        o, n = old[key], new[key]
        if set(n) - set(o):
            lines.append(f"- New {what}: {names(set(n) - set(o))}.")
        if set(o) - set(n):
            lines.append(f"- Removed {what}: {names(set(o) - set(n))}.")
    if params:
        for name in sorted(set(old["fns"]) & set(new["fns"])):
            op, np_ = dict(old["fns"][name]), dict(new["fns"][name])
            for p in [p for p, _ in new["fns"][name]]:
                if p in op and op[p] != np_[p]:
                    lines.append(f"- `{name}`: `{p}` is now `{np_[p]}` (it was `{op[p]}`).")
            if [p for p, _ in old["fns"][name]] != [p for p, _ in new["fns"][name]]:
                lines.append(f"- `{name}`: its parameters changed.")
    return lines or [f"- No change to {label}."]


def made_with(f):
    return f"oxlift `{f['oxlift'][:10]}`, translator `{f['llvm'][:10]}`" if f["oxlift"] and f["llvm"] else "oxlift"


def entry(old, new, oxlift_repo, llvm_repo):
    v = new["sqlite"]
    notes = f"https://sqlite.org/releaselog/{v.replace('.', '_')}.html"
    out = [f"## {new['version']}", ""]
    if old["sqlite"] != v:
        out += [f"**SQLite {v}** (released {new['released']}), updated from SQLite {old['sqlite']}. "
                f"SQLite's [release notes]({notes}) say what changed in SQLite itself.", ""]
    else:
        out += [f"**SQLite {v}** (released {new['released']}), translated again by a newer translator.", ""]
    out += ["### ox-sqlite", ""]
    out += api_changes(old, new, "its C API (`capi`)", True)
    if new["split"] and not old["split"]:
        out += ["- The rusqlite-shaped API is a crate of its own now, ox-rusqlite; ox-sqlite keeps SQLite's own "
                "API (`capi`)."]
    out += ["", "### ox-rusqlite", ""] if new["split"] else []
    if new["split"] and not old["split"]:
        out.append("- New: the rusqlite-shaped API that was ox-sqlite's crate root, over ox-sqlite's `capi`.")
    t_new, t_old = new["types"] - old["types"], old["types"] - new["types"]
    if t_new:
        out.append(f"- New in the rusqlite-shaped API: {names(t_new)}.")
    if t_old:
        out.append(f"- Removed from the rusqlite-shaped API: {names(t_old)}.")
    if new["rusqlite"]:
        p, n = new["rusqlite"]
        was = "" if old["rusqlite"] == new["rusqlite"] else (
            f" (it was {old['rusqlite'][0]} of {old['rusqlite'][1]})" if old["rusqlite"] else "")
        out.append(f"- rusqlite's own tests: {p} of the {n} that apply pass{was}.")
    out += ["", "### Translator", ""]
    if old["oxlift"] == new["oxlift"] and old["llvm"] == new["llvm"]:
        out.append("- The same translator as the previous version.")
    else:
        out.append(f"- Made with {made_with(new)} (the previous version: {made_with(old)}).")
        for repo, o, n, what in ((oxlift_repo, old["oxlift"], new["oxlift"], "oxlift"),
                                 (llvm_repo, old["llvm"], new["llvm"], "the translator")):
            s = subjects(repo, o, n)
            if s:
                out.append(f"- Changes in {what}:")
                out += [f"  - {x}" for x in s]
    return "\n".join(out) + "\n"


def first_entry(f):
    return (f"## {f['version']}\n\n**SQLite {f['sqlite']}** (released {f['released']}). The first version of "
            f"this repository, made with {made_with(f)}.\n")


def changelog(old_tree, new_tree, oxlift_repo, llvm_repo):
    """CHANGELOG.md's text for new_tree, old_tree the previous version (None: none)."""
    previous = read(old_tree, "CHANGELOG.md") if old_tree else ""
    if old_tree and same_tree(old_tree, new_tree) and previous:
        return previous
    new = facts(new_tree)
    if not old_tree or not facts(old_tree)["sqlite"]:
        return HEADER + "\n" + first_entry(new)
    old = facts(old_tree)
    if same_tree(old_tree, new_tree):
        return HEADER + "\n" + first_entry(old)
    entries = previous[len(HEADER):].lstrip("\n") if previous.startswith(HEADER) else first_entry(old)
    return HEADER + "\n" + entry(old, new, oxlift_repo, llvm_repo) + "\n" + entries
