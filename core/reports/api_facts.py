#!/usr/bin/env python3
"""The API's pointer facts (docs/api-facts.md): for every
pointer parameter and pointer result of the library's API, what a safe
signature needs to know, each fact with its source (header, body, llvm,
rule). From cir-rust's api.json (--api-facts).

A pointer is complete when its kind has every fact it needs (a buffer its
length, a result or an out-pointer its owner, a scalar place its access);
the rest stay `Ptr` in the API, the missing fact named.
Output: Markdown on stdout; with LOCK, the lock: one line per pointer,
`FUNCTION PARAM NAME kind=.. [length=..] [owner=..] [access=..] [null=..]
[kept=..] [missing=..]` (the library's LIB_LOCKS/api-facts.txt).
Usage: api_facts.py API_JSON [LOCK]"""
import collections
import json
import sys

d = json.load(open(sys.argv[1]))
ps = d["pointers"]
s = d["summary"]
FACTS = ["kind", "length", "owner", "access", "null", "kept"]


def pct(a, b):
    return f"{100 * a / b:.1f}%" if b else "-"


print("| The API's pointers | |")
print("| --- | ---: |")
print(f"| pointer parameters and results | {s['pointers']} |")
print(f"| **with every fact their kind needs** | **{s['complete']} ({pct(s['complete'], s['pointers'])})** |")
for k, n in sorted(s.get("missing", {}).items()):
    print(f"| missing {k} | {n} |")
print()
print("| Kind | Pointers | What it becomes |")
print("| --- | ---: | --- |")
WHAT = {
    "handle": "a checked handle", "handle_out": "`&mut Option<Handle>`", "bytes_in": "`&[u8]` / `&CStr`",
    "bytes_out": "`&mut [u8]`", "borrowed": "a slice borrowed from the library (D32)",
    "owned": "copied out, freed by its function", "out": "`&mut T`", "in": "`&T`", "inout": "`&mut T`",
    "string_out": "an owned string the caller frees", "tail_out": "an offset into the input",
    "callback": "a closure", "userdata": "what the closure captures, or a Rust value",
    "destructor": "not a parameter: the library drops the closures or the value",
    "cast": "a callback the library calls as another type (not in the API)",
    "op": "`Ptr` by design: its type depends on an op or event (read with `Library`'s accessors)",
    "unused": "not a parameter: what only C needs (an extension's API table)",
    "strings_out": "`&mut Option<Vec<Option<CString>>>` (copied out, freed)",
    "array_in": "`&[T]` (a callback's array, its length another argument)",
    "handles": "`&[Handle]` (a callback's argument)", "unknown": "`Ptr` (its type depends on an op)", "struct": "a trait / typed struct",
    "alloc": "the allocator's block (`Ptr`)", "filename": "a filename handle", "strings": "a slice of strings",
}
for k, n in sorted(s["kinds"].items(), key=lambda x: -x[1]):
    print(f"| {k} | {n} | {WHAT.get(k, '')} |")
src = collections.Counter()
for p in ps:
    for f in FACTS:
        if f in p:
            src[p[f]["source"].split(" ")[0]] += 1
print()
print("Where the facts come from: " + ", ".join(f"{k} {n}" for k, n in src.most_common()) + ".")
miss = [p for p in ps if p.get("missing")]
if miss:
    print()
    print("| Function | Pointer | Missing |")
    print("| --- | --- | --- |")
    for p in miss:
        print(f"| {p['function']} | {p['name']} (`{p['ctype']}`) | {', '.join(p['missing'])} |")

if len(sys.argv) > 2:
    lines = []
    for p in ps:
        parts = [p["function"], str(p["param"]), p["name"]]
        for f in FACTS:
            if f in p:
                parts.append(f"{f}={p[f]['value']}")
        if p.get("missing"):
            parts.append("missing=" + ",".join(m.split(" ")[0] for m in p["missing"]))
        lines.append(" ".join(parts))
    open(sys.argv[2], "w").write("\n".join(sorted(lines)) + "\n")
