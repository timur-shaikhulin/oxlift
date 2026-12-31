#!/usr/bin/env python3
"""The friendliness report (D56): what a user of the two
safe crates meets that is not yet friendly, each entry named.

  api_ux.py OUT SQLITE_H API_JSON OX_SQLITE_JSON OX_RUSQLITE_JSON
            OX_RUSQLITE_TOML RUSQLITE_JSON RUSQLITE_TOML REASONS

The *_JSON are rustdoc's JSON (format 61) of ox-sqlite, ox-rusqlite (all
features) and rusqlite (the features libs/sqlite/suites/api_ux.sh names); API_JSON the
safe crate's pointer facts (api.json); REASONS the committed exceptions
(crate, category, key, reason; tab-separated). Writes OUT/lock.txt (one
line per entry: crate, category, key, `todo` or `n/a: reason`) and
OUT/report.md (the summary and the entries).

The categories:
  ox-sqlite    docs         a public item without documentation
               docs-source  a function documented otherwise than by
                            SQLite's header (a line number of sqlite3.c)
               internal     a public item or signature naming the engine's
                            or the runtime's types (Ptr, Runtime, Record)
               root         the crate's root is not Level 1 (Level 1 under
                            the module `capi`, or no `Library` at the root)
               code         a function returning `i32` whose block in
                            sqlite3.h speaks of result codes (the header's
                            text: SQLITE_OK, "result code", "error code")
               out          an out-parameter (pointer facts: handle_out,
                            out, string_out) still a parameter of Level 1's
                            function: a value to return
               option       a handle parameter that is `Option`
               consts       an integer parameter of a kind that takes a group
                            of the header's constants (op, flags, a mode, an
                            encoding: CONST_PARAMS) not typed by its group
               text         a text parameter that takes only C's text
                            (`&CStr`), not `AsText`
  ox-rusqlite  docs, internal as above
               missing      rusqlite's public item (path, method, variant,
                            field, trait implementation) not in ox-rusqlite;
                            n/a by itself when it is `unsafe` in rusqlite
               extra        a public item rusqlite does not have (not a
                            trait implementation: more of those harms no one)
               feature      rusqlite's feature name ox-rusqlite does not
                            accept (the features libs/sqlite/suites/api_ux.sh leaves out
                            of the comparison are not counted)
"""
import json
import os
import re
import sys

INTERNAL = {"Ptr", "Runtime", "Record"}
# the names the header gives a parameter that takes a group of its
# constants (an op, flags, a mode, an encoding, a limit's id)
CONST_PARAMS = {"op", "flags", "mFlags", "prepFlags", "eMode", "eOp", "mTrace", "uMask", "enc", "eTextRep", "limitId",
                "id", "mask", "eType", "eOwn", "eNew", "eStatus"}


def load(path):
    d = json.load(open(path))
    if d.get("format_version") != 61:
        sys.exit(f"api_ux.py: {path}: rustdoc JSON format {d.get('format_version')}, this reads 61")
    return d


def ty(t, gen=None):
    """A type as short text: last path segments, no lifetimes; `gen`: the text of
    every generic parameter (an implementation's names are its own)."""
    if t is None:
        return "()"
    if isinstance(t, str):
        return t
    (k, v), = t.items()
    if k == "resolved_path":
        a = v.get("args") or {}
        args = [ty(x["type"], gen) for x in a.get("angle_bracketed", {}).get("args", []) if "type" in x]
        return v["path"].split("::")[-1] + (f"<{', '.join(args)}>" if args else "")
    if k == "generic":
        return gen or v
    if k == "primitive":
        return v
    if k == "borrowed_ref":
        return "&" + ("mut " if v["is_mutable"] else "") + ty(v["type"], gen)
    if k == "raw_pointer":
        return "*" + ("mut " if v["is_mutable"] else "const ") + ty(v["type"], gen)
    if k == "slice":
        return f"[{ty(v, gen)}]"
    if k == "array":
        return f"[{ty(v['type'], gen)}; {v['len']}]"
    if k == "tuple":
        return "(" + ", ".join(ty(x, gen) for x in v) + ")"
    if k == "dyn_trait":
        return "dyn " + " + ".join(x["trait"]["path"].split("::")[-1] for x in v["traits"])
    if k == "impl_trait":
        return "impl " + " + ".join(b["trait_bound"]["trait"]["path"].split("::")[-1]
                                    for b in v if "trait_bound" in b)
    if k == "qualified_path":
        return f"<{ty(v['self_type'], gen)}>::{v['name']}"
    if k == "function_pointer":
        return "fn(..)"
    return k


def names_in(x, out):
    """Every type name a JSON value mentions (resolved paths)."""
    if isinstance(x, dict):
        if "resolved_path" in x and isinstance(x["resolved_path"], dict):
            out.add(x["resolved_path"]["path"].split("::")[-1])
        for v in x.values():
            names_in(v, out)
    elif isinstance(x, list):
        for v in x:
            names_in(v, out)
    return out


class Api:
    """A crate's public API from rustdoc's JSON: path -> (item, kind)."""

    def __init__(self, path):
        self.d = load(path)
        self.idx = self.d["index"]
        self.items = {}    # path -> (item, kind)
        self.seen = set()
        root = self.idx[str(self.d["root"])]
        self.module(root, [root["name"]])

    def get(self, i):
        return self.idx.get(str(i))

    def add(self, path, it, kind):
        self.items.setdefault("::".join(path), (it, kind))

    def module(self, m, path):
        if m["id"] in self.seen:
            return
        self.seen.add(m["id"])
        for i in m["inner"]["module"]["items"]:
            it = self.get(i)
            if it is None or it["visibility"] != "public":
                continue
            self.item(it, path)

    def item(self, it, path, name=None):
        (k, v), = it["inner"].items()
        name = name or it["name"]
        if k == "use":
            target = self.get(v["id"]) if v["id"] is not None else None
            if v["is_glob"]:
                if target is not None and "module" in target["inner"] and target["crate_id"] == 0:
                    self.module(target, path)
                else:
                    self.add(path + ["*"], it, "reexport " + v["source"].split("::")[-1])
            elif target is not None and target["crate_id"] == 0:
                self.item(target, path, v["name"])
            else:
                self.add(path + [v["name"]], it, "reexport")
            return
        p = path + [name]
        if k == "module":
            self.add(p, it, "module")
            self.module(it, p)
        elif k in ("struct", "enum", "union"):
            self.add(p, it, k)
            if k == "struct":
                kind = v["kind"]
                fields = kind.get("plain", {}).get("fields", []) if isinstance(kind, dict) else []
                for f in fields:
                    fi = self.get(f)
                    if fi and fi["visibility"] == "public":
                        self.add(p + [fi["name"]], fi, "field")
            for var in v.get("variants", []):
                vi = self.get(var)
                if vi:
                    self.add(p + [vi["name"]], vi, "variant")
                    # a struct-like variant's fields, as missing_docs counts them
                    vk = vi["inner"]["variant"]["kind"]
                    for f in (vk.get("struct", {}).get("fields", []) if isinstance(vk, dict) else []):
                        fi = self.get(f)
                        if fi:
                            self.add(p + [vi["name"], fi["name"]], fi, "field")
            for imp in v.get("impls", []):
                self.impl(self.get(imp), p)
        elif k == "trait":
            self.add(p, it, "trait")
            for ti in v["items"]:
                t = self.get(ti)
                if t:
                    self.add(p + [t["name"]], t, "trait item")
            # (the implementations for types that are not the crate's: an
            # integer, a tuple)
            for imp in v["implementations"]:
                self.impl(self.get(imp), p)
        else:
            self.add(p, it, k)

    def impl(self, imp, p):
        if imp is None:
            return
        v = imp["inner"]["impl"]
        tr = v["trait"]["path"].split("::")[-1] if v["trait"] else None
        # (an auto trait counts as the compiler derives it, `Send` and `Sync`
        # only, whether the crate writes it out or not; `Drop` and the
        # compiler's `StructuralPartialEq` are no API)
        if v["blanket_impl"] is not None or (v["is_synthetic"] and tr not in ("Send", "Sync")) or \
                tr in ("Drop", "StructuralPartialEq") or v.get("is_negative"):
            return
        if v["trait"] is None:
            for i in v["items"]:
                it = self.get(i)
                if it and it["visibility"] == "public":
                    self.add(p + [it["name"]], it, "method")
        else:
            args = (v["trait"].get("args") or {}).get("angle_bracketed", {}).get("args", [])
            targs = [ty(x["type"], "_") for x in args if "type" in x]
            neg = "!" if v.get("is_negative") else ""
            key = f"impl {neg}{tr}{'<' + ', '.join(targs) + '>' if targs else ''} for {ty(v['for'], '_')}"
            self.items.setdefault(key, (imp, "impl"))


DOC_KINDS = {"module", "struct", "enum", "union", "field", "variant", "trait", "trait item", "method",
             "function", "constant", "static", "type_alias", "macro"}


def documented(it):
    return bool((it.get("docs") or "").strip())


def api_text(api):
    """ A crate's public API as text, one item a line, sorted: its
    kind, its path and, for a function, its signature; for a constant, a
    field or a static, its type."""
    out = []
    for path, (it, kind) in api.items.items():
        line = f"{kind} {path}"
        inner = it.get("inner", {})
        if "function" in inner:
            f = inner["function"]
            gen = [g["name"] for g in f.get("generics", {}).get("params", []) if "type" in g.get("kind", {})]
            sig = f["sig"]
            ps = ", ".join(f"{n}: {ty(t)}" for n, t in sig["inputs"])
            line += (f"<{', '.join(gen)}>" if gen else "") + f"({ps})" + (f" -> {ty(sig['output'])}" if sig["output"] else "")
            if f.get("header", {}).get("is_unsafe"):
                line = "unsafe " + line
        elif "constant" in inner:
            line += ": " + ty(inner["constant"]["type"])
        elif "assoc_const" in inner:
            line += ": " + ty(inner["assoc_const"]["type"])
        elif "struct_field" in inner:
            line += ": " + ty(inner["struct_field"])
        elif "static" in inner:
            line += ": " + ty(inner["static"]["type"])
        elif "type_alias" in inner:
            line += " = " + ty(inner["type_alias"]["type"])
        out.append(line)
    return sorted(set(out))


def internal(it):
    """The engine's or runtime's types an item's signature names."""
    (k, v), = it["inner"].items()
    if k in ("module", "use"):
        return set()
    ns = names_in(v, set())
    # (Level 1's own views are `R_view`, `R_view_mut`: the
    # engine's names are the runtime's types)
    return {n for n in ns if n in INTERNAL}


def header_blocks(h):
    """sqlite3.h's CAPI3REF blocks: (comment text, functions declared under it)."""
    text = open(h).read()
    parts = re.split(r"\n/\*\n\*\* CAPI3REF:", text)
    out = []
    for part in parts[1:]:
        end = part.find("*/")
        comment, decls = part[:end], part[end:]
        fns = re.findall(r"^SQLITE_API\s[^;(]*?\b(sqlite3\w*)\s*\(", decls, re.M)
        out.append((comment, fns))
    return out


def main():
    (out, sqlite_h, api_json, ox_json, oxr_json, oxr_toml, rsq_json, rsq_toml, reasons_path) = sys.argv[1:10]
    os.makedirs(out, exist_ok=True)
    entries = []   # (crate, category, key)
    na = {}        # (crate, category, key) -> reason given by the facts

    # ---- ox-sqlite
    ox = Api(ox_json)
    codes_doc = set()
    for comment, fns in header_blocks(sqlite_h):
        if re.search(r"SQLITE_OK\b|result code|error code", comment):
            codes_doc |= set(fns)
    root = ox.d["index"][str(ox.d["root"])]["name"]
    for path, (it, kind) in sorted(ox.items.items()):
        short = path.split("::", 1)[1] if "::" in path else path
        if kind in DOC_KINDS and not documented(it):
            entries.append(("ox-sqlite", "docs", short))
        if kind == "method" and re.match(r"^\s*sqlite3\.c:\d+", it.get("docs") or ""):
            entries.append(("ox-sqlite", "docs-source", short))
        bad = internal(it)
        if bad:
            entries.append(("ox-sqlite", "internal", f"{short} ({', '.join(sorted(bad))})"))
        if kind == "method" and it["name"].startswith("sqlite3"):
            sig = it["inner"]["function"]["sig"]
            if sig["output"] == {"primitive": "i32"} and it["name"] in codes_doc:
                entries.append(("ox-sqlite", "code", it["name"]))
            for pname, pt in sig["inputs"]:
                t = ty(pt)
                if t.startswith("Option<Handle<"):
                    entries.append(("ox-sqlite", "option", f"{it['name']}.{pname}"))
                # a parameter of a group of the header's constants
                # still an integer; text still only C's
                if t in ("i32", "u32", "u8") and pname in CONST_PARAMS:
                    entries.append(("ox-sqlite", "consts", f"{it['name']}.{pname}"))
                if t in ("&CStr", "Option<&CStr>"):
                    entries.append(("ox-sqlite", "text", f"{it['name']}.{pname}"))
    # (Level 1 at the root: `use ox_sqlite::*`; the engine's types
    # anywhere are `internal`'s)
    if f"{root}::capi" in ox.items:
        entries.append(("ox-sqlite", "root", "capi (Level 1 is a module, not the root)"))
    if f"{root}::Library" not in ox.items:
        entries.append(("ox-sqlite", "root", "Library (not at the root)"))
    # an out-parameter still a parameter of Level 1's function
    # (a table's function called through Level 1 has its parameters by
    # position: p0, p1, ...; the closures a table holds, which the library
    # calls, write theirs as C's do: not counted)
    methods = {it["name"]: it for (it, kind) in ox.items.values() if kind == "method"}
    for p in json.load(open(api_json))["pointers"]:
        k = (p.get("kind") or {}).get("value")
        if k not in ("handle_out", "out", "string_out") or p["param"] < 0 or "." in p["function"]:
            continue
        name = p["name"]
        if "." in name:    # a table's function: TABLE.xF.N
            field, n = name.split(".", 1)
            fn, pname = f"{p['function']}_{field}", f"p{n}"
        else:
            fn, pname = p["function"], name
        m = methods.get(fn)
        if m and any(pn == pname for pn, _ in m["inner"]["function"]["sig"]["inputs"]):
            entries.append(("ox-sqlite", "out", f"{p['function']}.{name}"))

    # ---- ox-rusqlite against rusqlite
    oxr, rsq = Api(oxr_json), Api(rsq_json)
    norm = lambda api: {re.sub(r"^\w+::", "", k): v for k, v in api.items.items()}
    ours, theirs = norm(oxr), norm(rsq)

    def under_reexport(path, api):
        # (an item re-exported from another crate shows no members: what is
        # under it on the other side is not compared; rusqlite's `ffi` and
        # `ErrorCode` are libsqlite3-sys's)
        segs = path.split("::")
        return any(api.get("::".join(segs[:n]), (None, ""))[1].startswith("reexport") or
                   "::".join(segs[:n] + ["*"]) in api for n in range(1, len(segs) + 1))
    for path, (it, kind) in sorted(ours.items()):
        if kind in DOC_KINDS and not documented(it):
            entries.append(("ox-rusqlite", "docs", path))
        bad = internal(it)
        if bad:
            entries.append(("ox-rusqlite", "internal", f"{path} ({', '.join(sorted(bad))})"))
        # (a trait implementation rusqlite lacks harms no one: not counted)
        if kind != "impl" and path not in theirs and not under_reexport(path, theirs):
            entries.append(("ox-rusqlite", "extra", path))
    for path, (it, kind) in sorted(theirs.items()):
        if path not in ours and not under_reexport(path, ours):
            key = ("ox-rusqlite", "missing", path)
            entries.append(key)
            h = it["inner"].get("function", {}).get("header", {})
            if h.get("is_unsafe"):
                na[key] = "`unsafe` in rusqlite"
    import tomllib
    rf = set(tomllib.load(open(rsq_toml, "rb")).get("features", {}))
    of = set(tomllib.load(open(oxr_toml, "rb")).get("features", {}))
    of |= {k for k, v in tomllib.load(open(oxr_toml, "rb")).get("dependencies", {}).items()
           if isinstance(v, dict) and v.get("optional")}
    skip = set(os.environ.get("UX_RUSQLITE_NA_FEATURES", "").split())
    for f in sorted(rf - of - skip - {"default"}):
        entries.append(("ox-rusqlite", "feature", f))

    # ---- exceptions with their reasons
    reasons = {}
    for n, line in enumerate(open(reasons_path), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.rstrip("\n").split("\t")
        if len(parts) != 4 or not parts[3].strip():
            sys.exit(f"api_ux.py: {reasons_path}:{n}: not CRATE<tab>CATEGORY<tab>KEY<tab>REASON")
        reasons[tuple(parts[:3])] = parts[3].strip()
    keys = set(entries)
    stale = sorted(k for k in reasons if k not in keys)
    lock = []
    for k in sorted(keys):
        why = reasons.get(k) or na.get(k)
        lock.append("\t".join(k) + "\t" + (f"n/a: {why}" if why else "todo"))
    lock += [f"# reason without an entry: {chr(9).join(k)}" for k in stale]
    open(os.path.join(out, "lock.txt"), "w").write("\n".join(lock) + "\n")
    for name, api in (("ox-sqlite", ox), ("ox-rusqlite", oxr)):
        open(os.path.join(out, f"api-{name}.txt"), "w").write(
            f"# The public API of {name} (libs/sqlite/suites/api_ux.sh --write): a change here is a change of the API.\n" +
            "\n".join(api_text(api)) + "\n")

    # ---- the report
    cats = [("ox-sqlite", c) for c in ("docs", "docs-source", "internal", "root", "code", "out", "option", "consts", "text")] + \
           [("ox-rusqlite", c) for c in ("docs", "internal", "missing", "extra", "feature")]
    status = {k: ("n/a" if (reasons.get(k) or na.get(k)) else "todo") for k in keys}
    r = ["## Summary", "",
         "| Crate | Category | To do | Not applicable |", "| --- | --- | ---: | ---: |"]
    for c in cats:
        ks = [k for k in keys if k[:2] == c]
        r.append(f"| {c[0]} | {c[1]} | {sum(status[k] == 'todo' for k in ks)} | "
                 f"{sum(status[k] == 'n/a' for k in ks)} |")
    total = sum(s == "todo" for s in status.values())
    r += ["", f"**To do: {total}.** The entries, by crate and category (n/a: with the reason):", ""]
    for c in cats:
        ks = sorted(k for k in keys if k[:2] == c)
        if not ks:
            continue
        r.append(f"### {c[0]}: {c[1]} ({len(ks)})")
        r.append("")
        todo = [f"`{k[2]}`" for k in ks if status[k] == "todo"]
        if todo:
            r.append(", ".join(todo) + ".")
            r.append("")
        for k in ks:
            if status[k] == "n/a":
                r.append(f"- `{k[2]}`: {reasons.get(k) or na.get(k)}")
        if any(status[k] == "n/a" for k in ks):
            r.append("")
    if stale:
        r += ["### Reasons without an entry", ""] + [f"- `{chr(9).join(k)}`" for k in stale] + [""]
    open(os.path.join(out, "report.md"), "w").write("\n".join(r))
    print(f"to do {total}; " + ", ".join(f"{c[0]} {c[1]} {sum(1 for k in keys if k[:2] == c and status[k] == 'todo')}"
                                         for c in cats))
    if stale:
        sys.exit(f"api_ux.py: {len(stale)} reasons without an entry (see the lock's # lines)")


if __name__ == "__main__":
    main()
