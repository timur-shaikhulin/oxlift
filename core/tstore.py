"""The translation store: the translator's work recorded, for the gates to
run without the translator (docs/ci-gates.md; the generated repository's
gates/translations).

lang/c/translate.py calls the translator (clang to ClangIR, cir-rust, and the
pinned clang's and bindgen's reading of a header) through memo(). With
OXLIFT_TSTORE=DIR:

  OXLIFT_TSTORE_MODE=record   each call runs, and what it wrote (the files
                              of the translator's kinds it created or changed
                              under the folders it is given) and what it
                              returned are kept in a folder of DIR named
                              after what it makes and its key (made of its
                              arguments): call.json, then d0/, d1/, ...
  OXLIFT_TSTORE_MODE=replay   no call runs: its files and result come from
                              DIR (an error when DIR has no such call)

A key names its paths relative to the places a run's files live (the
repository, the work folder, the gates' run, a temporary folder), so a run
in another folder on another machine finds the same keys. Nothing else of
the machine is in a key: the store is recorded and replayed with the same
oxlift commit and inputs (toolchain.lock), and the gates that replay it
check that (core/gates.py --replay).

Without OXLIFT_TSTORE, memo() just calls."""
import hashlib
import json
import os
import re
import shutil
import tempfile
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
_lock = threading.Lock()
# the files the translator writes (Rust, its reports, the C thunks it
# compiles beside the Rust, a manifest, a text): what a call's folders hold
# of other kinds (a C program built there at the same time) is not its
KINDS = {".rs", ".json", ".c", ".h", ".toml", ".txt", ".md"}


def mode():
    d = os.environ.get("OXLIFT_TSTORE")
    if not d:
        return None
    m = os.environ.get("OXLIFT_TSTORE_MODE", "replay")
    if m not in ("record", "replay"):
        raise SystemExit(f"tstore: OXLIFT_TSTORE_MODE={m}: record or replay")
    return m


def _places():
    """The folders a path is named relative to, the longest first."""
    p = []
    for name, var in (("G", "OXLIFT_GATES_RUN"), ("WORK", "WORK"), ("ROOT", None)):
        v = os.environ.get(var) if var else ROOT
        if v:
            p.append((name, os.path.realpath(v)))
    p.append(("TMP", os.path.realpath(tempfile.gettempdir())))
    return sorted(p, key=lambda x: -len(x[1]))


def normalize(x):
    """x (str, list, dict, tuple, None, number) with its paths named by place."""
    if isinstance(x, str):
        for name, path in _places():
            x = x.replace(path + "/", f"@{name}/")
            # (a path as a regular expression: bindgen's --allowlist-file)
            x = x.replace(re.escape(path) + "/", f"@{name}/")
            if x == path:
                x = f"@{name}"
        # (a temporary folder's own random name)
        x = re.sub(r"@TMP/(tmp|oxlift)[\w.-]*", r"@TMP/\1", x)
        return x
    if isinstance(x, (list, tuple)):
        return [normalize(y) for y in x]
    if isinstance(x, dict):
        return {k: normalize(v) for k, v in sorted(x.items())}
    return x


def key(kind, args):
    text = json.dumps([kind, normalize(args)], sort_keys=True)
    return hashlib.sha256(text.encode()).hexdigest()[:32], text


# What decides the translator's work besides its own commit (the rules are
# compiled into it but live here): a store recorded with the same inputs
# answers HEAD's gates as well as one recorded at HEAD
# (core/gates_tree.sh). The language module's own (lang/*/module.py: INPUTS); of
# lang/ and libs/ besides: the C (sources, headers, rule
# files) and what a library's translation reads besides (LIB_FILES: its
# lib.sh, options, header documentation parser); the rest there is tests
# and scripts.
INPUTS = ("oxlift", "core/tstore.py", "core/env.sh", "toolchain.lock")
INPUT_SUFFIXES = (".c", ".h", ".cpp", ".hpp")
LIB_FILES = ("lib.sh", "oxlift.toml", "options", "header_docs.py", "DEFAULT")


def inputs(root, rev="HEAD"):
    """The hash of the translation's inputs at commit rev of the repository
    at root (git's object ids, so a commit's, not the working tree's)."""
    import subprocess
    import langs
    lang_inputs = [p for m in langs.modules() for p in m.INPUTS]
    ls = subprocess.run(["git", "-C", root, "ls-tree", "-r", rev, "--", *INPUTS, "lang", "libs"],
                        stdout=subprocess.PIPE, text=True, check=True).stdout
    def kept(path):
        if path in INPUTS or any(path == p or path.startswith(p + "/") for p in lang_inputs):
            return True
        return path.endswith(INPUT_SUFFIXES) or os.path.basename(path) in LIB_FILES
    lines = [l for l in ls.splitlines() if kept(l.split("\t", 1)[1])]
    return hashlib.sha256("\n".join(lines).encode()).hexdigest()[:32]


def _state(dirs):
    s = {}
    for k, d in enumerate(dirs):
        if not os.path.isdir(d):
            continue
        for base, subdirs, files in os.walk(d):
            subdirs[:] = [x for x in subdirs if x != "target"]
            for f in files:
                p = os.path.join(base, f)
                if os.path.splitext(f)[1] not in KINDS or f.endswith(".syms.json"):
                    continue          # (not the translator's: a build beside it, ClangIR)
                st = os.lstat(p)
                s[(k, os.path.relpath(p, d))] = (st.st_size, st.st_mtime_ns)
    return s


def _name(kind, args, k):
    """A call's folder in the store: what it makes (its first path, by
    place), then its key's start: `progs-3fa2c1e09b1d`."""
    flat = []

    def walk(x):
        if isinstance(x, str):
            flat.append(x)
        elif isinstance(x, (list, tuple)):
            for y in x:
                walk(y)
        elif isinstance(x, dict):
            for y in x.values():
                walk(y)
    walk(normalize(args))
    path = next((x for x in flat if x.startswith("@") and "/" in x), "")
    path = re.sub(r"^@(G|ROOT/build|ROOT|WORK|TMP)/", "", path)
    if os.path.splitext(path)[1]:
        path = os.path.dirname(path)
    name = re.sub(r"[^\w.-]+", ".", path.replace("/", ".")).strip(".") or "call"
    if kind not in ("translate", "cir-rust-safe"):
        name = f"{kind}.{name}"
    return f"{name}-{k[:12]}"


def _find(store, k):
    for n in os.listdir(store):
        if n.endswith("-" + k[:12]) and os.path.isfile(os.path.join(store, n, "call.json")):
            return os.path.join(store, n)
    return None


def memo(kind, args, dirs, fn):
    """fn() through the store (see the module's docstring): args its key,
    dirs the folders it writes in; its result must be JSON. A call's record
    is a folder: call.json (the call, its result), and what it wrote, under
    d0/, d1/, ... (one for each of dirs): text, which git keeps as the
    changes from one version to the next."""
    m = mode()
    if m is None:
        return fn()
    store = os.path.realpath(os.environ["OXLIFT_TSTORE"])
    os.makedirs(store, exist_ok=True)
    k, text = key(kind, args)
    if m == "replay":
        rec_dir = _find(store, k)
        if not rec_dir:
            raise SystemExit(f"tstore: not recorded: {text}")
        with open(os.path.join(rec_dir, "call.json")) as f:
            rec = json.load(f)
        for n, d in enumerate(dirs):
            src = os.path.join(rec_dir, f"d{n}")
            if os.path.isdir(src):
                shutil.copytree(src, d, dirs_exist_ok=True)
        r = rec["result"]
        return tuple(r) if rec.get("tuple") else r
    before = _state(dirs)
    r = fn()
    after = _state(dirs)
    changed = sorted(p for p, v in after.items() if before.get(p) != v)
    final = os.path.join(store, _name(kind, args, k))
    tmp = final + ".tmp%d" % os.getpid()
    if os.path.exists(tmp):
        shutil.rmtree(tmp)
    for n, rel in changed:
        dst = os.path.join(tmp, f"d{n}", rel)
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(os.path.join(dirs[n], rel), dst)
    os.makedirs(tmp, exist_ok=True)
    with open(os.path.join(tmp, "call.json"), "w") as f:
        json.dump({"call": json.loads(text), "result": list(r) if isinstance(r, tuple) else r,
                   "tuple": isinstance(r, tuple), "files": len(changed)}, f, indent=1)
        f.write("\n")
    with _lock:
        if os.path.exists(final):
            shutil.rmtree(final)
        os.rename(tmp, final)
    return r
