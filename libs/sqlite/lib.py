"""What SQLite says of its repository (core/repo.py loads it): its URL, the
crates' allowed dependencies, the facts the crates' templates name. The
data the shell scripts read is lib.sh."""
import os
import re
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
REPO_URL = "https://github.com/timur-shaikhulin/ox-sqlite"
# The safe crates' only dependencies (D39), the first ones
# required, the engine first: ox-sqlite, the zones' files (jiff-tzdb, on Windows; nix and file-guard by the feature byte_range_locks only);
# ox-rusqlite, the engine, rusqlite's iterators and flag sets
# (bitflags) and the optional conversions of D34. Gate `crate`
# (core/crate.sh) checks them.
SAFE_DEPS = {
    "ox-sqlite": (("jiff-tzdb",), ("nix", "file-guard")),
    "ox-rusqlite": (("ox-sqlite",), ("fallible-iterator", "fallible-streaming-iterator", "bitflags", "chrono", "time",
                                     "jiff", "uuid", "url", "serde_json", "csv")),
}


def lock(path):
    """A sourced file's KEY=VALUE lines (toolchain.lock, lib.sh)."""
    out = {}
    for line in open(path):
        m = re.match(r"^(\w+)=(\"[^\"]*\"|[^\s$(]\S*)", line)
        if m:
            out[m.group(1)] = m.group(2).strip('"')
    return out


def words(items):
    """A list in prose: `a`, `b` and `c`."""
    items = [f"`{x}`" for x in items]
    return items[0] if len(items) == 1 else ", ".join(items[:-1]) + " and " + items[-1] if items else "none"


def facts():
    t = lock(os.path.join(ROOT, "toolchain.lock"))
    t.update(lock(os.path.join(HERE, "lib.sh")))
    # (what is translated: the input, oxlift.toml: core/libtoml.py)
    with open(os.environ.get("OXLIFT_TOML") or os.path.join(HERE, "oxlift.toml"), "rb") as f:
        toml = tomllib.load(f)
    src = toml["source"]
    a, b, c = (src["version"].split(".") + ["0"])[:3]
    t["SQLITE_VERSION"] = f"{int(a)}{int(b):02d}{int(c):02d}00"
    t["SQLITE_AMALGAMATION_SHA3"] = src["sha3"]
    v = int(t["SQLITE_VERSION"])
    f = {
        "SQLITE_VERSION": f"{v // 1000000}.{v // 10000 % 100}.{v // 100 % 100}",
        "SQLITE_SHA3": t["SQLITE_AMALGAMATION_SHA3"],
        "RUST_MIN": t["RUST_MIN_VERSION"].removesuffix(".0"),
        "RUSTC_VERSION": t["RUSTC_VERSION"],
        "RUSQLITE_VERSION": t["RUSQLITE_VERSION"],
        # (what a Cargo.toml names: "0.1" takes 0.1.0 and what is compatible with it)
        "RUSQLITE_API": t["RUSQLITE_VERSION"].rsplit(".", 1)[0],
        "CRATES_REQ": toml["crates"]["version"].rsplit(".", 1)[0],
        "LLVM_COMMIT": t["LLVM_COMMIT"],
        "REPO_URL": REPO_URL,
        "SQLITE_VERSION_NUMBER": t["SQLITE_VERSION"],
        "SLT_CHECKIN": t["SLT_CHECKIN"],
    }
    locks = os.path.join(HERE, "tests", "crate", "sqlite3")
    fns = [l.split() for l in open(os.path.join(locks, "api-coverage.txt")) if l.startswith("function ")]
    f["API_TYPED"] = str(sum(1 for x in fns if x[2] == "typed"))
    f["API_TESTED"] = str(sum(1 for x in fns if x[2] == "typed" and "tested" in x[3:]))
    verdicts = {}
    for l in open(os.path.join(locks, "rusqlite-api.txt")):
        m = re.match(r"^(\S+) (pass|fail|n/a)", l)
        if m:
            verdicts[m.group(1)] = m.group(2)
    passed = [n for n, s in verdicts.items() if s == "pass"]
    failed = sorted(n for n, s in verdicts.items() if s == "fail")
    f["RUSQLITE_PASS"] = str(len(passed))
    f["RUSQLITE_APPLICABLE"] = str(len(passed) + len(failed))
    f["RUSQLITE_FAILS"] = words(failed)
    return f

