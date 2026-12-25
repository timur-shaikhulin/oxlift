#!/usr/bin/env python3
"""A library's repository's reports/: the gates' results of the version it
holds, as data (status.json) and as a page made from it (STATUS.md).

  reports.py write DIR [--gates RUN] [--bench BENCH] [--size SIZE]
      DIR/reports/status.json and STATUS.md, from a gates run (default
      build/gates/latest), a benchmark (build/benches/latest) and the
      crates' weight (build/size): what passed, the speed against C, the
      sizes, the platforms the checks run on. The versions and the
      images' digests are DIR/oxlift.toml's.
  reports.py check DIR
      status.json's versions and digests are oxlift.toml's, and STATUS.md
      is exactly what status.json gives.
  reports.py restamp DIR
      oxlift.toml's crates' version and images put into the report as it
      is (a release changes the version and measures nothing).

Speed is told by time and by instructions: a run's times move with the
machine (a tenth and more), the instructions by less than 1%, so a change
between two versions is read from the instructions (`previous`: the
report this one replaces). Python's standard library only."""
import json
import os
import platform
import re
import subprocess
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PLATFORMS = (("Linux x86-64", "x86_64-unknown-linux-gnu"), ("Linux ARM64", "aarch64-unknown-linux-gnu"),
             ("Linux x86-64, musl", "x86_64-unknown-linux-musl"), ("Linux ARM64, musl", "aarch64-unknown-linux-musl"),
             ("macOS ARM64", "aarch64-apple-darwin"), ("Windows x86-64", "x86_64-pc-windows-msvc"))
PLATFORM_CHECKS = ("crate", "msrv", "rusqlite-api", "safe-ext", "slt")
MUSL_CHECKS = ("musl",)                # (the crates' tests)


def toml(d):
    with open(os.path.join(d, "oxlift.toml"), "rb") as f:
        return tomllib.load(f)


def instructions(prog, args):
    """The instructions a run of prog executes in user mode (perf), or None."""
    try:
        r = subprocess.run(["perf", "stat", "-x,", "-e", "instructions:u", prog, *args], stdout=subprocess.DEVNULL,
                           stderr=subprocess.PIPE, text=True, timeout=1800)
        m = re.search(r"^(\d+),,instructions", r.stderr, re.M)
        return int(m.group(1)) if m else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def machine():
    cpu = ""
    try:
        cpu = re.search(r"^model name\s*:\s*(.*)$", open("/proc/cpuinfo").read(), re.M).group(1)
    except (OSError, AttributeError):
        pass
    return f"{cpu or platform.processor() or platform.machine()}, {os.cpu_count()} CPUs, {platform.system()} {platform.release()}"


def write(d, gates, bench, size, date):
    t = toml(d)
    status = {"source": {"name": t["source"]["name"], "version": t["source"]["version"]},
              "images": dict(t["images"]), "crates": {"version": t["crates"]["version"]},
              "measured": {"date": date, "machine": machine()}}
    # the gates: each one's verdict and its one line
    results = {}
    if os.path.isdir(gates):
        for n in sorted(os.listdir(gates)):
            if n.endswith(".result"):
                line = open(os.path.join(gates, n)).read().strip()
                m = re.match(r"(PASS|FAIL)\s+(\S+)\s+(?:==\s*)?(.*)", line)
                if m:
                    results[m.group(2)] = {"verdict": m.group(1).lower(), "result": re.sub(r"\s*(\(/\S*build/[^)]*\)|/\S*build/\S*)", "", m.group(3)).strip().rstrip(":")[:160]}
    status["gates"] = results
    # the speed against C: times (a benchmark alone on the machine) and instructions
    speed = []
    bj = os.path.join(bench, "bench.json")
    if os.path.isfile(bj):
        b = json.load(open(bj))
        s = b["modes"]["safe"]
        entry = {"suite": f"speedtest1 --size {b['size']} --memdb", "runs": b["runs"], "c_seconds": s["c_median"],
                 "rust_seconds": s["rust_median"], "ratio": round(s["ratio"], 2)}
        progs = os.path.join(bench, "safe_progs", "speed")
        if os.path.isfile(os.path.join(progs, "speedtest1")):
            a = ["--memdb", "--size", str(b["size"])]
            ic, ir = instructions(os.path.join(progs, "speedtest1.O2"), a), instructions(os.path.join(progs, "speedtest1"), a)
            if ic and ir:
                entry.update({"c_instructions": ic, "rust_instructions": ir, "instructions_ratio": round(ir / ic, 2)})
        speed.append(entry)
        m = re.search(r"^total\s+C\s+([\d.]+) s\s+ox\s+([\d.]+) s\s+([\d.]+)x", b.get("app", {}).get("text", ""), re.M)
        if m:
            speed.append({"suite": "an application (insert, index, lookup, aggregate, json, update, fts, integrity)",
                          "c_seconds": float(m.group(1)), "rust_seconds": float(m.group(2)), "ratio": float(m.group(3))})
    status["speed"] = speed
    # the change since the report this one replaces, by instructions
    old = os.path.join(d, "reports", "status.json")
    if os.path.isfile(old) and speed and "rust_instructions" in speed[0]:
        try:
            o = json.load(open(old))
            oi = o["speed"][0].get("rust_instructions")
            if oi:
                status["previous"] = {"source": o["source"]["version"], "crates": o["crates"]["version"],
                                      "rust_instructions": oi,
                                      "change_percent": round(100.0 * (speed[0]["rust_instructions"] - oi) / oi, 2)}
        except (KeyError, IndexError, ValueError):
            pass
    # the crates' weight
    sizes = {}
    st = os.path.join(size, "size.txt")
    if os.path.isfile(st):
        for line in open(st):
            m = re.match(r"(\S+):?\s+(.*)", line.strip())
            if m:
                sizes[m.group(1).rstrip(":")] = m.group(2)
    status["size"] = sizes
    # the platforms: where the platform checks run (the repository's CI
    # fails if one does not pass, so this list is what CI holds)
    status["platforms"] = [{"name": n, "target": tgt, "checks": list(MUSL_CHECKS if tgt.endswith("musl") else PLATFORM_CHECKS)} for n, tgt in PLATFORMS]
    os.makedirs(os.path.join(d, "reports"), exist_ok=True)
    with open(os.path.join(d, "reports", "status.json"), "w") as f:
        json.dump(status, f, indent=1, sort_keys=True)
        f.write("\n")
    with open(os.path.join(d, "reports", "STATUS.md"), "w") as f:
        f.write(page(status))
    print(f"== {d}/reports: status.json, STATUS.md ({len(results)} gates, {len(speed)} speed suites)")


def g(n):
    return f"{n / 1e9:.2f} G"


def page(s):
    title = {"sqlite": "SQLite"}.get(s["source"]["name"], s["source"]["name"])
    o = [f"# Status: {title} {s['source']['version']}, crates {s['crates']['version']}", "",
         "Written by the pipeline that made `crates/`, from `status.json` beside it; not edited by hand.", "",
         f"Measured {s['measured']['date']} on {s['measured']['machine']}.", ""]
    if s["images"].get("oxlift"):
        o += ["| Image | Digest |", "| --- | --- |"] + [f"| {k} | `{v}` |" for k, v in sorted(s["images"].items())] + [""]
    o += ["## Speed against C", ""]
    if s["speed"]:
        o += ["| Workload | C at `-O2` | the translation | Time | Instructions |", "| --- | --- | --- | --- | --- |"]
        for e in s["speed"]:
            ins = f"{g(e['rust_instructions'])} against {g(e['c_instructions'])}: {e['instructions_ratio']}×" if "rust_instructions" in e else "not counted"
            o.append(f"| {e['suite']} | {e['c_seconds']} s | {e['rust_seconds']} s | {e['ratio']}× | {ins} |")
        counted = any("rust_instructions" in e for e in s["speed"])
        o += ["", "A run's times move with the machine by a tenth and more; the instructions move by less than 1%." if counted else
              "A run's times move with the machine by a tenth and more. This machine does not count instructions."]
        if "previous" in s:
            p = s["previous"]
            o += ["", f"Against the report this one replaces ({title} {p['source']}, crates {p['crates']}): "
                      f"{p['change_percent']:+.2f}% instructions on the first workload."]
    else:
        o.append("Not measured for this version.")
    o += ["", "## Size", ""]
    o += ([f"- {k}: {v}" for k, v in sorted(s["size"].items())] if s["size"] else ["Not measured for this version."])
    o += ["", "## Platforms", "", "| Platform | Target | Checked in CI by |", "| --- | --- | --- |"]
    o += [f"| {p['name']} | `{p['target']}` | {', '.join(p['checks'])} |" for p in s["platforms"]]
    o += ["", "`aarch64-pc-windows-msvc` is allowed and not checked; every other target is refused at compile time.",
          "", "## The gates", ""]
    if s["gates"]:
        o += ["| Gate | Verdict | Result |", "| --- | --- | --- |"]
        o += [f"| `{k}` | {v['verdict']} | {v['result']} |" for k, v in sorted(s["gates"].items())]
    else:
        o.append("No run recorded.")
    return "\n".join(o) + "\n"


def check(d):
    t = toml(d)
    bad = []
    try:
        s = json.load(open(os.path.join(d, "reports", "status.json")))
    except (OSError, ValueError) as e:
        sys.exit(f"reports: no status.json ({e})")
    if s["source"] != {"name": t["source"]["name"], "version": t["source"]["version"]}:
        bad.append(f"status.json is of {s['source']}, oxlift.toml translates {t['source']['version']}")
    if s["images"] != dict(t["images"]):
        bad.append("status.json's images are not oxlift.toml's")
    if s["crates"]["version"] != t["crates"]["version"]:
        bad.append("status.json's crates' version is not oxlift.toml's")
    try:
        if open(os.path.join(d, "reports", "STATUS.md")).read() != page(s):
            bad.append("STATUS.md is not what status.json gives (it is written by the pipeline, not by hand)")
    except OSError:
        bad.append("no STATUS.md")
    failed = sorted(k for k, v in s.get("gates", {}).items() if v["verdict"] != "pass")
    if failed:
        bad.append("status.json records gates that did not pass: " + ", ".join(failed))
    for b in bad:
        print("FAIL reports/: " + b)
    if not bad:
        print("== reports/: of this oxlift.toml, STATUS.md from status.json")
    return 1 if bad else 0


def restamp(d):
    """The crates' version and the images of oxlift.toml put into the
    report as it is (a release changes the version and measures nothing)."""
    t = toml(d)
    p = os.path.join(d, "reports", "status.json")
    s = json.load(open(p))
    s["crates"]["version"] = t["crates"]["version"]
    s["images"] = dict(t["images"])
    with open(p, "w") as f:
        json.dump(s, f, indent=1, sort_keys=True)
        f.write("\n")
    with open(os.path.join(d, "reports", "STATUS.md"), "w") as f:
        f.write(page(s))
    print(f"== {d}/reports: crates {s['crates']['version']}")
    return 0


def main(argv):
    if len(argv) < 3 or argv[1] not in ("write", "check", "restamp"):
        sys.exit(__doc__)
    d = os.path.abspath(argv[2])
    if argv[1] == "check":
        return check(d)
    if argv[1] == "restamp":
        return restamp(d)
    opt = dict(zip(argv[3::2], argv[4::2]))
    date = opt.get("--date") or subprocess.run(["date", "+%Y-%m-%d"], stdout=subprocess.PIPE, text=True).stdout.strip()
    write(d, opt.get("--gates", os.path.join(ROOT, "build", "gates", "latest")),
          opt.get("--bench", os.path.join(ROOT, "build", "benches", "latest")),
          opt.get("--size", os.path.join(ROOT, "build", "size")), date)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
