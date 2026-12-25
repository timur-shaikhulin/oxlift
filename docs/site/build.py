#!/usr/bin/env python3
"""Builds the site into dist/ from page.html and ox-sqlite's status report.

    python3 build.py [status.json]      (default: data/status.json)

Set ON_CRATES_IO to True in the change that follows the first release.
"""
import html, json, re, shutil, sys
from datetime import date
from pathlib import Path

ON_CRATES_IO = False
ROOT = Path(__file__).resolve().parent
GIT = "https://github.com/timur-shaikhulin/ox-sqlite"


def words(ratio):
    return f"{round(ratio, 1):.1f}×"


TOKEN = re.compile(r"""(?P<m>//[^\n]*)|(?P<v>b?"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'|\b\d[\w.]*\b)|(?P<w>[A-Za-z_]\w*)""")
WORDS = {
    "c": "static void int char const unsigned size_t struct if else while for return break",
    "rust": "pub fn let mut if else while loop return break continue use match mod const as",
}


def paint(code, lang):
    """Escaped code with its keywords, literals and comments marked; the rest stays plain."""
    words, out, at = set(WORDS[lang].split()), [], 0
    for m in TOKEN.finditer(code):
        kind = "k" if m["w"] in words else None if m["w"] else m.lastgroup
        if kind:
            out += [html.escape(code[at:m.start()], quote=False), f'<span class="{kind}">{html.escape(m[0], quote=False)}</span>']
            at = m.end()
    return "".join(out) + html.escape(code[at:], quote=False)


def span(ranges):
    return {n for r in ranges.split(",") for a, _, b in [r.partition("-")] for n in range(int(a), int(b or a) + 1)}


def pane(cls, label, lang, lines, groups):
    """Code as one block a line, each marked with the number of its pair."""
    rows = []
    for n, line in enumerate(lines, 1):
        text = line.lstrip(" ")
        g = next((i for i, lines_ in enumerate(groups, 1) if n in lines_), 0)
        rows.append(f'<span{f" data-g={g}" if g else ""} style="--i:{len(line) - len(text)}">{paint(text, lang)}\n</span>')
    return f'<div class="pane {cls}"><h3>{label}</h3><pre>{"".join(rows)}</pre></div>'


def samples(items):
    tabs, panels = [], []
    for n, s in enumerate(items):
        for part, code in ((0, s["c"]), (1, s["rust_code"])):
            if max(max(span(p[part])) for p in s["pairs"]) > len(code):
                sys.exit(f"not built: {s['fn']}: a pair names a line that is not there")
        on = n == 0
        tabs.append(f'<button type="button" role="tab" id="t{n}" aria-controls="p{n}" aria-selected="{str(on).lower()}"'
                    f'{"" if on else " tabindex=-1"}>{html.escape(s["tab"])}</button>')
        out = f'<code class="msg">{html.escape(s["output"])}</code>' if "output" in s else ""
        panels.append(f'<div role="tabpanel" id="p{n}" aria-labelledby="t{n}"{"" if on else " hidden"}><div class="duo">'
                      + pane("pc", "C", "c", s["c"], [span(c) for c, _ in s["pairs"]])
                      + pane("pr", "Rust", "rust", s["rust_code"], [span(r) for _, r in s["pairs"]])
                      + f'</div><p class="says">{html.escape(s["note"])}{out}</p></div>')
    return "\n".join(tabs), "\n".join(panels)


def build(status):
    bad = [n for n, g in status["gates"].items() if g["verdict"] != "pass"]
    if bad:
        sys.exit(f"not built: these checks of ox-sqlite do not pass: {', '.join(bad)}")
    m = re.search(r"\((\d+) pass, (\d+) fail, (\d+) n/a\)", status["gates"]["rusqlite_api"]["result"])
    if not m or m[2] != "0":
        sys.exit("not built: cannot read rusqlite's test counts, or some fail")

    names = {"speedtest1": "speedtest1, SQLite’s own benchmark",
             "an application": "An application: insert, index, look up, aggregate, JSON, update, full-text search"}
    rows, longest = [], max(s["rust_seconds"] for s in status["speed"])  # one scale for both
    for s in status["speed"]:
        name = next((v for k, v in names.items() if s["suite"].startswith(k)), s["suite"])
        bar = lambda cls, label, sec, extra="": (
            f'<div class="bar{cls}"><span>{label}</span>'
            f'<i style="width:{100 * sec / longest:.1f}%"></i><b>{sec:.2f} s{extra}</b></div>')
        rows.append(f'<div class="run"><p>{html.escape(name)}</p>' + bar("", "C", s["c_seconds"])
                    + bar(" x", "ox-sqlite", s["rust_seconds"], f', {s["ratio"]}×') + "</div>")

    ratios = sorted({words(s["ratio"]) for s in status["speed"]})
    plats = [re.sub(r", (\w+)$", r" (\1)", p["name"]) for p in status["platforms"]]
    major = ".".join(status["crates"]["version"].split(".")[:2])
    d = date.fromisoformat(status["measured"]["date"])
    src = f'version = "{major}"' if ON_CRATES_IO else f'git = "{GIT}"'
    tabs, panels = samples(json.loads((ROOT / "data/samples.json").read_text()))
    values = {
        "sample_tabs": tabs, "sample_panels": panels,
        "sqlite": html.escape(status["source"]["version"]),
        "dep": html.escape(f'rusqlite = {{ package = "ox-rusqlite", {src} }}', quote=False),
        "release_note": "The API may still change before 1.0." if ON_CRATES_IO
        else "Not on crates.io yet, so this line takes it from GitHub. The API may still change.",
        "rq_pass": m[1], "rq_na": m[3],
        "ratio_words": ratios[0] if len(ratios) == 1 else f"{ratios[0][:-1]} to {ratios[-1]}",
        "speed_rows": "\n".join(rows),
        "date": f"{d.day} {d:%B %Y}",
        "machine": html.escape(status["measured"]["machine"].split(", Linux")[0].replace("(R)", "")),
        "platforms": html.escape(", ".join(plats[:-1]) + " and " + plats[-1]),
    }
    page = (ROOT / "page.html").read_text()
    page = page.replace("<!--LOGO-->", (ROOT / "logo.svg").read_text().strip())
    page = re.sub(r'(<(?:span|pre)[^>]*?) data-hl="(c|rust)"([^>]*>)([^<]*)',
                  lambda m: m[1] + m[3] + paint(html.unescape(m[4]), m[2]), page)
    page = re.sub(r"\{\{(\w+)\}\}", lambda k: values[k[1]], page)
    out = ROOT / "dist"
    shutil.rmtree(out, ignore_errors=True)
    shutil.copytree(ROOT / "static", out)
    (out / "index.html").write_text(page)
    print(f"dist/index.html: SQLite {values['sqlite']}, measured {values['date']}")


if __name__ == "__main__":
    build(json.loads(Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "data/status.json").read_text()))
