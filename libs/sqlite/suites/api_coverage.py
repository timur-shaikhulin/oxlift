#!/usr/bin/env python3
"""How much of SQLite's C API the safe crate covers (docs/api-coverage.md).
The measure of the API's coverage (D20): every item sqlite3.h
declares is in the safe API with Rust types, or listed as not applicable.

Inputs (libs/sqlite/suites/api_coverage.sh makes them): AST, clang's JSON AST of
sqlite3.h with the crates' options; FACTS, the crate's api.json (the
pointer facts); LIB, the safe crate's src/lib.rs (its
`mod capi`, Level 1, re-exported at the root); CONSTS, the header's constants (bindgen's: the
crate's src/api_consts.rs); TESTS, the folder of the crate's tests.

A function's status:
  typed        in `capi`, every parameter and the result a Rust type
  raw pointer  in `capi`, but a parameter or the result is a bare `Ptr` or `Handle<Void>` (an
               address in the library's memory: nothing says what it holds)
  missing      not in `capi` (the generator says why)
  not built    declared by the header, not compiled with these options
"Needs": the kind of work that completes it. "Tested": a test calls it.
Output: Markdown on stdout; with LOCK, also the lock: one line per item
of the header, `KIND NAME STATUS` (and `tested` for a function a test
calls), sorted, which libs/sqlite/tests/crate/sqlite3/api-coverage.txt holds.
Usage: api_coverage.py AST FACTS LIB CONSTS TESTS [LOCK]"""
import collections
import glob
import json
import os
import re
import sys

ast = json.load(open(sys.argv[1]))
facts = collections.defaultdict(list)
for p in json.load(open(sys.argv[2]))["pointers"]:
    facts[p["function"]].append(p)
sys.argv[1:] = sys.argv[2:]
lib = open(sys.argv[2]).read()
consts = sorted(set(re.findall(r"^pub const (\w+)", open(sys.argv[3]).read(), re.M)))
tests = "".join(open(f).read() for f in glob.glob(os.path.join(sys.argv[4], "**", "*.rs"), recursive=True))

api = lib[re.search(r"\n(?:pub )?mod capi \{", lib).start():]   # (private: re-exported at the root)
# (files the API includes: its constants)
for inc in re.findall(r'^\s*include!\("([^"]+)"\);', api, re.M):
    api += open(os.path.join(os.path.dirname(sys.argv[2]), inc)).read()
sigs = dict(re.findall(r"^\s+pub fn (sqlite3\w*)(?:<[^>(]*>)?\((.*)$", api, re.M))
missing = dict(re.findall(r"^\s+// (sqlite3\w*): not in the API \((.*)\)$", api, re.M))
called = set(re.findall(r"\.(sqlite3\w*)\(", tests))
root_consts = set(re.findall(r"^pub const (\w+)", lib, re.M))

fns, records, typedefs, variables, field_names = {}, {}, {}, [], {}
for d in ast["inner"]:
    k, n = d.get("kind"), d.get("name", "")
    if d.get("isImplicit"):
        continue
    if k == "FunctionDecl" and n.startswith("sqlite3"):
        q = d["type"]["qualType"]
        ps = [p["type"]["qualType"] for p in d.get("inner", []) if p.get("kind") == "ParmVarDecl"]
        fns[n] = (q.split("(")[0].strip(), ps, "..." in q)
    elif k == "RecordDecl" and n and d.get("completeDefinition"):
        records[n] = [f["type"]["qualType"] for f in d.get("inner", []) if f.get("kind") == "FieldDecl"]
        field_names[n] = [f.get("name", "") for f in d.get("inner", []) if f.get("kind") == "FieldDecl"]
    elif k == "TypedefDecl":
        typedefs[n] = d["type"]["qualType"]
    elif k == "VarDecl":
        variables.append(n)

# a method table: most of its fields function pointers (a version field
# aside), as the generator decides (R-Tree's structs, data with a
# destructor among it, are data structs)
TABLES = {r for r, fs in records.items()
          if sum("(*)" in t for t in fs) > sum("(*)" not in t and n != "iVersion" for t, n in zip(fs, field_names[r]))}
# method tables not applicable (owner, 2026-12-11):
# the library's memory is crt's and an instance is used by one thread at
# a time; SQLITE_CONFIG_PCACHE (the first page cache's methods) is ignored
TABLES_NA = {
    "sqlite3_mem_methods": "the memory is crt's",
    "sqlite3_mutex_methods": "one thread at a time uses an instance",
    "sqlite3_pcache_methods": "ignored by the library (SQLITE_CONFIG_PCACHE)",
}
OBJ = re.compile(r"\b(" + "|".join(sorted(records)) + r")\b")
MEMORY = {"sqlite3_malloc", "sqlite3_malloc64", "sqlite3_realloc", "sqlite3_realloc64", "sqlite3_free", "sqlite3_msize"}
OTHER_PLATFORM = {n for n in fns if n.startswith("sqlite3_win32_")}
DEBUG_ONLY = {"sqlite3_mutex_held", "sqlite3_mutex_notheld"}
# off by choice (D21): their option costs every user speed
OFF_BY_CHOICE = {"sqlite3_stmt_scanstatus", "sqlite3_stmt_scanstatus_v2", "sqlite3_stmt_scanstatus_reset"}


def is_fn(t):
    t = typedefs.get(t, t)
    return "(*)" in t


def needs(n):
    """The kinds of parameter that keep a function from being typed, and
    the kinds of work that deal with them."""
    ret, ps, va = fns[n]
    kinds, items = [], set()
    if va:
        kinds.append("variadic"); items.add("variadic arguments")
    fk = {p["kind"]["value"] for p in facts[n] if "kind" in p}
    if "userdata" in fk:
        kinds.append("user data"); items.add("closures")
    if any("length" in p.get("missing", []) for p in facts[n]):
        kinds.append("an argument its op gives a type"); items.add("variadic arguments")
    for t in ps:
        if is_fn(t):
            if t == "sqlite3_destructor_type" or re.fullmatch(r"void \(\*\)\(void \*\)", t):
                kinds.append("destructor")
                items.add("closures" if "userdata" in fk or n.endswith("_hook") else "variadic arguments" if "variadic arguments" in items else "typed buffers")
            else:
                kinds.append("callback"); items.add("closures")
        elif "va_list" in t:
            kinds.append("va_list"); items.add("variadic arguments")
        elif OBJ.search(t):
            kinds.append("struct"); items.add("struct views")
    if OBJ.search(ret):
        kinds.append("struct"); items.add("struct views")
    if n in MEMORY:
        kinds.append("library memory"); items.add("typed buffers")
    return sorted(set(kinds)), items


rows, stat = [], collections.Counter()
for n in sorted(fns):
    kinds, items = needs(n)
    if n in sigs:
        # (an untyped pointer: `Ptr`, or `Handle<Void>`; one an op
        # decides the type of, by a rule, is typed by design)
        ops = sum(1 for p in facts[n] if p.get("kind", {}).get("value") == "op")
        status = "raw pointer" if len(re.findall(r"\bPtr\b|Handle<Void>", sigs[n])) > ops else "typed"
        if status == "typed":
            kinds, items = [], set()
        elif not items:
            kinds.append("buffer, string or out-parameter"); items.add("typed buffers")
    elif n in missing:
        status = "missing"
    else:
        status = "not built"
        if n in OTHER_PLATFORM:
            kinds, items = ["Windows only"], {"not applicable"}
        elif n in DEBUG_ONLY:
            kinds, items = ["debug builds only"], {"not applicable"}
        elif n in OFF_BY_CHOICE:
            kinds, items = ["its option makes SQLite 70% slower (D21)"], {"not applicable"}
        else:
            items.add("its option")
    stat[status] += 1
    rows.append((n, status, ", ".join(kinds), ", ".join(sorted(items)), "yes" if n in called else ""))

total = len(fns)
na = sum(1 for r in rows if r[3] == "not applicable")
print(f"| Functions of sqlite3.h | {total} |")
print("| --- | ---: |")
for s in ("typed", "raw pointer", "missing", "not built"):
    print(f"| {s} | {stat[s]} |")
print(f"| not applicable (other platform, debug only, off by choice; among the not built) | {na} |")
print(f"| **goal: typed** | **{total - na}** |")
print(f"| called by a test of the crate | {sum(1 for r in rows if r[4])} |")
print()
by_item = collections.Counter()
for r in rows:
    if r[1] != "typed":
        for i in r[3].split(", "):
            by_item[i] += 1
print("| Needs | Functions |")
print("| --- | ---: |")
for i, c in sorted(by_item.items()):
    print(f"| {i} | {c} |")
print()
members = sum(sum(1 for t in records[r] if "(*)" in t) for r in TABLES)
print("| Other items of the header | Declared | In the safe API |")
print("| --- | ---: | ---: |")
print(f"| Constants | {len(consts)} | 0 as API ({len(set(consts) & root_consts)} exist at the crate's root, where the translation uses them) |")
in_api0 = lambda kind, n: re.search(r"^\s*pub (?:" + kind + r") " + re.escape(n) + r"\b", api, re.M) is not None
print(f"| Method tables (structs of function pointers: {', '.join(sorted(TABLES))}) | {len(TABLES)}, {members} methods | "
      f"{sum(1 for t in TABLES if in_api0('struct|trait', t))} (a struct of closures); "
      f"not applicable: {', '.join(f'{t} ({w})' for t, w in sorted(TABLES_NA.items()))} |")
print(f"| Data structs ({', '.join(sorted(set(records) - TABLES))}) | {len(records) - len(TABLES)} | "
      f"{sum(1 for t in set(records) - TABLES if in_api0('struct', t) or re.search(r'^\s*pub use crate::engine::\{' + re.escape(t) + ',', api, re.M))} "
      f"(fields through views) |")
print(f"| Callback types ({', '.join(sorted(t for t, q in typedefs.items() if '(*)' in q))}) | {sum(1 for q in typedefs.values() if '(*)' in q)} | 0 |")
print(f"| Global variables ({', '.join(variables)}) | {len(variables)} | 0 |")
print()
# the lock: every item and its status
in_api = lambda kind, n: re.search(r"^\s*pub (?:" + kind + r") " + re.escape(n) + r"\b", api, re.M) is not None
lock = [f"function {r[0]} {r[1].replace(' ', '-')}" + (" tested" if r[4] else "") for r in rows]
lock += [f"constant {c} {'present' if in_api('const', c) else 'absent'}" for c in consts]
# a method table: Level 1's struct of closures; a data struct: the
# engine's record and views, re-exported (its fields by name)
table_in = lambda t: in_api('struct|trait', t)
struct_in = lambda t: in_api('struct', t) or re.search(r"^\s*pub use crate::engine::(?:\{" + re.escape(t) + r",|" + re.escape(t) + r";)", api, re.M) is not None
lock += [f"table {t} {'present' if table_in(t) else 'not-applicable' if t in TABLES_NA else 'absent'}" for t in sorted(TABLES)]
lock += [f"struct {t} {'present' if struct_in(t) else 'absent'}" for t in sorted(set(records) - TABLES)]
fn_types = sorted(t for t, q in typedefs.items() if "(*)" in q)
lock += [f"callback {t} {'present' if in_api('type|trait', t) else 'absent'}" for t in fn_types]
lock += [f"global {v} {'present' if in_api('fn', v) else 'absent'}" for v in variables]
if len(sys.argv) > 5:
    open(sys.argv[5], "w").write("\n".join(sorted(lock)) + "\n")

print("| Function | Status | Why not typed | Needs | Tested |")
print("| --- | --- | --- | --- | --- |")
for r in rows:
    print("| " + " | ".join(r) + " |")
