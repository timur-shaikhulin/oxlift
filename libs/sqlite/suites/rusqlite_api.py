#!/usr/bin/env python3
"""rusqlite's own tests against Level 2 (D30, D33).

Every test of rusqlite's source is extracted: the unit tests (its `mod test`
modules), the integration tests (tests/*.rs) and the doc tests (code blocks of
its doc comments and README.md). `super::` and `crate::` are rewritten to the
public path (`rusqlite::...`) the item is reached by from outside; the module
nesting is kept, so a test's name is rusqlite's. The same test crate is built
twice: against rusqlite itself (with its bundled C build: the baseline) and
against the safe crate renamed `rusqlite`. What does not build is pruned, one
item at a time, until the rest builds (a helper's error is inherited by the
tests that need it); what builds is run. Each test is then
  pass  builds and passes against the safe crate (as against rusqlite);
  fail  builds and passes against rusqlite, not against the safe crate: the
        first compile error, or the panic, is the reason;
  n/a   not a measure of Level 2: rusqlite itself does not build it from
        outside (its internals), does not run it (ignored, or a feature not
        built) or fails it; or it uses `unsafe` (handle(), ffi, unsafe traits),
        or needs it by design (BY_DESIGN: named, D41).
A `compile_fail` doc test passes when the safe crate rejects it with an error
code rusqlite's rejection has too.

Usage: rusqlite_api.py RUSQLITE_SRC SAFE_CRATE OUT
Writes OUT/lock.txt (one line per test: NAME STATUS[: reason]) and
OUT/report.md."""
import collections, concurrent.futures, json, os, re, shutil, subprocess, sys, time

# (D41) tests that cannot be written in safe Rust: not applicable
# by name, with the reason, in the open
BY_DESIGN = {
    "row::tests::test_pointer": "needs `unsafe` by design: the library writes through a raw pointer the test passes",
    "session::test::changeset_strm": "needs `unsafe` by design: the changeset is read through `& &mut dyn Read`",
}
# rusqlite's tests that no run can pass around midnight UTC: `time('now', '-1
# minute')` and `time('now', '+1 minute')` are times of day without a day, so
# from 23:59 to 00:01 the first is the larger and nothing is BETWEEN them. One
# that fails in a run that met those two minutes is run again after them.
TIME_OF_DAY = ("types::time::test::test_time_param",)
FEATURES = ["cache", "chrono", "modern-full", "session", "preupdate_hook"]   # rusqlite's test features and its default
BASE_FEATURES = FEATURES + ["bundled"]
DEPS = '''fallible-iterator = "0.3"
fallible-streaming-iterator = "0.1"
tempfile = "3.1.0"
regex = "1.5.5"
self_cell = "1.1.0"
unicase = "2.6.0"
uuid = { version = "1.28", features = ["v4"] }
chrono = { version = "0.4.42", default-features = false, features = ["clock"] }
time = { version = "0.3.52", features = ["formatting", "macros", "parsing"] }
jiff = { version = "1.0", default-features = false, features = ["std"] }
serde_json = "1.0.45"
url = "2.1"
csv = "1.1"
smallvec = "1.6.1"
bitflags = "2.6.0"
'''

# ---------------------------------------------------------------- lexing

IDENT = re.compile(r"(?:r#)?[^\W\d]\w*")
NUM = re.compile(r"\d[\w]*(?:\.\d[\w]*)?(?:[eE][+-]?\d+)?")
RAW = re.compile(r'(?:b|c)?r(#*)"')
STR = re.compile(r'(?:b|c)?"')


class Tok:
    __slots__ = ("k", "a", "b", "t")

    def __init__(self, k, a, b, t):
        self.k, self.a, self.b, self.t = k, a, b, t   # kind (c comment, s literal, l lifetime, i ident, n number, p punct), span, text


def lex(s):
    out, i, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if c.isspace():
            i += 1
            continue
        if s.startswith("//", i):
            j = s.find("\n", i)
            j = n if j < 0 else j
        elif s.startswith("/*", i):
            d, j = 1, i + 2
            while j < n and d:
                if s.startswith("/*", j):
                    d, j = d + 1, j + 2
                elif s.startswith("*/", j):
                    d, j = d - 1, j + 2
                else:
                    j += 1
        elif (m := RAW.match(s, i)):
            j = s.index('"' + m.group(1), m.end()) + 1 + len(m.group(1))
            out.append(Tok("s", i, j, s[i:j]))
            i = j
            continue
        elif (m := STR.match(s, i)):
            j = m.end()
            while s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            j += 1
            out.append(Tok("s", i, j, s[i:j]))
            i = j
            continue
        elif c == "'" or s.startswith("b'", i):
            k = i + (1 if c == "'" else 2)
            if s[k] == "\\":
                j = s.index("'", k + 2) + 1
            elif k + 1 < n and s[k + 1] == "'":
                j = k + 2
            else:   # a lifetime
                m = IDENT.match(s, k)
                j = m.end()
                out.append(Tok("l", i, j, s[i:j]))
                i = j
                continue
            out.append(Tok("s", i, j, s[i:j]))
            i = j
            continue
        elif (m := IDENT.match(s, i)):
            j = m.end()
            out.append(Tok("i", i, j, s[i:j]))
            i = j
            continue
        elif (m := NUM.match(s, i)):
            j = m.end()
            out.append(Tok("n", i, j, s[i:j]))
            i = j
            continue
        else:
            out.append(Tok("p", i, i + 1, c))
            i += 1
            continue
        out.append(Tok("c", i, j, s[i:j]))   # a comment
        i = j
    return out


OPEN, CLOSE = "([{", ")]}"


def code(toks):
    return [t for t in toks if t.k != "c"]


def match(toks, i):
    """The index of the bracket closing toks[i]."""
    d = 0
    for j in range(i, len(toks)):
        if toks[j].k == "p":
            if toks[j].t in OPEN:
                d += 1
            elif toks[j].t in CLOSE:
                d -= 1
                if d == 0:
                    return j
    raise ValueError("unbalanced")


class Item:
    def __init__(self, **kw):
        self.__dict__.update(kw)


SEMI_KINDS = {"use", "const", "static", "type", "extern crate"}


def items(s, toks, lo, hi):
    """The items of a block (toks[lo:hi], no comments): attributes, kind, name, span."""
    res, i = [], lo
    while i < hi:
        start, attrs = i, []
        while toks[i].t == "#" and toks[i + 1].t in "[!":
            if toks[i + 1].t == "!":   # an inner attribute: an item of its own
                break
            j = match(toks, i + 1)
            attrs.append(s[toks[i].a:toks[j].b])
            i = j + 1
        if toks[i].t == "#":
            j = match(toks, i + 2)
            res.append(Item(kind="inner", name=None, attrs=[], a=toks[start].a, b=toks[j].b, ti=start, tj=j + 1, body=None))
            i = j + 1
            continue
        # the kind: the first keyword before its body
        kind, name, k = None, None, i
        while k < hi and kind is None and toks[k].t not in ("{", ";", "="):
            w = toks[k].t
            if toks[k].k != "i":
                if w == "!" and k > i and toks[k - 1].k == "i":   # a macro invocation
                    kind, name = "macro", toks[k - 1].t
                k += 1
                continue
            if w in ("fn", "mod", "struct", "enum", "trait", "union", "impl", "use", "static", "type", "macro_rules", "let"):
                kind = w
            elif w == "const" and toks[k + 1].t not in ("fn", "unsafe", "async", "extern"):
                kind = "const"
            elif w == "extern" and toks[k + 1].t == "crate":
                kind = "extern crate"
            k += 1
        k -= 1
        if kind in ("fn", "mod", "struct", "enum", "trait", "union", "static", "type", "const", "macro_rules"):
            j = k + (1 if kind != "macro_rules" else 2)
            if toks[j].t == "mut":
                j += 1
            name = toks[j].t if toks[j].k == "i" else None
        # its end
        d, j = 0, i
        body = None
        while j < hi:
            t = toks[j]
            if t.k == "p":
                if t.t == ";" and d == 0:
                    break
                if t.t in OPEN:
                    if t.t == "{" and d == 0 and body is None:
                        body = j
                    d += 1
                elif t.t in CLOSE:
                    d -= 1
                    if d == 0 and t.t == "}" and kind not in SEMI_KINDS:
                        break
            j += 1
        res.append(Item(kind=kind, name=name, attrs=attrs, a=toks[start].a, b=toks[j].b, ti=start, tj=j + 1, body=body))
        i = j + 1
    return res


def use_names(s, toks, it):
    """The names a `use` item binds."""
    names, ts = [], toks[it.ti:it.tj]
    for x, t in enumerate(ts):
        if t.k == "i" and x + 1 < len(ts) and ts[x + 1].t in ",};" and t.t not in ("self", "_"):
            names.append(t.t)
        elif t.t == "self" and x >= 3:
            names.append(ts[x - 3].t)
    return names


def use_leaves(tree):
    """`a::{b, c::{d, self}}` -> a::b, a::c::d, a::c."""
    tree = tree.strip()
    d = 0
    for k, ch in enumerate(tree):
        if ch == "{" and d == 0:
            head, inner, d = tree[:k], tree[k + 1:tree.rindex("}")], None
            break
        d += ch == "{"
    else:
        return [tree]
    parts, depth, cur = [], 0, ""
    for ch in inner:
        if ch == "," and depth == 0:
            parts.append(cur)
            cur = ""
            continue
        depth += (ch == "{") - (ch == "}")
        cur += ch
    parts.append(cur)
    out = []
    for x in parts:
        if not x.strip():
            continue
        if x.strip() == "self":
            out.append(head[:-2])
        else:
            out += use_leaves(head + x.strip())
    return out


def split_uses(text):
    """Each `use` of a module text one import per name: an import of an
    internal then takes only itself out."""
    toks = code(lex(text))
    edits = []

    def block(lo, hi):
        for it in items(text, toks, lo, hi):
            if it.kind == "mod" and it.body is not None:
                block(it.body + 1, match(toks, it.body))
            elif it.kind == "use":
                yield_use(it)

    def yield_use(it):
        t = text[it.a:it.b]
        m = re.match(r"(?s)((?:#\[.*?\]\s*)*(?:pub(?:\([^)]*\))?\s+)?)use\s+(.*);$", t)
        if not m or "{" not in m.group(2):
            return
        pre = m.group(1).replace("\n", " ")
        edits.append((it.a, it.b, " ".join(f"{pre}use {x};" for x in use_leaves(m.group(2)))))

    block(0, len(toks))
    return apply(text, edits)


def line_of(s, off):
    return s.count("\n", 0, off) + 1


# ---------------------------------------------------------------- extraction

# rusqlite's crate-private test helpers, restated over its public API (their
# bodies are rusqlite's): tests call them as methods of `Connection`
HELPERS = """
// rusqlite's crate-private test helpers over its public API (src/lib.rs)
pub trait OneColumn {
    fn one_column<T: rusqlite::types::FromSql, P: rusqlite::Params>(&self, sql: &str, params: P) -> rusqlite::Result<T>;
}
impl OneColumn for rusqlite::Connection {
    fn one_column<T: rusqlite::types::FromSql, P: rusqlite::Params>(&self, sql: &str, params: P) -> rusqlite::Result<T> {
        self.query_one(sql, params, |r| r.get(0))
    }
}
"""
HELPERS_USE = "use crate::__helpers::OneColumn as _;\n"

class Unit:
    """A generated module file: its text, its items (removable), its tests."""

    def __init__(self, path, modpath, text, kind):
        self.path, self.modpath, self.text, self.kind = path, modpath, text, kind
        self.items = []      # Item: a, b (offsets), id, test, names, line_a, line_b
        self.cfgs = []


def is_test_attr(a):
    return re.fullmatch(r"#\[\s*test\s*\]", a) is not None


def strip_test_cfg(a):
    """An attribute of a test module, cfg(test) taken out (None: drop it)."""
    if not a.startswith("#[cfg("):
        return a
    if re.fullmatch(r"#\[cfg\(\s*test\s*\)\]", a):
        return None
    return re.sub(r"\btest\b", "all()", a)


def module_files(src):
    """rusqlite's modules: (file, modpath [(name, pub)], cfgs [per level])."""
    res = []

    def walk(f, modpath, cfgs):
        res.append((f, modpath, cfgs))
        s = open(f, encoding="utf-8").read()
        toks = code(lex(s))
        base = os.path.dirname(f) if os.path.basename(f) in ("lib.rs", "mod.rs") else f[:-3]
        for it in items(s, toks, 0, len(toks)):
            if it.kind == "mod" and it.body is None:
                head = s[it.a:it.b]
                pub = re.search(r"\bpub\s+mod\b", head) is not None
                child = os.path.join(base, it.name + ".rs")
                if not os.path.exists(child):
                    child = os.path.join(base, it.name, "mod.rs")
                c = [a for a in it.attrs if a.startswith("#[cfg(")]
                walk(child, modpath + [(it.name, pub)], cfgs + [c])

    walk(os.path.join(src, "src", "lib.rs"), [], [])
    return res


def public_path(modpath):
    p = ["rusqlite"]
    for name, pub in modpath:
        if not pub:
            break
        p.append(name)
    return "::".join(p)


def rewrite(s, toks, lo, hi, parent_pub, grand_pub, test_paths, nested):
    """`super::` (in the test module itself, not a nested one) and `crate::`
    rewritten to public paths; `crate::` kept where it names a test module."""
    edits = []
    for x in range(lo, hi):
        t = toks[x]
        if t.k != "i" or x + 2 >= len(toks) or toks[x + 1].t != ":" or toks[x + 2].t != ":":
            continue
        if x > 0 and toks[x - 1].t == "$":
            continue
        if t.t == "super" and not any(a <= t.a < b for a, b in nested):
            if x + 3 < len(toks) and toks[x + 3].t == "super" and x + 5 < len(toks) and toks[x + 4].t == ":":
                edits.append((t.a, toks[x + 5].b, grand_pub + "::"))
            elif x > 2 and toks[x - 1].t == ":" and toks[x - 3].t == "super":
                continue
            else:
                edits.append((t.a, toks[x + 2].b, parent_pub + "::"))
        elif t.t == "crate" and not (x > 1 and toks[x - 1].t == ":" and toks[x - 2].t == ":"):
            segs, y = [], x + 3
            while y < len(toks) and toks[y].k == "i":
                segs.append(toks[y].t)
                if y + 2 < len(toks) and toks[y + 1].t == ":" and toks[y + 2].t == ":":
                    y += 3
                else:
                    break
            if not any(segs[:len(p)] == p for p in test_paths):
                edits.append((t.a, toks[x + 2].b, "rusqlite::"))
    return edits


def apply(s, edits):
    for a, b, new in sorted(edits, reverse=True):
        s = s[:a] + new + s[b:]
    return s


def has_unsafe(toks, it):
    return any(t.k == "i" and t.t == "unsafe" for t in toks[it.ti:it.tj])


def unit_tests(src):
    """The unit test modules: Units, with each module's cfg chain."""
    mods = module_files(src)
    found = []
    for f, modpath, cfgs in mods:
        s = open(f, encoding="utf-8").read()
        toks = code(lex(s))
        for it in items(s, toks, 0, len(toks)):
            if it.kind == "mod" and it.body is not None and any(re.search(r"\btest\b", a) for a in it.attrs if a.startswith("#[cfg(")):
                found.append((f, modpath, cfgs, s, toks, it))
    test_paths = [[n for n, _ in modpath] + [it.name] for _, modpath, _, _, _, it in found]
    units = []
    for f, modpath, cfgs, s, toks, it in found:
        lo, hi = it.body + 1, match(toks, it.body)
        parent_pub = public_path(modpath)
        grand_pub = public_path(modpath[:-1])
        body_items = items(s, toks, lo, hi)
        nested = [(x.a, x.b) for x in body_items if x.kind == "mod" and x.body is not None]
        edits = rewrite(s, toks, lo, hi, parent_pub, grand_pub, test_paths, nested)
        a, b = toks[lo - 1].b, toks[hi].a
        names = [n for n, _ in modpath] + [it.name]
        u = Unit("src/" + "/".join(names) + ".rs", names, None, "unit")
        u.origin = os.path.relpath(f, src).replace("\\", "/")
        u.cfgs = cfgs + [[y for y in (strip_test_cfg(x) for x in it.attrs) if y]]
        # the module's text, the rewrites applied, offsets moved to the file's
        text = apply(s[a:b], [(x - a, y - a, z) for x, y, z in edits])
        # `use super::*` also brings the parent's imports: restated in a
        # module of their own, glob-imported (so the test's own imports win)
        if re.search(r"^\s*use\s+super::\*;", s[a:b], re.M):
            imports = []
            for x in items(s, toks, 0, len(toks)):
                if x.kind != "use":
                    continue
                t = re.sub(r"\bpub(\([^)]*\))?\s+use\b", "use", s[x.a:x.b])
                t = re.sub(r"(?<![\w:])use\s", "pub use ", t, count=1)
                t = re.sub(r"(?<![\w:$])crate::", "rusqlite::", t)
                t = re.sub(r"(?<![\w:])self::", parent_pub + "::", t)
                t = re.sub(r"(?<![\w:])super::", grand_pub + "::", t)
                imports.append("    " + t.replace("\n", "\n    "))
            if imports:
                text += ("\n// the parent module's imports (rusqlite's " + os.path.relpath(f, src).replace("\\", "/") + ")\nmod __parent {\n"
                         + "\n".join(imports) + "\n}\nuse self::__parent::*;\n")
        text = HELPERS_USE + text
        u.text = split_uses(text)
        units.append(u)
    return units


def index_items(u, prefix=None):
    """A unit's removable items (recursively into inline modules)."""
    s = u.text
    toks = code(lex(s))
    out = []

    def go(lo, hi, path):
        for it in items(s, toks, lo, hi):
            if it.kind == "mod" and it.body is not None:
                go(it.body + 1, match(toks, it.body), path + [it.name])
                continue
            test = any(is_test_attr(a) for a in it.attrs)
            names = use_names(s, toks, it) if it.kind == "use" else ([it.name] if it.name else [])
            iid = "::".join(path + [it.name]) if test else "::".join(path) + f" {it.kind} {it.name or ''}@{line_of(s, it.a)}"
            out.append(Item(a=it.a, b=it.b, id=iid, test=test, names=names, unsafe=has_unsafe(toks, it),
                            ignore=any(re.match(r"#\[\s*ignore\b", x) for x in it.attrs),
                            line_a=line_of(s, it.a), line_b=line_of(s, it.b)))

    go(0, len(toks), list(u.modpath))
    u.items = out


DOC_LANG_RUST = {"", "rust", "no_run", "compile_fail", "should_panic", "ignore", "edition2018", "edition2021", "edition2024"}


def doc_blocks(path, text, md):
    """Code blocks of a file's doc comments (or of a Markdown file): (line, attrs, code)."""
    lines = text.split("\n")
    res, i = [], 0
    while i < len(lines):
        ln = lines[i]
        if md:
            body = ln
        else:
            m = re.match(r"\s*//[/!]\s?(.*)$", ln)
            if not m:
                i += 1
                continue
            body = m.group(1)
        f = re.match(r"\s*```(.*)$", body)
        if not f:
            i += 1
            continue
        indent = len(body) - len(body.lstrip())
        lang = f.group(1).strip()
        start, code_lines = i + 1, []
        i += 1
        while i < len(lines):
            b = lines[i] if md else re.match(r"\s*//[/!]\s?(.*)$", lines[i])
            if b is None:
                break
            b = b if md else b.group(1)
            if re.match(r"\s*```\s*$", b):
                break
            code_lines.append(b[indent:] if b[:indent].strip() == "" else b)
            i += 1
        attrs = [x.strip() for x in re.split(r"[,\s]+", lang) if x.strip()]
        if all(x in DOC_LANG_RUST or x.startswith("E0") for x in attrs):
            res.append((start, attrs, code_lines))
        i += 1
    return res


def doc_code(lines):
    """rustdoc's test program from a block: hidden lines shown, main supplied."""
    out = []
    for ln in lines:
        s = ln.lstrip()
        if s == "#" or s.startswith("# "):
            out.append(ln[:len(ln) - len(s)] + s[2:])
        elif s.startswith("##"):
            out.append(ln[:len(ln) - len(s)] + s[1:])
        else:
            out.append(ln)
    inner = [x for x in out if x.lstrip().startswith("#![")]
    rest = [x for x in out if not x.lstrip().startswith("#![")]
    body = "\n".join(rest)
    if re.search(r"\bfn\s+main\s*\(", body):
        prog = body
    elif body.rstrip().endswith("(())"):
        prog = ("fn main() { _inner().unwrap() }\n"
                "fn _inner() -> core::result::Result<(), impl core::fmt::Debug> {\n" + body + "\n}")
    else:
        prog = "fn main() {\n" + body + "\n}"
    return "\n".join(inner), prog


def doc_tests(src):
    units = []
    files = [os.path.join(src, "README.md")] + sorted(
        os.path.join(d, f) for d, _, fs in os.walk(os.path.join(src, "src")) for f in fs if f.endswith(".rs"))
    for f in files:
        rel = os.path.relpath(f, src).replace("\\", "/")
        text = open(f, encoding="utf-8").read()
        for line, attrs, lines in doc_blocks(rel, text, f.endswith(".md")):
            name = re.sub(r"\W", "_", re.sub(r"^src/", "", rel)).lower() + f"_{line}"
            inner, prog = doc_code(lines)
            if "ignore" in attrs:
                u = Unit(None, ["doc", name], None, "doc")
                u.origin, u.attrs, u.skip = f"{rel}:{line}", attrs, "ignored by rusqlite (```ignore)"
                units.append(u)
                continue
            test_attrs = "#[ignore]\n" if "no_run" in attrs else ""
            test_attrs += "#[should_panic]\n" if "should_panic" in attrs else ""
            text_u = (f"{inner}\n// rusqlite's {rel}, the block at line {line} ({', '.join(attrs) or 'rust'})\n{prog}\n"
                      f"#[test]\n{test_attrs}fn doctest() -> impl std::process::Termination {{ main() }}\n")
            u = Unit(f"src/doc/{name}.rs", ["doc", name], text_u, "doc")
            u.origin, u.attrs = f"{rel}:{line}", attrs
            units.append(u)
    return units


def integration_tests(src):
    units = []
    for f in sorted(os.listdir(os.path.join(src, "tests"))):
        if not f.endswith(".rs"):
            continue
        name = f[:-3]
        text = open(os.path.join(src, "tests", f), encoding="utf-8").read()
        manifest = open(os.path.join(src, "Cargo.toml"), encoding="utf-8").read()
        m = re.search(r'\[\[test\]\]\nname = "%s"\npath = "[^"]*"\nharness = false' % re.escape(name), manifest)
        if m:   # its own main: run as one test
            text += "\n#[test]\nfn main_without_harness() -> impl std::process::Termination { main() }\n"
        u = Unit(f"src/integration/{name}.rs", ["integration", name], split_uses(text), "integration")
        u.origin = f"tests/{f}"
        u.harnessless = bool(m)
        units.append(u)
    return units


# ---------------------------------------------------------------- the test crate

def feature_table(src):
    """rusqlite's features, as plain features of the test crate (cfg(feature) in its tests)."""
    manifest = open(os.path.join(src, "Cargo.toml"), encoding="utf-8").read()
    sec = manifest.split("[features]", 1)[1].split("\n[", 1)[0]
    feats = {}
    for m in re.finditer(r'^([\w-]+) = \[(.*?)\]', sec, re.S | re.M):
        feats[m.group(1)] = [x for x in re.findall(r'"([^"]+)"', m.group(2))]
    names = set(feats) | set(FEATURES)   # (chrono: an optional dependency, which no feature names)
    for v in list(feats.values()):
        for x in v:
            if "/" not in x and not x.startswith("dep:"):
                names.add(x)
    lines = []
    for n in sorted(names):
        deps = [x for x in feats.get(n, []) if "/" not in x and not x.startswith("dep:") and x in names]
        lines.append(f'{n} = [{", ".join(chr(34) + d + chr(34) for d in deps)}]')
    return "\n".join(lines)


def write_crate(d, units, dep, feats, lockfile):
    if os.path.exists(os.path.join(d, "src")):
        shutil.rmtree(os.path.join(d, "src"))
    os.makedirs(os.path.join(d, "src"))
    with open(os.path.join(d, "Cargo.toml"), "w", encoding="utf-8") as f:
        f.write(f'''[package]
name = "rusqlite_api"
version = "0.0.0"
edition = "2024"

[lib]
path = "src/lib.rs"
doctest = false

[dependencies]
{dep}
{DEPS}
[features]
{feats}

[profile.release]
debug = false

[workspace]
''')
    shutil.copy(lockfile, os.path.join(d, "Cargo.lock"))
    # rusqlite's data files (test.csv): its tests open them relative to the crate
    src = os.path.dirname(lockfile)
    for f in os.listdir(src):
        if os.path.isfile(os.path.join(src, f)) and f.endswith(".csv"):
            shutil.copy(os.path.join(src, f), os.path.join(d, f))
    # lib.rs: the module tree, each level's cfgs
    tree = {}
    for u in units:
        if u.path is None:
            continue
        node = tree
        for x, n in enumerate(u.modpath):
            cf = u.cfgs[x] if x < len(u.cfgs) else []
            node = node.setdefault(n, ({}, cf))[0]
        os.makedirs(os.path.dirname(os.path.join(d, u.path)), exist_ok=True)
        with open(os.path.join(d, u.path), "w", encoding="utf-8") as f:
            f.write(u.text)

    def emit(node, ind):
        out = []
        for n in sorted(node):
            kids, cf = node[n]
            out += [ind + a for a in cf]
            if kids:
                out.append(f"{ind}mod {n} {{")
                out += emit(kids, ind + "    ")
                out.append(ind + "}")
            else:
                out.append(f"{ind}mod {n};")
        return out

    with open(os.path.join(d, "src", "lib.rs"), "w", encoding="utf-8") as f:
        f.write("// rusqlite's tests (libs/sqlite/suites/rusqlite_api.py): generated\n#![allow(warnings)]\n" + "\n".join(emit(tree, "")) + "\n"
                + "mod __helpers {" + HELPERS + "}\n")


def blank(text, a, b):
    return text[:a] + re.sub(r"[^\n]", " ", text[a:b]) + text[b:]


def cargo(d, args, timeout=None):
    """cargo ARGS [-- HARNESS ARGS] on the test crate d."""
    k = args.index("--") if "--" in args else len(args)
    return subprocess.run(["cargo"] + args[:k] + os.environ.get("CARGO_OFFLINE", "--offline").split() + ["--release", "--manifest-path", os.path.join(d, "Cargo.toml"),
                                                  "--features", ",".join(FEATURES)] + args[k:],
                          capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=timeout)


def first_line(m):
    return m.strip().split("\n")[0][:240]


def prune(d, units, log, gone_names):
    """Build; take out what does not build, one item at a time, until the rest
    builds. Returns {item id: reason}; a dependency's failure raises."""
    by_path = {u.path: u for u in units if u.path}
    removed = {}      # item id -> reason; gone_names: unit path -> {name: reason}
    for rnd in range(60):
        r = cargo(d, ["test", "--no-run", "--lib", "--message-format=json"])
        errs = collections.OrderedDict()
        other = []
        for ln in r.stdout.splitlines():
            try:
                m = json.loads(ln)
            except ValueError:
                continue
            if m.get("reason") != "compiler-message":
                continue
            msg = m["message"]
            if msg["level"] != "error" or msg["message"].startswith("aborting due to"):
                continue
            if not m["package_id"].split("#")[0].endswith("rusqlite_api") and "rusqlite_api" not in m.get("target", {}).get("name", ""):
                other.append(msg.get("rendered") or msg["message"])
                continue
            # its place in a generated file: the primary span, through macro expansions
            place = None
            for sp in sorted(msg["spans"], key=lambda x: not x["is_primary"]):
                while sp is not None and sp["file_name"].replace("\\", "/") not in by_path:
                    sp = (sp.get("expansion") or {}).get("span")
                if sp is not None:
                    place = (sp["file_name"].replace("\\", "/"), sp["line_start"], sp["column_start"])
                    break
            code_ = (msg.get("code") or {}).get("code") or ""
            text = f"{code_} {first_line(msg['message'])}".strip()
            errs.setdefault(place, []).append((text, code_, msg["message"]))
        log.write(f"== round {rnd}: rc {r.returncode}, {sum(map(len, errs.values()))} errors\n")
        if r.returncode == 0:
            return removed
        if not errs and not other:   # (cargo's own failure: no compiler message)
            raise RuntimeError("cargo fails:\n" + r.stderr[-3000:])
        if other or None in errs:
            raise RuntimeError("does not build outside the tests:\n" + "\n".join(other[:5] + [e[0] for e in errs.get(None, [])[:5]]) + "\n" + r.stderr[-3000:])
        changed, per_item = set(), collections.OrderedDict()
        for (path, line, col), es in errs.items():
            u = by_path[path]
            starts = [0] + [k + 1 for k, ch in enumerate(u.text) if ch == "\n"]
            off = starts[line - 1] + col - 1
            it = next((x for x in u.items if x.a <= off < x.b), None) or \
                next((x for x in u.items if x.line_a <= line <= x.line_b), None)
            if it is None:
                raise RuntimeError(f"an error outside the items: {path}:{line}:{col}: {es[0][0]}")
            per_item.setdefault((u, it), []).extend(es)
        for (u, it), es in per_item.items():
            path = u.path
            text, code_, full = es[0]
            gone = gone_names.setdefault(path, {})
            via = [n for n in re.findall(r"`([^`]+)`", full) if n in gone]
            reason = f"needs `{via[0]}`: {gone[via[0]]}" if via and not gone[via[0]].startswith("needs") else (gone[via[0]] if via else text)
            removed[it.id] = (reason, sorted({e[1] for e in es if e[1]}))
            for n in it.names:
                gone.setdefault(n, reason)
            u.text = blank(u.text, it.a, it.b)
            u.items.remove(it)
            changed.add(u)
            log.write(f"   {it.id}: {reason}\n")
        for u in changed:
            with open(os.path.join(d, u.path), "w", encoding="utf-8") as f:
                f.write(u.text)
    raise RuntimeError("does not converge")


RESULT = re.compile(r"^test (\S+) \.\.\. (ok|FAILED|ignored)")


def midnight_met(began, ended):
    """Whether a time from `began` to `ended` (Unix) is in 23:59 to 00:01 UTC."""
    since = (began + 60) % 86400     # since the last 23:59
    return since < 120 or since + (ended - began) >= 86400


def run(d, log):
    """Run the tests that built: {name: (status, message)}; a crash reruns the
    rest one at a time."""
    began = time.time()
    res, msgs = {}, {}

    def parse(out):
        cur = None
        for ln in out.splitlines():
            m = RESULT.match(ln)
            if m:
                res[m.group(1)] = m.group(2)
            m = re.match(r"^---- (\S+) stdout ----$", ln)
            if m:
                cur = m.group(1)
                continue
            if cur and ln.startswith("thread '") and "panicked at" in ln:
                continue
            if cur and ln.strip() and cur not in msgs:
                msgs[cur] = ln.strip()[:240]
            if ln.startswith("failures:"):
                cur = None

    try:
        r = cargo(d, ["test", "--lib", "--no-fail-fast", "--", "--color=never"], timeout=1800)
        out = r.stdout + r.stderr
        crashed = "test result:" not in out
    except subprocess.TimeoutExpired as e:
        out, crashed = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or ""), True
    log.write(out)
    parse(out)
    if crashed:
        r = cargo(d, ["test", "--lib", "--", "--list"])
        names = [ln[:-6] for ln in r.stdout.splitlines() if ln.endswith(": test")]
        rest = [n for n in names if n not in res]

        def one(n):
            try:
                r = cargo(d, ["test", "--lib", "--", "--exact", n, "--color=never"], timeout=120)
                return n, r.stdout + r.stderr, r.returncode
            except subprocess.TimeoutExpired:
                return n, "", "timeout"
        with concurrent.futures.ThreadPoolExecutor(8) as ex:
            for n, o, rc in ex.map(one, rest):
                log.write(o)
                parse(o)
                if n not in res:
                    res[n] = "FAILED"
                    msgs[n] = "timed out" if rc == "timeout" else f"crashed (exit {rc})"
    again = [n for n in TIME_OF_DAY if res.get(n) == "FAILED"]
    if again and midnight_met(began, time.time()):
        while midnight_met(time.time(), time.time()):
            time.sleep(1)
        for n in again:
            log.write(f"== {n} again, after midnight\n")
            del res[n]
            msgs.pop(n, None)
            r = cargo(d, ["test", "--lib", "--", "--exact", n, "--color=never"], timeout=120)
            log.write(r.stdout + r.stderr)
            parse(r.stdout + r.stderr)
            res.setdefault(n, "FAILED")
    return {n: (s, msgs.get(n, "")) for n, s in res.items()}


def package_name(crate):
    """The safe crate's package name, from its manifest."""
    m = re.search(r'^name = "([^"]+)"', open(os.path.join(crate, "Cargo.toml"), encoding="utf-8").read(), re.M)
    return m.group(1)


def our_features(crate, src):
    """The safe crate's features (D34: rusqlite's names) that rusqlite's
    build here has on (FEATURES, their closure)."""
    manifest = open(os.path.join(src, "Cargo.toml"), encoding="utf-8").read()
    sec = manifest.split("[features]", 1)[1].split("\n[", 1)[0]
    feats = {m.group(1): re.findall(r'"([^"]+)"', m.group(2)) for m in re.finditer(r'^([\w-]+) = \[(.*?)\]', sec, re.S | re.M)}
    on, work = set(), list(FEATURES)
    while work:
        f = work.pop()
        if f in on:
            continue
        on.add(f)
        work += [x for x in feats.get(f, []) if "/" not in x and not x.startswith("dep:")]
    ours = open(os.path.join(crate, "Cargo.toml"), encoding="utf-8").read()
    # (an optional dependency is a feature of its own unless a `dep:` names it)
    have = {d for d in re.findall(r'^([\w-]+) = \{[^}]*optional = true', ours, re.M) if f'"dep:{d}"' not in ours}
    if "[features]" in ours:
        have |= set(re.findall(r'^([\w-]+) = \[', ours.split("[features]", 1)[1], re.M))
    return sorted(have & on)


# ---------------------------------------------------------------- the verdicts

def main():
    src, crate, out = sys.argv[1:4]
    src, crate, out = os.path.abspath(src), os.path.abspath(crate), os.path.abspath(out)
    os.makedirs(out, exist_ok=True)
    units = unit_tests(src) + integration_tests(src) + doc_tests(src)
    gone = {}    # unit path -> {name: why} of what is taken out before building
    tests = {}   # name -> dict(origin, kind, ...)
    pre = {}     # name -> n/a reason decided before building
    for u in units:
        if u.path is None:
            tests["::".join(u.modpath + ["doctest"])] = dict(origin=u.origin, kind="doc", attrs=u.attrs)
            pre["::".join(u.modpath + ["doctest"])] = u.skip
            continue
        if u.kind != "doc":
            index_items(u)
        else:   # one item: the whole program
            toks = code(lex(u.text))
            u.items = [Item(a=0, b=len(u.text), id="::".join(u.modpath + ["doctest"]), test=True, names=[],
                            unsafe=any(t.t == "unsafe" for t in toks), ignore=False, line_a=1, line_b=u.text.count("\n") + 1)]
        for it in list(u.items):
            if it.test:
                tests[it.id] = dict(origin=u.origin, kind=u.kind, attrs=getattr(u, "attrs", []))
            if it.unsafe:   # not a measure: blanked in both builds
                if it.test:
                    pre[it.id] = "uses unsafe"
                for n in it.names:
                    gone.setdefault(u.path, {})[n] = "uses unsafe"
                u.text = blank(u.text, it.a, it.b)
                u.items.remove(it)
    if os.environ.get("RAPI_LIST"):
        for name, t in sorted(tests.items()):
            print(name, t["origin"], ",".join(t["attrs"]), pre.get(name, ""))
        return
    lockfile = os.path.join(src, "Cargo.lock")
    feats = feature_table(src)
    import copy
    src_toml = src.replace("\\", "/")
    crate_toml = crate.replace("\\", "/")
    builds = {
        "rusqlite": f'rusqlite = {{ path = "{src_toml}", default-features = false, features = [{", ".join(chr(34) + x + chr(34) for x in BASE_FEATURES)}] }}',
        "ours": f'rusqlite = {{ package = "{package_name(crate)}", path = "{crate_toml}", features = [{", ".join(chr(34) + x + chr(34) for x in our_features(crate, src))}] }}',
    }

    def build(name):
        us = copy.deepcopy(units)
        d = os.path.join(out, name)
        write_crate(d, us, builds[name], feats, lockfile)
        with open(os.path.join(out, name + ".log"), "w", encoding="utf-8") as log:
            removed = prune(d, us, log, copy.deepcopy(gone))
            ran = run(d, log)
        return removed, ran

    with concurrent.futures.ThreadPoolExecutor(2) as ex:
        fb, fo = ex.submit(build, "rusqlite"), ex.submit(build, "ours")
        (b_removed, b_ran), (o_removed, o_ran) = fb.result(), fo.result()

    verdict = {}
    for name, t in sorted(tests.items()):
        cf = "compile_fail" in t["attrs"]
        no_run = "no_run" in t["attrs"]
        if name in pre:
            verdict[name] = ("n/a", pre[name])
            continue
        if name in BY_DESIGN:
            verdict[name] = ("n/a", BY_DESIGN[name])
            continue
        if cf:
            if name not in b_removed:
                verdict[name] = ("n/a", "rusqlite builds it")
            elif name in o_removed:
                bc, oc = set(b_removed[name][1]), set(o_removed[name][1])
                verdict[name] = ("pass", "") if bc & oc else ("fail", f"rejected for another reason: {o_removed[name][0]}")
            elif name in o_ran:
                verdict[name] = ("fail", f"builds; rusqlite rejects it: {b_removed[name][0]}")
            else:
                verdict[name] = ("n/a", "not built with the features")
            continue
        if name in b_removed and "uses unsafe" in b_removed[name][0]:
            verdict[name] = ("n/a", "uses unsafe (" + re.sub(r": uses unsafe$", "", b_removed[name][0]) + ")")
            continue
        if name in b_removed:
            verdict[name] = ("n/a", f"rusqlite does not build it from outside: {b_removed[name][0]}")
            continue
        if name not in b_ran:
            verdict[name] = ("n/a", "not built with the features")
            continue
        bs, bm = b_ran[name]
        if bs == "ignored" and not no_run:
            verdict[name] = ("n/a", "ignored by rusqlite")
            continue
        if bs == "FAILED":
            verdict[name] = ("n/a", f"fails on rusqlite: {bm}")
            continue
        if name in o_removed:
            verdict[name] = ("fail", o_removed[name][0])
        elif name not in o_ran:
            verdict[name] = ("fail", "not built")
        elif o_ran[name][0] == "FAILED":
            verdict[name] = ("fail", f"fails: {o_ran[name][1]}")
        else:
            verdict[name] = ("pass", "")
    with open(os.path.join(out, "lock.txt"), "w", encoding="utf-8") as f:
        for name, (st, why) in sorted(verdict.items()):
            f.write(f"{name} {st}" + (f": {why}" if why else "") + "\n")
    report(verdict, tests, os.path.join(out, "report.md"))


def missing_item(why):
    """What a failure needs: the item named by its error."""
    m = re.search(r"no (?:method|function|associated item|variant or associated item) named `([^`]+)` found for (?:\w+ )*`?&?(?:mut )?([\w:]+)", why)
    if m:
        return f"{m.group(2).split('::')[-1]}::{m.group(1)}"
    m = re.search(r"the method `([^`]+)` exists for struct `([\w:]+)", why)
    if m:
        return f"{m.group(2).split('::')[-1]}::{m.group(1)}"
    m = re.search(r"cannot find `([^`]+)` in `([^`]+)`", why)
    if m:
        return f"{m.group(2)}::{m.group(1)}"
    m = re.search(r"(?:unresolved import|cannot find \w+(?: or \w+)?|failed to resolve: [^`]*|could not find) `([^`]+)`", why)
    if m:
        return m.group(1)
    m = re.search(r"the trait bound `([^`]+)` is not satisfied", why)
    if m:
        return re.sub(r"\b(sqlite3|rusqlite)::(types::)?", "", m.group(1))
    if why.startswith("fails:"):
        return "fails when run"
    return why[:80]


def report(verdict, tests, path):
    count = collections.Counter(st for st, _ in verdict.values())
    total = len(verdict)
    lines = ["## Summary", "",
             f"rusqlite's {total} tests ({sum(1 for t in tests.values() if t['kind'] == 'unit')} unit, "
             f"{sum(1 for t in tests.values() if t['kind'] == 'integration')} integration, "
             f"{sum(1 for t in tests.values() if t['kind'] == 'doc')} doc) against Level 2:", "",
             "| pass | fail | n/a |", "| --- | --- | --- |",
             f"| {count['pass']} | {count['fail']} | {count['n/a']} |", "",
             f"**The measure:** {count['pass']} of the {count['pass'] + count['fail']} applicable tests pass.", "",
             "## By file", "", "| rusqlite's file | pass | fail | n/a |", "| --- | --- | --- | --- |"]
    by = collections.defaultdict(collections.Counter)
    for name, (st, _) in verdict.items():
        by[tests[name]["origin"].split(":")[0]][st] += 1
    for f in sorted(by):
        c = by[f]
        lines.append(f"| {f} | {c['pass']} | {c['fail']} | {c['n/a']} |")
    lines += ["", "## What the failures need", "",
              "Each failing test's first error, by the item it names (the to-do list of Level 2).", "",
              "| needs | tests |", "| --- | --- |"]
    need = collections.Counter(missing_item(why) for st, why in verdict.values() if st == "fail")
    for k, n in sorted(need.items(), key=lambda x: (-x[1], x[0])):
        lines.append(f"| `{k}` | {n} |" if not k.startswith("fails") else f"| {k} | {n} |")
    lines += ["", "## Not applicable, by reason", "", "| reason | tests |", "| --- | --- |"]
    na = collections.Counter(re.sub(r"[:(].*", "", why).strip() for st, why in verdict.values() if st == "n/a")
    for k, n in sorted(na.items(), key=lambda x: (-x[1], x[0])):
        lines.append(f"| {k} | {n} |")
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
