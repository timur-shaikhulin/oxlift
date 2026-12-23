#!/usr/bin/env python3
"""What a library says of its own repository (docs/library-repo.md), for
the shared tools: its module libs/LIB/lib.py (OXLIFT_LIB, default
libs/DEFAULT's) gives REPO_URL, SAFE_DEPS and facts().

  repo.py fill TEMPLATE OUT [KEY=VALUE ...]
      TEMPLATE with its @KEY@ fields filled (the library's facts, then the
      KEY=VALUE given) and its leading <!-- ... --> comment dropped. A
      field left unfilled is an error.
  repo.py check-public DIR
      nothing under DIR links to a repository of the owner's that is not
      public or names a path of the machine that made it.
  repo.py settings
      the repository's settings on GitHub, made what they must be (gh api):
      squash merges only, merged automatically when allowed, branches
      deleted when merged; the ruleset "main: pull requests with green CI"
      on the default branch (no push but by a pull request, no force push
      or deletion, the check "CI passed" required, no one bypassing it);
      workflows read by default and may open pull requests (the factory's,
      the release's); the environment `release`, for the default branch
      only, which waits for the owner's approval.
  repo.py settings oxlift
      oxlift's own: squash merges, auto-merge, branches deleted when
      merged; the ruleset "master: pull requests with green gates" (the
      checks "Gates passed" and "Nothing confidential", no one bypassing)
  repo.py value NAME
      one of the library module's values (REPO_URL, a fact)."""
import os
import re
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class NoRepository:
    """A library without lib.py: crates only, no repository."""
    REPO_URL = None
    SAFE_DEPS = {}

    @staticmethod
    def facts():
        return {}


def library():
    """The library's module, libs/LIB/lib.py (NoRepository without one)."""
    import importlib.util
    name = os.environ.get("OXLIFT_LIB") or open(os.path.join(ROOT, "libs", "DEFAULT")).read().strip()
    path = os.path.join(ROOT, "libs", name, "lib.py")
    if not os.path.exists(path):
        return NoRepository
    spec = importlib.util.spec_from_file_location(f"oxlift_lib_{name}", path)
    m = importlib.util.module_from_spec(spec)
    sys.path.insert(0, os.path.dirname(path))
    spec.loader.exec_module(m)
    return m


LIB = library()
REPO_URL = LIB.REPO_URL
# The safe crates' only dependencies (D39), the first ones
# required: the library's list (gate `crate` checks them)
SAFE_DEPS = LIB.SAFE_DEPS


def check_deps(pkg, text):
    """An error message if the manifest `text` of the safe package `pkg`
    lacks a required dependency or names one beyond its allowed list."""
    # (a crate the library does not list: the runtime's own, the operating
    # system's crates)
    required, optional = SAFE_DEPS.get(pkg, (("jiff", "jiff-tzdb", "nix", "file-guard"), ()))
    deps = manifest_deps(text)
    for dep in required:
        if dep not in deps:
            return f"{pkg}'s manifest does not declare {dep}"
    if deps - set(required) - set(optional):
        return (f"{pkg}'s manifest declares {sorted(deps - set(required) - set(optional))}, "
                f"beyond the allowed {', '.join(required + optional)}")
    return None


def manifest_deps(text):
    """Every dependency a Cargo manifest names (normal, dev, build, and per
    target), by its package name."""
    import tomllib
    m = tomllib.loads(text)
    tables = [m] + list(m.get("target", {}).values())
    out = set()
    for t in tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for name, spec in t.get(kind, {}).items():
                out.add(spec.get("package", name) if isinstance(spec, dict) else name)
    return out


def fill(template, out, extra):
    f = LIB.facts()
    f.update(extra)
    text = open(template).read()
    text = re.sub(r"\A<!--.*?-->\n*", "", text, flags=re.S)
    text = re.sub(r"@([A-Z0-9_]+)@", lambda m: f[m.group(1)] if m.group(1) in f else m.group(0), text)
    left = sorted(set(re.findall(r"@([A-Z0-9_]+)@", text)))
    if left:
        sys.exit(f"repo.py: {template}: no value for {', '.join(left)}")
    with open(out, "w") as o:
        o.write(text)


def check_public(tree, paths):
    """An error message if the public tree names a private repository (a
    link to the owner's GitHub other than REPO_URL and oxlift's own, which
    is public) or a path of the machine that made it; None if it does not."""
    owner = REPO_URL.rsplit("/", 1)[0] + "/"
    public = (REPO_URL, owner + "oxlift")
    link = re.compile(re.escape(owner).encode() + rb"[\w.-]+")
    paths = [p.rstrip("/").encode() + b"/" for p in paths if p and p != "/"]
    bad = []
    for d, dirs, files in os.walk(tree):
        dirs[:] = [x for x in dirs if x not in (".git", "target")]
        for n in files:
            f = os.path.join(d, n)
            b = open(f, "rb").read()
            for m in link.finditer(b):
                if m.group(0).decode() not in public:
                    bad.append(f"{os.path.relpath(f, tree)} links to {m.group(0).decode()}")
            for p in paths:
                if p in b:
                    bad.append(f"{os.path.relpath(f, tree)} names the path {p.decode()}")
    return "; ".join(sorted(set(bad))[:10]) if bad else None


RULESET = "main: pull requests with green CI"
REQUIRED = "CI passed"     # (the last job of the library's ci.yml: it waits for all the others)


OWN = "timur-shaikhulin/oxlift"
OWN_RULESET = "master: pull requests with green gates"
OWN_REQUIRED = ("Gates passed", "Nothing confidential")     # (gates.yml's last job, confidential.yml's)


def settings(own=False):
    import json
    repo = OWN if own else REPO_URL.removeprefix("https://github.com/")
    name, required = (OWN_RULESET, OWN_REQUIRED) if own else (RULESET, (REQUIRED,))

    def gh(*args, body=None):
        # (GitHub answered a repository's settings with 500 for a few
        # minutes after the repository was made: tried again, ten times)
        for attempt in range(10):
            r = subprocess.run(["gh", "api", *args] + (["--input", "-"] if body is not None else []),
                               input=json.dumps(body) if body is not None else None,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            if r.returncode == 0:
                return json.loads(r.stdout) if r.stdout.strip() else None
            print(f"gh api {' '.join(args)}: {r.stderr.strip()}; again in 60 s", file=sys.stderr)
            time.sleep(60)
        sys.exit(f"repo.py: gh api {' '.join(args)} failed ten times")

    gh("-X", "PATCH", f"repos/{repo}", body={
        "allow_squash_merge": True, "allow_merge_commit": False, "allow_rebase_merge": False,
        "allow_auto_merge": True, "delete_branch_on_merge": True,
        "squash_merge_commit_title": "PR_TITLE", "squash_merge_commit_message": "PR_BODY"})
    actions = 15368     # (GitHub Actions' app: only its checks count)
    ruleset = {
        "name": name, "target": "branch", "enforcement": "active", "bypass_actors": [],
        "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
        "rules": [
            {"type": "deletion"},
            {"type": "non_fast_forward"},
            {"type": "pull_request", "parameters": {
                "required_approving_review_count": 0, "dismiss_stale_reviews_on_push": False,
                "require_code_owner_review": False, "require_last_push_approval": False,
                "required_review_thread_resolution": False, "allowed_merge_methods": ["squash"],
                # (the commits' author, oxlift@localhost, is no GitHub user)
                "require_extra_approval_for_unattributed_changes": False}},
            {"type": "required_status_checks", "parameters": {
                "strict_required_status_checks_policy": False, "do_not_enforce_on_create": False,
                "required_status_checks": [{"context": c, "integration_id": actions} for c in required]}},
        ]}
    old = [r["id"] for r in gh(f"repos/{repo}/rulesets") or [] if r["name"] == name]
    if old:
        gh("-X", "PUT", f"repos/{repo}/rulesets/{old[0]}", body=ruleset)
    else:
        gh("-X", "POST", f"repos/{repo}/rulesets", body=ruleset)
    if own:
        print(f"{repo}: squash merges, auto-merge; ruleset {name!r} requires {', '.join(required)}")
        return
    gh("-X", "PUT", f"repos/{repo}/actions/permissions/workflow",
       body={"default_workflow_permissions": "read", "can_approve_pull_request_reviews": True})
    owner = gh(f"repos/{repo}")["owner"]["id"]
    env = f"repos/{repo}/environments/release"
    gh("-X", "PUT", env, body={
        "wait_timer": 0, "prevent_self_review": False, "reviewers": [{"type": "User", "id": owner}],
        "deployment_branch_policy": {"protected_branches": False, "custom_branch_policies": True}})
    if "main" not in [p["name"] for p in gh(f"{env}/deployment-branch-policies")["branch_policies"]]:
        gh("-X", "POST", f"{env}/deployment-branch-policies", body={"name": "main"})
    print(f"{repo}: squash merges, auto-merge; ruleset {RULESET!r} requires {REQUIRED!r}; "
          "workflows may open pull requests; the environment release waits for the owner")


def main():
    if len(sys.argv) == 2 and sys.argv[1] == "settings":
        settings()
    elif sys.argv[1:] == ["settings", "oxlift"]:
        settings(own=True)
    elif len(sys.argv) >= 4 and sys.argv[1] == "fill":
        extra = dict(a.split("=", 1) for a in sys.argv[4:])
        fill(sys.argv[2], sys.argv[3], extra)
    elif len(sys.argv) == 3 and sys.argv[1] == "check-public":
        err = check_public(sys.argv[2], [ROOT, os.environ.get("WORK", ""), os.environ.get("LANG_SRC", ""),
                                         os.environ.get("LANG_BUILD", "")])
        if err:
            sys.exit(f"repo.py: {err}")
    elif len(sys.argv) == 3 and sys.argv[1] == "value":
        print(REPO_URL if sys.argv[2] == "REPO_URL" else LIB.facts()[sys.argv[2]])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
