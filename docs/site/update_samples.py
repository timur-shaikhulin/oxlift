#!/usr/bin/env python3
"""Copies the page's code samples from their sources into data/samples.json.

    python3 update_samples.py OXLIFT_CHECKOUT OX_SQLITE_CHECKOUT SQLITE3_C

The code is taken as it is. `pairs` names the lines that belong together
(C lines, Rust lines; from 1): look at them again when the script says a
sample's code changed.
"""
import json, re, sys
from pathlib import Path

SAMPLES = [
    dict(tab="SQLite: a linked list", fn="sqlite3CloseSavepoints", src="sqlite",
         note="clang put SQLite’s own free inside the loop and dropped its null test, because the loop has already made it. The names are still C’s.",
         pairs=[("1", "1"), ("2-3", "2-3,7"), ("4", "4-5"), ("5", "6"), ("7", "9"), ("8", "10"), ("9", "11")]),
    dict(tab="SQLite: recursion", fn="fts3ExprCheckDepth", src="sqlite",
         note="C calls itself twice. clang turned the second call into a loop, and oxlift reads the program after clang has optimized it, so the Rust has a loop too.",
         pairs=[("1", "1"), ("3", "2-4,16-18"), ("4-5", "5-7,19-21"), ("7", "9-11"), ("8", "12-14"), ("9", "8,15,22")]),
    dict(tab="Reverse a string", fn="reverse", src="reverse",
         note="Every byte is read and written through mem. An index that runs off the end of the memory stops with a panic.",
         pairs=[("1", "1"), ("2", "2,6"), ("3", "3-5,7,16-19"), ("4", "8-9"), ("5", "10-14"), ("6", "15")]),
    dict(tab="A qsort callback", fn="by_value", src="sort",
         note="The Rust keeps integers unsigned, so they wrap as the compiled C’s do, and casts to signed where C compares signed numbers.",
         pairs=[("1", "1"), ("2", "2-3"), ("3", "4-5")]),
    dict(tab="A null-pointer bug", fn="main", rust="c_main", src="bug", out=True,
         note="If the argument has no colon, strchr returns null and the C writes through it. The system kills the C program, if you are lucky. The Rust panics and says why:",
         pairs=[("1", "1-2"), ("2-3", "3-5"), ("4", "6-7"), ("5", "8"), ("6", "9-10"), ("7", "11")]),
]


def body(text, start):
    """The function whose first line begins at or after `start`, to its closing brace."""
    lines = text[start:].split("\n")
    return lines[:next(i for i, l in enumerate(lines) if l.startswith("}")) + 1]


def find(text, pattern, what):
    m = re.search(pattern, text, re.M)
    return m.start() if m else sys.exit(f"not found: {what}")


def main(oxlift, ox_sqlite, sqlite3_c):
    path = Path(__file__).resolve().parent / "data/samples.json"
    old = {s["fn"]: s for s in json.loads(path.read_text())} if path.exists() else {}
    engine = "\n".join(p.read_text() for p in sorted(Path(ox_sqlite, "crates/ox-sqlite/src/engine/ir/fns").glob("*.rs")))
    amalgamation, out = Path(sqlite3_c).read_text(), []
    for s in SAMPLES:
        lib = s["src"] == "sqlite"
        ex = Path(oxlift, "examples", s["src"])
        c = amalgamation if lib else ex.with_suffix(".c").read_text()
        rs = engine if lib else ex.with_suffix(".rs").read_text()
        fn, rust = s["fn"], s.get("rust", s["fn"])
        s["c"] = body(c, find(c, rf"^\w[\w *]*\b{fn}\([^;]*\{{$", f"{fn} in C"))
        s["rust_code"] = body(rs, find(rs, rf"^pub fn {rust}\(", f"{rust} in Rust"))
        if s.pop("out", False):
            s["output"] = ex.with_suffix(".out").read_text().strip().split("\n")[-1]
        if fn in old and (old[fn]["c"], old[fn]["rust_code"]) != (s["c"], s["rust_code"]):
            print(f"{fn}: the code changed, check its pairs and its note")
        out.append(s)
    path.write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n")
    print(f"{len(out)} samples")


if __name__ == "__main__":
    main(*sys.argv[1:4]) if len(sys.argv) == 4 else sys.exit(__doc__)
