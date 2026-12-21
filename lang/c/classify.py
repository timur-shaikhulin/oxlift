#!/usr/bin/env python3
"""The classifier's view of C sources (OxliftClassify.cpp in
the LLVM patch): what each pointer, integer, function, record, loop and goto
is used as.

  lang/c/classify.py FILE... [-- CLANG-FLAGS]       a line per function, record
  lang/c/classify.py --json OUT FILE [-- FLAGS]      the whole report as JSON
  --rules LIB: the project level, a library's rules compiled into clang
  (rules/**/*.rules.cpp, Library.h; Policy.h); a test NAME.c uses the
  library NAME_test when there is one.
"""
import json, os, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import translate as oxlift  # noqa: E402  (the C driver, lang/c/translate.py)


def report(src, flags, rules=None):
    e = oxlift.env()
    cc = e["clang_c"]
    with tempfile.TemporaryDirectory() as d:
        out = os.path.join(d, "r.json")
        cmd = [cc, *e["cxxflags"].split(), *e["cirflags"].split(), *e["cirflags_c"].split(),
               "-w", *flags, "-mllvm", "-cir-oxlift-report=" + out, src, "-o", os.devnull]
        if rules:
            cmd[1:1] = ["-mllvm", "-cir-oxlift-rules=" + rules]
        subprocess.run(cmd, check=True)
        with open(out) as f:
            return json.load(f)


def lines(d):
    out = []
    for f in d["functions"]:
        tag = lambda p: f"{p['name']}:{p['role']}" + ("[project]" if p.get("by") == "project" else "")
        ps = ", ".join(tag(p) for p in f["params"])
        ls = ", ".join(tag(p) for p in f["locals"])
        g = f"  gotos {f['gotos']}" if "gotos" in f else ""
        pk = f" project:[{','.join(f['kinds by project'])}]" if f.get("kinds by project") else ""
        out.append(f"fn {f['name']} [{','.join(f['kinds'])}]{pk} ({ps}) {{{ls}}} loops {f['loops']}{g}")
    for r in d["records"]:
        fs = ", ".join(f"{x['name']}:{x['role']}" + ("[project]" if x.get("by") == "project" else "") for x in r["fields"])
        out.append(f"record {r['name']} [{','.join(r['kinds'])}] ({fs})")
    return out


def main(argv):
    json_out = None
    rules = None
    if argv[:1] == ["--rules"]:
        rules, argv = argv[1], argv[2:]
    if argv[:1] == ["--json"]:
        json_out, argv = argv[1], argv[2:]
    flags = []
    if "--" in argv:
        k = argv.index("--")
        argv, flags = argv[:k], argv[k + 1:]
    for src in argv:
        d = report(src, flags, rules)
        if json_out:
            with open(json_out, "w") as f:
                json.dump(d, f, indent=1)
        else:
            print("\n".join(lines(d)))
            print(json.dumps(d["summary"], indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
