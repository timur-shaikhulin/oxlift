#!/usr/bin/env python3
"""A C header's API documentation as Markdown: each
CAPI3REF block of sqlite3.h (sqlite3session.h and fts5.h are in it) is
its title, its text with SQLite's markup converted (`^` markers dropped,
`[name]` links to the items they name, HTML to Markdown) and, for a
function, its C prototype. A function or constant gets the block that
declares it; a constant its block's title and first paragraph."""
import html, re

def blocks(text):
    """(title, body lines, declarations) of each CAPI3REF block."""
    out = []
    for part in re.split(r"\n/\*\n\*\* CAPI3REF:", text)[1:]:
        end = part.find("*/")
        comment, decls = part[:end], part[end + 2:]
        nxt = decls.find("\n/*")
        decls = decls if nxt < 0 else decls[:nxt]
        lines = [re.sub(r"^\*\*( |$)", "", l) for l in comment.split("\n")]
        title = lines[0].strip()
        body = [l for l in lines[1:] if not re.match(r"^(KEYWORDS|CONSTRUCTOR|DESTRUCTOR|METHOD|EXPERIMENTAL|DEPRECATED)\b", l)]
        out.append((title, body, decls))
    return out


def inline(s, fns, consts):
    """One paragraph's markup: links, emphasis, entities, `^` markers."""
    s = s.replace("^(", "").replace(")^", "").replace("^", "")
    s = re.sub(r"\[\[[^\[\]]*\]\]\s*", "", s)          # an anchor: [[name]]
    def link(m):
        target, _, label = m.group(1).partition("|")
        t = target.strip().rstrip("()")
        shown = (label or target).strip()
        if t in fns:
            return f"[`{shown}`](crate::Library::{t})"
        if t in consts:
            return f"[`{shown}`](crate::{t})"
        return shown
    s = re.sub(r"\[([^\[\]]+)\]", link, s)
    s = re.sub(r"</?(b|strong)>", "**", s)
    s = re.sub(r"</?(i|em)>", "*", s)
    s = re.sub(r"<tt>(.*?)</tt>", r"`\1`", s)
    s = re.sub(r"<a [^>]*>(.*?)</a>", r"\1", s)
    s = re.sub(r"</?[a-zA-Z][^>]*>", "", s)          # any other tag
    s = s.replace("&#91;", "\\[").replace("&#93;", "\\]")   # (brackets as text)
    return html.unescape(s).replace("<", "&lt;").replace(">", "&gt;")


def markdown(title, body, fns, consts):
    """A block's text as Markdown lines."""
    out, para, code = ([title.rstrip(".") + ".", ""] if title else []), [], None
    def flush():
        if para:
            out.extend([inline(" ".join(para), fns, consts), ""])
            para.clear()
    for raw in body:
        l = raw.rstrip()
        if code is not None:
            if re.search(r"</pre>|</blockquote>", l):
                out.extend(["```text"] + code + ["```", ""])
                code = None
            else:
                code.append(html.unescape(re.sub(r"</?[a-zA-Z][^>]*>", "", l)))
            continue
        if re.search(r"<pre>|<blockquote>", l) and not re.search(r"</pre>|</blockquote>", l):
            flush()
            code = []
            continue
        if not l.strip():
            flush()
            continue
        m = re.match(r"^\s*(\^\(?)?\s*<(li|dt)>(.*)$", l)
        if m:
            flush()
            para.append(("- **" if m.group(2) == "dt" else "- ") + m.group(3) + ("**" if m.group(2) == "dt" else ""))
            continue
        if re.match(r"^\s*</?(ul|ol|dl|table|tr)>\s*$", l):
            flush()
            continue
        para.append(l.strip())
    flush()
    while out and not out[-1]:
        out.pop()
    return out


def docs(header_text, fns, consts=None):
    """name -> Markdown lines, for the header's functions (`fns`, with
    their prototypes) and constants; links to the functions of `fns` and
    the constants of `consts` (default: the header's #defines)."""
    if consts is None:
        consts = set(re.findall(r"^#define\s+(SQLITE_\w+)", header_text, re.M))
    out = {}
    for title, body, decls in blocks(header_text):
        md = markdown(title, body, fns, consts)
        for m in re.finditer(r"^SQLITE_API\s[^;]*?\b(sqlite3\w*)\s*\([^;]*\);", decls, re.M | re.S):
            name = m.group(1)
            proto = " ".join(m.group(0).replace("SQLITE_API ", "").split())
            if name not in out:
                out[name] = md + ["", "C:", "```c", proto, "```"]
        first = md[:md.index("", 2)] if "" in md[2:] else md
        for name in re.findall(r"^#define\s+(SQLITE_\w+)", decls, re.M):
            out.setdefault(name, first)
    # (a function no CAPI3REF block declares, such as R-Tree's: the comment
    # right before its declaration)
    for m in re.finditer(r"/\*\n((?:\*\*[^\n]*\n)+)\*/\s*\nSQLITE_API\s[^;]*?\b(sqlite3\w*)\s*\([^;]*\);", header_text):
        name = m.group(2)
        if name in out or name not in fns:
            continue
        lines = [re.sub(r"^\*\*( |$)", "", l) for l in m.group(1).rstrip("\n").split("\n")]
        md = markdown(None, lines, fns, consts)
        proto = " ".join(m.group(0)[m.group(0).index("SQLITE_API"):].replace("SQLITE_API ", "").split())
        out[name] = md + ["", "C:", "```c", proto, "```"]
    return out


if __name__ == "__main__":
    import sys
    t = open(sys.argv[1]).read()
    fns = set(re.findall(r"^SQLITE_API\s[^;(]*?\b(sqlite3\w*)\s*\(", t, re.M))
    d = docs(t, fns)
    for k in sys.argv[2:]:
        print(f"== {k}"); print("\n".join(d.get(k, ["(none)"])))
