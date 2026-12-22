#!/usr/bin/env python3
"""Nothing confidential in a public repository: each text file of the
project's private repositories carries one marker line, and this check
fails where the marker appears.

  confidential.py tree DIR     the files of DIR (a git checkout: the tracked
                               ones and the new ones git does not ignore;
                               another folder: all but build products), their
                               names, and the commits of a checkout that no
                               remote has yet: messages and changes
  confidential.py text FILE    a text (-: standard input)
  confidential.py github       in GitHub Actions: the checkout, the event's
                               commits (messages and changes) and the pull
                               request's title and body

What it finds is named by its place only, never quoted: a CI's log is
public too. It knows the marker and nothing else: a text copied without
its marker line is not found. Python's standard library only."""
import json
import os
import re
import subprocess
import sys

# (in two parts, so that this file does not contain it)
MARKER = "OXLIFT-" + "FACTORY-CONFIDENTIAL"
FIND = re.compile(re.escape(MARKER).encode(), re.I)
BUILT = {".git", "build", "target", "__pycache__"}


def git(d, *args):
    return subprocess.run(["git", "-C", d, *args], stdout=subprocess.PIPE, check=True).stdout


def files(d):
    """The files of d, relative to it."""
    if os.path.exists(os.path.join(d, ".git")):
        out = git(d, "ls-files", "-z", "--cached", "--others", "--exclude-standard")
        return sorted({os.fsdecode(f) for f in out.split(b"\0") if f})
    found = []
    for folder, dirs, names in os.walk(d):
        dirs[:] = [x for x in dirs if x not in BUILT]
        found += [os.path.relpath(os.path.join(folder, n), d) for n in names]
    return sorted(found)


def in_text(where, b):
    lines = [b.count(b"\n", 0, m.start()) + 1 for m in FIND.finditer(b)]
    return [f"{where}, line {n}" for n in lines]


def in_tree(d):
    bad = []
    for f in files(d):
        path = os.path.join(d, f)
        if FIND.search(os.fsencode(f)):
            bad.append("a file's name")
        if os.path.islink(path):          # (git keeps a link's target, not what it leads to)
            bad += in_text(f, os.fsencode(os.readlink(path)))
        elif os.path.isfile(path):        # (not one deleted and not committed yet, nor a submodule)
            with open(path, "rb") as h:
                bad += in_text(f, h.read())
    return bad


def in_commits(d, revs):
    """The messages of the commits revs names, and what they change: a
    commit's text stays public after a later one removes it."""
    bad = []
    for c in git(d, "rev-list", *revs).decode().split():
        bad += in_text(f"commit {c[:12]}, its message", git(d, "show", "-s", "--format=%an%n%cn%n%B", c))
        if FIND.search(git(d, "show", "--format=", "--text", "-m", "--first-parent", c)):
            bad.append(f"commit {c[:12]}, its changes")
    return bad


def pull_request(event):
    """The pull request's texts: the event's, or, for a CI that was started
    by hand or by a workflow, those of the branch's open ones."""
    if "pull_request" in event:
        return [event["pull_request"]]
    if os.environ.get("GITHUB_EVENT_NAME") != "workflow_dispatch" or not os.environ.get("GH_TOKEN"):
        return []
    out = subprocess.run(["gh", "pr", "list", "-R", os.environ["GITHUB_REPOSITORY"], "--state", "open", "--head",
                          os.environ["GITHUB_REF_NAME"], "--json", "number,title,body"], stdout=subprocess.PIPE, check=True)
    return json.loads(out.stdout)


def in_github(d):
    with open(os.environ["GITHUB_EVENT_PATH"]) as f:
        event = json.load(f)
    if "pull_request" in event:
        pr = event["pull_request"]
        revs = [pr["head"]["sha"], "--not", pr["base"]["sha"]]
    elif event.get("before", "").strip("0") and subprocess.run(
            ["git", "-C", d, "cat-file", "-e", event["before"] + "^{commit}"], stderr=subprocess.DEVNULL).returncode == 0:
        revs = ["HEAD", "--not", event["before"]]
    else:       # (a new branch, a rewritten one, a start by hand: what the default branch does not have, and the last commit)
        base = "origin/" + event.get("repository", {}).get("default_branch", "main")
        revs = ["HEAD", "--not", base]
        if not git(d, "rev-list", *revs).strip():
            revs = ["-1", "HEAD"]
    bad = in_tree(d) + in_commits(d, revs)
    for pr in pull_request(event):
        n = pr["number"]
        bad += in_text(f"pull request {n}, its title", (pr["title"] or "").encode())
        bad += in_text(f"pull request {n}, its text", (pr["body"] or "").encode())
    return bad


def main(a):
    if len(a) == 3 and a[1] == "tree":
        d = a[2]
        bad = in_tree(d)
        if os.path.exists(os.path.join(d, ".git")):
            bad += in_commits(d, ["HEAD", "--not", "--remotes"] if git(d, "remote").strip() else ["-1", "HEAD"])
    elif len(a) == 3 and a[1] == "text":
        bad = in_text("the text", sys.stdin.buffer.read() if a[2] == "-" else open(a[2], "rb").read())
    elif len(a) == 2 and a[1] == "github":
        bad = in_github(os.environ.get("GITHUB_WORKSPACE", "."))
    else:
        sys.exit(__doc__)
    for b in bad:
        print(f"confidential: {b}")
    print("== FAIL: confidential text, which must not be public" if bad else "== pass: nothing marked confidential")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
