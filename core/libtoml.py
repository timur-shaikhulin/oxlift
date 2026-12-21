#!/usr/bin/env python3
"""A library's input, `oxlift.toml`: what is translated ([source]: name,
version, url, sha3), with which images ([images]: oxlift, gates, by
digest), into which version of the crates ([crates]: version).

  libtoml.py env FILE      shell assignments (OXLIFT_SOURCE_NAME, _VERSION,
                           _URL, _SHA3, OXLIFT_IMAGE_OXLIFT, _GATES,
                           OXLIFT_CRATES_VERSION), for a lib.sh to eval
  libtoml.py check FILE    the file is well formed (exit 1 and why, if not)
  libtoml.py get FILE TABLE.KEY

Python's standard library only."""
import re
import shlex
import sys
import tomllib

KEYS = {"source": ("name", "version", "url", "sha3"), "images": ("oxlift", "gates"), "crates": ("version",)}


def load(path):
    with open(path, "rb") as f:
        t = tomllib.load(f)
    bad = []
    for table, keys in KEYS.items():
        if not isinstance(t.get(table), dict):
            bad.append(f"no [{table}]")
            continue
        for k in keys:
            if not isinstance(t[table].get(k), str):
                bad.append(f"[{table}] {k} is not a string")
        for k in t[table]:
            if k not in keys:
                bad.append(f"[{table}] {k} is not known")
    for table in t:
        if table not in KEYS:
            bad.append(f"[{table}] is not known")
    if not bad:
        s, c = t["source"], t["crates"]
        if not re.fullmatch(r"[a-z][a-z0-9_-]*", s["name"]):
            bad.append("[source] name")
        if not re.fullmatch(r"\d+(\.\d+){1,3}", s["version"]):
            bad.append("[source] version is not N.N or N.N.N")
        if not re.fullmatch(r"https://\S+", s["url"]):
            bad.append("[source] url is not https")
        if not re.fullmatch(r"[0-9a-f]{64}", s["sha3"]):
            bad.append("[source] sha3 is not 64 hex digits (SHA3-256)")
        if not re.fullmatch(r"\d+\.\d+\.\d+", c["version"]):
            bad.append("[crates] version is not N.N.N")
        for k in KEYS["images"]:
            v = t["images"][k]
            # (empty: not published yet; else by digest, never by tag)
            if v and not re.fullmatch(r"[a-z0-9./-]+@sha256:[0-9a-f]{64}", v):
                bad.append(f"[images] {k} is not NAME@sha256:DIGEST")
    if bad:
        sys.exit(f"{path}: " + "; ".join(bad))
    return t


def main(argv):
    if len(argv) < 3 or argv[1] not in ("env", "check", "get"):
        sys.exit(__doc__)
    t = load(argv[2])
    if argv[1] == "env":
        s = t["source"]
        out = {"OXLIFT_SOURCE_NAME": s["name"], "OXLIFT_SOURCE_VERSION": s["version"], "OXLIFT_SOURCE_URL": s["url"],
               "OXLIFT_SOURCE_SHA3": s["sha3"], "OXLIFT_IMAGE_OXLIFT": t["images"]["oxlift"],
               "OXLIFT_IMAGE_GATES": t["images"]["gates"], "OXLIFT_CRATES_VERSION": t["crates"]["version"]}
        print("\n".join(f"{k}={shlex.quote(v)}" for k, v in out.items()))
    elif argv[1] == "get":
        table, _, key = argv[3].partition(".")
        print(t[table][key])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
