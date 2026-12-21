#!/usr/bin/env python3
"""A library's generated repository: its translation, every file generated
(docs/development.md, "The generated repository"). Called by core/repo.sh,
core/crate.sh and core/gates_tree.sh. The library's own part is its
module libs/LIB/lib.py (OXLIFT_LIB, default libs/DEFAULT's): REPO_URL,
SAFE_DEPS, facts(), changelog(), NOTICE and the templates' folder.

  repo.py fill TEMPLATE OUT [KEY=VALUE ...]
      TEMPLATE with its @KEY@ fields filled (the library's facts, then the
      KEY=VALUE given) and its leading <!-- ... --> comment dropped. A
      field left unfilled is an error.
  repo.py assemble SAFE OUT [PREVIOUS]
      the repository's tree in OUT (emptied first): the library's crates
      from SAFE (the first self-contained with its runtime folded in, the
      others depending on it by path), the gates (REPO_GATES_TREE) and the
      files of the repository's root; its CHANGELOG.md computed from
      PREVIOUS, the repository's previous tree.
  repo.py required-checks
      the CI's jobs that must pass for a pull request to merge: its job
      "CI passed" (which waits for every job of the CI but those that may
      fail, continue-on-error, and fails if one did); without one, each of
      those jobs by the name GitHub gives it (a matrix expanded).
  repo.py settings
      the repository's settings on GitHub, made what they must be (gh api;
      run again whenever the CI's jobs change): squash merges only, merged
      automatically when allowed, branches deleted when merged, and the
      ruleset "main: pull requests with green CI" on the default branch: no
      push but by a pull request, no force push or deletion, the required
      checks above (from GitHub Actions), no one bypassing it.
  repo.py value NAME
      one of the library module's values (REPO_URL, a fact)."""
import os
import re
import shutil
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class NoRepository:
    """A library without lib.py: crates only, no generated repository."""
    REPO_URL = None
    SAFE_DEPS = {}
    TEMPLATES = None
    NOTICE = None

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
# required: the library's list (gate `crate` and the assembly check them)
SAFE_DEPS = LIB.SAFE_DEPS
TEMPLATES = LIB.TEMPLATES


def check_deps(pkg, text):
    """An error message if the manifest `text` of the safe package `pkg`
    lacks a required dependency or names one beyond its allowed list."""
    # (a crate the library does not list: the runtime's own, the operating
    # system through nix and jiff)
    required, optional = SAFE_DEPS.get(pkg, (("jiff", "nix", "file-guard"), ()))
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


def head(path):
    return subprocess.run(["git", "-C", path, "rev-parse", "HEAD"], stdout=subprocess.PIPE, check=True,
                          text=True).stdout.strip()


def copy(src, dst, names):
    """The files and folders `names` of src, into dst."""
    os.makedirs(dst, exist_ok=True)
    for n in names:
        s = os.path.join(src, n)
        if os.path.isdir(s):
            shutil.copytree(s, os.path.join(dst, n))
        elif os.path.isfile(s):
            shutil.copy(s, os.path.join(dst, n))
        else:
            sys.exit(f"repo.py: no {s}")


def assemble(safe_out, out, previous=None):
    if os.path.isdir(out):
        shutil.rmtree(out)
    os.makedirs(out)
    # the safe crates as core/crate.sh made them, side by side: the first
    # self-contained with its runtime folded in, the others (a
    # Level 2) depending on it by path (and exact version: Cargo keeps the
    # version when it publishes)
    pkgs = list(SAFE_DEPS)
    first = pkgs[0]
    for safe_pkg in pkgs:
        copy(os.path.join(safe_out, safe_pkg), os.path.join(out, safe_pkg),
             ["Cargo.toml", "README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE"] + ([LIB.NOTICE] if LIB.NOTICE else []) +
             ["src", "tests", "examples"])
        text = open(os.path.join(out, safe_pkg, "Cargo.toml")).read()
        paths = re.findall(r'^(.*)\bpath\s*=.*$', text, re.M)
        allowed = [] if safe_pkg == first else [f'{first} = {{ version = "=']
        if len(paths) != len(allowed) or not all(p.startswith(a) for p, a in zip(paths, allowed)) or \
                (allowed and f'path = "../{first}" }}' not in text):
            sys.exit(f"repo.py: {safe_pkg}'s manifest: path dependencies {paths}")
        # the operating system through nix and jiff, not libc; nothing
        # but the allowed dependencies
        err = check_deps(safe_pkg, text)
        if err:
            sys.exit(f"repo.py: {err}")
    # the root: README, licences, the upstream's notice, git's settings
    tsrc = os.environ.get("LANG_SRC") or sys.exit("repo.py: LANG_SRC (core/env.sh)")
    fill(os.path.join(TEMPLATES, "README.md"), os.path.join(out, "README.md"),
         {"OXLIFT_COMMIT": head(ROOT), "LLVM_BRANCH_COMMIT": head(tsrc)})
    assets_src = os.path.join(TEMPLATES, "assets")
    if os.path.isdir(assets_src):
        shutil.copytree(assets_src, os.path.join(out, "assets"))
    for n in ("LICENSE-MIT", "LICENSE-APACHE"):
        shutil.copy(os.path.join(ROOT, n), os.path.join(out, n))
    if LIB.NOTICE:
        shutil.copy(os.path.join(safe_out, first, LIB.NOTICE), os.path.join(out, LIB.NOTICE))
    # the repository's own notice (the first crate's, under the repository's
    # name) and how to cite it (docs/decisions.md D68)
    lines = open(os.path.join(safe_out, first, "NOTICE")).read().split("\n")
    with open(os.path.join(out, "NOTICE"), "w") as f:
        f.write("\n".join([REPO_URL.rsplit("/", 1)[1]] + lines[1:]))
    if os.path.isfile(os.path.join(TEMPLATES, "CITATION.cff")):
        fill(os.path.join(TEMPLATES, "CITATION.cff"), os.path.join(out, "CITATION.cff"), {})
    with open(os.path.join(out, ".gitattributes"), "w") as f:
        f.write("# generated by oxlift (core/repo.sh): the translations are collapsed in diffs\n" +
                "".join(f"{p}/src/** linguist-generated\n" for p in pkgs) +
                "gates/translations/** linguist-generated -diff\ngates/data/** binary\n")
    with open(os.path.join(out, ".gitignore"), "w") as f:
        f.write("# generated by oxlift (core/repo.sh)\ntarget/\nCargo.lock\ngates/build/\n")
    # the CI: each crate's tests and examples, and the gates,
    # from the repository's own gates/
    os.makedirs(os.path.join(out, ".github", "workflows"))
    # the gates: everything the full gates need without the
    # translator (core/gates_tree.sh, REPO_GATES_TREE)
    if os.environ.get("REPO_GATES_TREE"):
        shutil.copytree(os.environ["REPO_GATES_TREE"], os.path.join(out, "gates"), symlinks=True)
    fill(os.path.join(TEMPLATES, "ci.yml"), os.path.join(out, ".github", "workflows", "ci.yml"), {})
    # the changelog: this tree against the previous one (the last of all)
    text = LIB.changelog(previous if previous and os.path.isdir(previous) else None, out, ROOT, tsrc)
    with open(os.path.join(out, "CHANGELOG.md"), "w") as f:
        f.write(text)
    err = check_public(out, [ROOT, tsrc, os.environ.get("WORK", ""), os.environ.get("LANG_BUILD", ""),
                             os.path.expanduser("~")])
    if err:
        sys.exit(f"repo.py: {err}")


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


def required_checks():
    """The names of the CI's jobs that must pass (see the docstring)."""
    import tempfile
    import yaml
    with tempfile.NamedTemporaryFile("r", suffix=".yml") as t:
        fill(os.path.join(TEMPLATES, "ci.yml"), t.name, {})
        ci = yaml.safe_load(open(t.name))
    if "ci" in ci["jobs"]:
        # (the job that passes when every other may-not-fail job passed: the
        # one required check; the others are checked to be in its needs)
        need = set(ci["jobs"]["ci"]["needs"])
        left = sorted(k for k, j in ci["jobs"].items() if k != "ci" and not j.get("continue-on-error") and k not in need)
        if left:
            sys.exit(f"repo.py: ci.yml: job ci does not wait for {left}")
        return [ci["jobs"]["ci"]["name"]]
    out = []
    for key, job in ci["jobs"].items():
        if job.get("continue-on-error"):
            continue
        name = job.get("name", key)
        matrix = job.get("strategy", {}).get("matrix", {})
        names = [name]
        for k, values in matrix.items():
            names = [n.replace("${{ matrix.%s }}" % k, str(v)) for n in names for v in values]
        if any("${{" in n for n in names):
            sys.exit(f"repo.py: the job {key}'s name is not known before it runs: {names}")
        out += names
    return out


RULESET = "main: pull requests with green CI"


def settings():
    import json
    repo = REPO_URL.removeprefix("https://github.com/")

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
        "name": RULESET, "target": "branch", "enforcement": "active", "bypass_actors": [],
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
                "required_status_checks": [{"context": c, "integration_id": actions} for c in required_checks()]}},
        ]}
    old = [r["id"] for r in gh(f"repos/{repo}/rulesets") or [] if r["name"] == RULESET]
    if old:
        gh("-X", "PUT", f"repos/{repo}/rulesets/{old[0]}", body=ruleset)
    else:
        gh("-X", "POST", f"repos/{repo}/rulesets", body=ruleset)
    print(f"{repo}: squash merges, auto-merge; ruleset {RULESET!r} requires {', '.join(required_checks())}")


def main():
    if len(sys.argv) == 2 and sys.argv[1] == "required-checks":
        print("\n".join(required_checks()))
    elif len(sys.argv) == 2 and sys.argv[1] == "settings":
        settings()
    elif len(sys.argv) >= 4 and sys.argv[1] == "fill":
        extra = dict(a.split("=", 1) for a in sys.argv[4:])
        fill(sys.argv[2], sys.argv[3], extra)
    elif len(sys.argv) in (4, 5) and sys.argv[1] == "assemble":
        assemble(*sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == "value":
        print(REPO_URL if sys.argv[2] == "REPO_URL" else LIB.facts()[sys.argv[2]])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main()
