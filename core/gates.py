#!/usr/bin/env python3
"""The gates (docs/gates-design.md): one scheduler
owns the machine and runs every gate's job from one queue.

  core/gates.py [--tier smoke|full] [gate ...]            run (default: full)
  core/gates.py --resume STAMP [gate ...]                 rerun what did not pass in build/gates/STAMP
  core/gates.py --list [--tier T]                         the jobs, their cores, memory and order
  core/gates.py --no-cache [...]                          run every job, the cache unused (its entries renewed)
  core/gates.py timings [STAMP]                           the units' seconds of a run into libs/sqlite/tests/timings.json
  core/gates.py stop                                      stop the running gates (all their processes)
  core/gates.py bench [--runs N] [--cpu C]                speedtest1's times alone (not a gate: D53)
  core/gates.py --record DIR [...]                        every job run, the translator's work stored in DIR
  core/gates.py --replay DIR [...]                        the translator's work taken from DIR, not run

--record and --replay (docs/ci-gates.md): the translation store
(core/tstore.py). A run with --record runs every job (no cache) and keeps
what each call of the translator wrote; a run with --replay, on a machine
without the translator (the ox-sqlite repository's CI), takes it from there
and runs everything else as it is: the builds of the translated code, the
C builds they are compared with (the language's compiler on the machine),
every test. The gates that test the translator itself
are not replayed (REPLAY_SKIP: lit, det, examples).

Each job reserves cores and memory, and starts when both fit; it is told
how many cores to use (JOBS and the scripts' own knobs), which may be more
than it reserves when only a short phase of it runs in parallel (a build on
one core, then a minute of tests). The order is the longest remaining path
first; when the first job in that order does not fit, the cores it waits
for are held for it, and a later job may use them meanwhile only if it is
expected to end before they free up (backfilling), so no job starves. Every job runs in a process group of its own with a
timeout; Ctrl-C, `stop` or a timeout kill the whole group. One run per
machine (a lock). The translator and the runtimes are snapshotted at the
start, as the old gates script did, so they can be rebuilt while the gates run.

Results: build/gates/STAMP/NAME.log, NAME.result (the line the summary
shows), NAME.json (status, seconds, cores, memory); summary.txt.

The cache: each job's key is the hash of what it reads (the run's
snapshot of the translator and its runtime; oxlift, core/, lang/, toolchain.lock,
libs/sqlite/options; the toolchain's versions; the files it declares, its tests
above all; its dependencies' keys). A job whose key passed before is not
run: its result is taken again ("[cached: RUN]"), and a build's outputs
(the parts its dependants read) are restored from build/gates/cache.
--no-cache runs every job and stores the results anew. The cache keeps the
last 2 keys per job, and the last 3 runs keep their builds (older runs keep
their logs, results and summaries).

Benchmarks are not gates (D53): the speed gates check that
speedtest1's results equal C's; its times are `core/gates.py bench`'s, a
command of its own, alone on a quiet machine (the lock held, the load
checked, pinned to one core, repeated, the spread reported), on the
programs the gates built (from the cache).
Two tiers (D54): smoke, 2 to 3 minutes for work in progress (the language's
own tests, this driver's own tests, the safe programs and the crates
translated and checked by the compiler's front end, the API's report on
them); full, every check there is (an item is done)."""

import argparse
import fcntl
import json
import os
import re
import signal
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import langs  # noqa: E402  (the language modules: lang/*/module.py)
GATES = os.path.join(ROOT, "build", "gates")
LOCK = os.path.join(GATES, ".lock")
CACHE = os.path.join(GATES, "cache")
# what every job reads (besides the run's snapshot of the translator and runtime, and
# the toolchain): a change here reruns every job
CACHE_BASE = ("oxlift", "core", "lang", "toolchain.lock")
KEEP_RUNS = 3        # the last runs keep their builds; older ones their logs and results
KEEP_ENTRIES = 2     # the cache keeps this many keys per job
BENCH = os.path.join(ROOT, "build", "benches")
# the benchmark against C -O2, the median of the runs: reported (no bar
# is set: the aim is D65's)
BENCH_MAX = None
# the gates of the translator itself: a replayed run has none to run
REPLAY_SKIP = ("lit", "det", "examples")


def libraries():
    """The libraries (libs/*/lib.sh), the default (libs/DEFAULT) first."""
    d = os.path.join(ROOT, "libs")
    with open(os.path.join(d, "DEFAULT")) as f:
        default = f.read().strip()
    found = sorted(x for x in os.listdir(d) if os.path.isfile(os.path.join(d, x, "lib.sh")))
    return [default] + [x for x in found if x != default]


def lib_gates(name):
    """A library's gates module (libs/NAME/gates.py), or None."""
    import importlib.util
    path = os.path.join(ROOT, "libs", name, "gates.py")
    if not os.path.isfile(path):
        return None
    spec = importlib.util.spec_from_file_location(f"oxlift_gates_{name}", path)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


# The run's library (OXLIFT_LIB, else the default): its CI groups, sharded
# suites, timings and benchmark
LIB = os.environ.get("OXLIFT_LIB") or libraries()[0]
LG = lib_gates(LIB)
CI_GROUPS = getattr(LG, "CI_GROUPS", {})
SHARD_WORK = getattr(LG, "SHARD_WORK", {})
TIMINGS = getattr(LG, "TIMINGS", os.path.join(ROOT, "build", "timings.json"))
EXPORT = " ".join(getattr(LG, "EXPORT", ()))


def file_name(name):
    """A job's name as a file's: a shard `suite:k/N` is `suite.k-of-N`."""
    return name.replace(":", ".").replace("/", "-of-")


class Job:
    def __init__(self, name, cmd, cores=1, mem=1.0, secs=60, deps=(), tiers=("full",),
                 env=None, after=(), check=None, jobs=None, verdict=None, timeout=None, inputs=(), out=None, keep=None):
        self.name, self.cmd, self.cores, self.mem, self.secs = name, cmd, cores, mem, secs
        self.inputs = tuple(inputs)    # what it reads beyond every job's inputs (CACHE_BASE): repository paths
        self.out = out                 # a build's folder under the run, kept in the cache for its dependants
        self.keep = keep               # what of it to keep (paths in it; else all but cargo's target folders)
        self.key = None                # the hash of its inputs (cache_keys)
        self.file = file_name(name)    # its files' name (a shard's `suite:k/N` as `suite.k-of-N`)
        self.cached = False
        self.timeout = timeout         # seconds (else 4 times the expected, at least 30 minutes)
        self.jobs = jobs or cores      # the cores it is told to use (JOBS)
        self.verdict = verdict         # the regex of its log's verdict line (else the common one)
        self.deps = tuple(deps)        # must pass first (else: "needs gate X to pass")
        self.after = tuple(after)      # only ordering: starts after these finish, if they run
        self.tiers, self.env, self.check = tiers, env or {}, check
        self.proc = self.start = self.status = None


def registry(tier, replay=False):
    """The gates as jobs: the translator's own, then each library's
    (libs/LIB/gates.py; a library without one: its crates made and checked).
    A replay runs the run's library only. cmd runs in bash at the
    repository's root with $G the run's folder; JOBS is set to the job's
    cores. secs: the expected time (from the run of 2026-12-15, under load;
    the order uses it); mem: the peak in GB."""
    J = Job
    SMOKE = ("smoke", "full")     # in both tiers
    S = ("smoke",)                # smoke's own short forms of full's gates
    END = r"^== "                 # the checks' own last line
    jobs = [J("gates_test", "python3 core/gates_test.py", 1, 0.5, 10, tiers=SMOKE, verdict=r"^(Ran|OK|FAILED)")]
    # the language module's own gates (lang/LANG/module.py: its translator's tests)
    for m in langs.modules():
        jobs += m.jobs(J, SMOKE, S, END)
    for name in ([LIB] if replay else libraries()):
        m = lib_gates(name)
        if m:
            jobs += m.jobs(J, SMOKE, S, END)
        else:
            jobs.append(J(f"{name}_crate", f"LIB_CRATE_OUT=$G/{name}/crate ./oxlift --lib {name} crate", 1, 2, 120,
                          tiers=SMOKE, inputs=(f"libs/{name}", "LICENSE-MIT", "LICENSE-APACHE")))
    # (OXLIFT_SKIP_GATES: gates a place cannot run; oxlift's image has no
    # llvm-lit, so the translator's own lit tests are not run there)
    skip = set(os.environ.get("OXLIFT_SKIP_GATES", "").split())
    return [j for j in jobs if tier in j.tiers and j.name not in skip]


def machine():
    cores = os.cpu_count() or 1
    with open("/proc/meminfo") as f:
        mem = next(int(l.split()[1]) for l in f if l.startswith("MemTotal")) / (1 << 20)
    gb = float(os.environ.get("OXLIFT_MEM_GB") or max(1.0, mem - 3))
    return cores, gb


def remaining(jobs):
    """Each job's longest path to the end (its time plus its longest
    dependant's): the queue's order."""
    by = {j.name: j for j in jobs}
    kids = {j.name: [] for j in jobs}
    for j in jobs:
        for d in j.deps + j.after:
            if d in kids:
                kids[d].append(j.name)
    memo = {}

    def path(n):
        if n not in memo:
            memo[n] = by[n].secs + max((path(k) for k in kids[n]), default=0)
        return memo[n]
    return {n: path(n) for n in by}


def snapshot(G, store=None):
    """The language's translator and runtime as of now (the jobs use
    these); returns the jobs' environment. store: (DIR, record|replay), the
    translation store (a replay has no translator: the store's record of
    its making stands for it)."""
    cir = (f'cp "{store[0]}/STORE.json" "{G}/snap/translator"' if store and store[1] == "replay"
           else f'cp "$LANG_TRANSLATOR" "{G}/snap/translator"')
    # (a language's second translator, where it has one: LANG_TRANSLATOR_2)
    second = ("" if store and store[1] == "replay"
              else f'[ -z "${{LANG_TRANSLATOR_2:-}}" ] || cp "$LANG_TRANSLATOR_2" "{G}/snap/translator2"')
    script = f'''set -e
cd "{ROOT}"
. core/env.sh
mkdir -p "{G}/snap"
{cir}
{second}
rsync -a --exclude target "$LANG_RUNTIME/" "{G}/snap/runtime/"
export OXLIFT_TRANSLATOR="{G}/snap/translator" OXLIFT_RUNTIME="{G}/snap/runtime"
[ ! -e "{G}/snap/translator2" ] || export OXLIFT_TRANSLATOR_2="{G}/snap/translator2"
. core/env.sh
export OXLIFT_LIB {EXPORT}
env -0'''
    out = subprocess.run(["bash", "-c", script], stdout=subprocess.PIPE, check=True).stdout
    env = dict(x.split("=", 1) for x in out.decode().split("\0") if "=" in x)
    env["G"] = G
    return env


VERDICT = re.compile(r"== [0-9]+ passed|Passed:|Failed:|test result: [a-z]+\. [1-9]|== SAME|== DIFFERENT|^error")


def verdict_line(log, pattern=None):
    """The log's last line that says a verdict (the common patterns)."""
    rx = re.compile(pattern) if pattern else VERDICT
    last = ""
    try:
        with open(log, errors="replace") as f:
            for line in f:
                if rx.search(line):
                    last = line.strip()
    except OSError:
        pass
    return last


def write_result(G, j, status, secs, note=""):
    word = "PASS" if status == "pass" else "FAIL"
    line = f"{word} {j.name}  {note or verdict_line(os.path.join(G, j.file + '.log'), j.verdict)}"
    with open(os.path.join(G, j.file + ".result"), "w") as f:
        f.write(line + "\n")
    with open(os.path.join(G, j.file + ".json"), "w") as f:
        json.dump({"name": j.name, "status": status, "seconds": round(secs, 1), "cores": j.cores, "jobs": j.jobs,
                   "mem_gb": j.mem,
                   "expected_seconds": j.secs, "log": j.file + ".log"}, f, indent=1)
        f.write("\n")


def kill(j, sig=signal.SIGKILL):
    if j.proc and j.proc.poll() is None:
        try:
            os.killpg(j.proc.pid, sig)
        except ProcessLookupError:
            pass


def load_timings():
    try:
        with open(TIMINGS) as f:
            return json.load(f)
    except (OSError, ValueError):
        return {}


def pack(times, n):
    """The units in n shards of about equal time: the longest first, each
    into the shard with the least time so far (the lowest index on a tie);
    the same on every machine."""
    shards = [[] for _ in range(n)]
    total = [0.0] * n
    for u in sorted(times, key=lambda u: (-times[u], u)):
        k = min(range(n), key=lambda i: (total[i], i))
        shards[k].append(u)
        total[k] += times[u]
    return shards, total


def unit_times(suite, units, timings):
    """Each unit's seconds: measured (TIMINGS), else its size at the suite's
    measured seconds per byte (a new file until the timings are written)."""
    t = timings.get(suite, {})
    known = [u for u in units if u in t]
    rate = (sum(t[u] for u in known) / max(1, sum(units[u] for u in known))) if known else 1e-5
    return {u: t.get(u, units[u] * rate) for u in units}


def shard_plan(jobs, G, env):
    """Each shard job's list of units, $G/shards/SUITE.K-of-N.txt; returns
    the planned seconds per shard and whether timings planned them (else
    sizes did, in no real unit), for the report."""
    want = {}
    for j in jobs:
        if ":" in j.name:
            suite, kn = j.name.split(":")
            if suite in SHARD_WORK:
                want.setdefault((suite, int(kn.split("/")[1])), None)
    if not want:
        return {}
    os.makedirs(os.path.join(G, "shards"), exist_ok=True)
    units, timings, planned = LG.shard_units(env), load_timings(), {}
    for suite, n in want:
        shards, total = pack(unit_times(suite, units, timings), n)
        planned[(suite, n)] = (total, bool(timings.get(suite)))
        for k, lst in enumerate(shards):
            with open(os.path.join(G, "shards", f"{suite}.{k}-of-{n}.txt"), "w") as f:
                f.write("".join(u + "\n" for u in sorted(lst)))
    return planned


def timings_write(G):
    """The units' seconds of a run's shards into TIMINGS (measured ones
    replace the old; both optimizer settings summed per file)."""
    timings = load_timings()
    found = 0
    for suite, sub in SHARD_WORK.items():
        base = os.path.join(G, sub)
        if not os.path.isdir(base):
            continue
        per = {}
        for d in sorted(os.listdir(base)):
            res = os.path.join(base, d, "results")
            if not (d.startswith("shard") and os.path.isdir(res)):
                continue
            for f in os.listdir(res):
                if f.endswith(".secs"):
                    with open(os.path.join(res, f)) as fh:
                        unit, _, secs = fh.read().strip().split("\t")
                    per[unit] = per.get(unit, 0.0) + float(secs)
        if per:
            timings.setdefault(suite, {}).update({u: round(v, 1) for u, v in per.items()})
            found += len(per)
    os.makedirs(os.path.dirname(TIMINGS), exist_ok=True)
    with open(TIMINGS, "w") as f:
        json.dump({s: dict(sorted(t.items())) for s, t in sorted(timings.items())}, f, indent=1, sort_keys=True)
        f.write("\n")
    return found


def _hash_path(h, path, rel):
    """A file's or a folder's names and contents into h (cargo's target
    folders and Python's caches left out)."""
    if os.path.isfile(path):
        h.update(f"F {rel}\0".encode())
        with open(path, "rb") as f:
            for block in iter(lambda: f.read(1 << 20), b""):
                h.update(block)
        return
    if not os.path.isdir(path):
        h.update(f"- {rel}\0".encode())
        return
    for d, dirs, files in os.walk(path):
        dirs[:] = sorted(x for x in dirs if x not in ("target", "__pycache__"))
        for f in sorted(files):
            full = os.path.join(d, f)
            if os.path.islink(full):
                h.update(f"L {os.path.relpath(full, path)} {os.readlink(full)}\0".encode())
            else:
                _hash_path(h, full, os.path.join(rel, os.path.relpath(full, path)))


def cache_keys(jobs, G, env):
    """Each job's key: the hash of everything it reads, its command and its
    dependencies' keys (so a changed build reruns what uses it)."""
    import hashlib
    base = hashlib.sha256()
    for part in ("translator", "translator2", "runtime"):
        if os.path.exists(os.path.join(G, "snap", part)):
            _hash_path(base, os.path.join(G, "snap", part), "snap/" + part)
    for rel in CACHE_BASE:
        _hash_path(base, os.path.join(ROOT, rel), rel)
    tool = subprocess.run(["bash", "-c", 'rustc -V; cargo -V; rustup run "$RUST_MIN_VERSION" rustc -V 2>/dev/null; '
                           'stat -c "%n %s %Y" $LANG_TOOLS 2>/dev/null; '
                           'echo "$OXLIFT_LIB $LIB_VERSION"; cat "$LIB_DIR/lib.sh" "${OXLIFT_TOML:-/dev/null}" 2>/dev/null'],
                          env=env, stdout=subprocess.PIPE, text=True).stdout
    base.update(tool.encode())
    by = {j.name: j for j in jobs}
    done = {}

    def key(j):
        if j.name not in done:
            h = hashlib.sha256(base.digest())
            h.update(f"{j.name}\0{j.cmd}\0".encode())
            for rel in sorted(j.inputs):
                _hash_path(h, os.path.join(ROOT, rel), rel)
            for d in sorted(j.deps + j.after):
                if d in by:
                    h.update(key(by[d]).encode())
            done[j.name] = h.hexdigest()
        return done[j.name]
    for j in jobs:
        j.key = key(j)


def cache_get(j):
    """The result a passing run of this job with this key stored, or None."""
    entry = os.path.join(CACHE, j.file, j.key)
    try:
        with open(os.path.join(entry, "result.json")) as f:
            r = json.load(f)
    except (OSError, ValueError):
        return None
    if r.get("status") != "pass" or (j.out and not os.path.isdir(os.path.join(entry, "out"))):
        return None
    os.utime(entry)        # (recently used: kept by the pruning)
    return r


def cache_restore(G, j):
    """A cached build's kept outputs into this run's folder."""
    src = os.path.join(CACHE, j.file, j.key, "out")
    dst = os.path.join(G, j.out)
    subprocess.run(["rm", "-rf", dst])
    os.makedirs(dst, exist_ok=True)
    # (-H: the programs' hard links stay links: their names pick the program)
    subprocess.run(["rsync", "-aH", src + "/", dst + "/"], check=True)


def cache_put(G, j, secs):
    """A passing job's result (and a build's kept outputs) under its key."""
    entry = os.path.join(CACHE, j.file, j.key)
    tmp = entry + ".tmp"
    subprocess.run(["rm", "-rf", tmp])
    os.makedirs(tmp)
    if j.out:
        src = os.path.join(G, j.out)
        if j.keep:
            args = ["rsync", "-aH", "--relative"] + [os.path.join(src, ".", k) for k in j.keep
                                                     if os.path.exists(os.path.join(src, k))]
        else:
            args = ["rsync", "-aH", "--exclude", "target", src + "/"]
        if subprocess.run(args + [os.path.join(tmp, "out") + "/"]).returncode != 0:
            subprocess.run(["rm", "-rf", tmp])
            return
    with open(os.path.join(G, j.file + ".result")) as f:
        line = f.read().strip()
    with open(os.path.join(tmp, "result.json"), "w") as f:
        json.dump({"status": "pass", "seconds": round(secs, 1), "result": line, "run": os.path.basename(G)}, f)
    subprocess.run(["rm", "-rf", entry])
    os.rename(tmp, entry)


def cache_prune(keep=KEEP_ENTRIES, runs=KEEP_RUNS):
    """The cache's last entries per job; the last runs' builds (older runs
    keep their logs, results and summaries: the record)."""
    if os.path.isdir(CACHE):
        for name in os.listdir(CACHE):
            d = os.path.join(CACHE, name)
            entries = sorted((os.path.join(d, k) for k in os.listdir(d)), key=os.path.getmtime, reverse=True)
            for old in entries[keep:]:
                subprocess.run(["rm", "-rf", old])
    # (a run every job of which came from the cache made nothing: it does not
    # count among the last runs, whose builds are kept)
    def ran(st):
        try:
            with open(os.path.join(GATES, st, "summary.txt")) as f:
                return any(l.strip() and "[cached:" not in l for l in f)
        except OSError:
            return True
    stamps = sorted(x for x in os.listdir(GATES) if x[:1].isdigit())
    real = [st for st in stamps if ran(st)]
    keep_from = real[-runs] if len(real) >= runs else (real[0] if real else None)
    for st in stamps:
        if keep_from is None or st >= keep_from:
            continue
        d = os.path.join(GATES, st)
        for x in os.listdir(d):
            if os.path.isdir(os.path.join(d, x)):
                subprocess.run(["rm", "-rf", os.path.join(d, x)])


def schedule(jobs, G, env, cores, mem, passed=(), stopping=None, tick=1.0, cwd=ROOT, say=None, cache=False):
    """Run the jobs (all of them, or those not in passed): the queue, the
    reservations and backfilling, timeouts; returns each job's status.
    On a request in `stopping` (a list a signal handler fills), every
    running job's process group is killed and the run ends."""
    say = say or (lambda msg: print(msg, flush=True))
    stopping = stopping if stopping is not None else []
    order = remaining(jobs)
    todo = sorted((j for j in jobs if j.name not in passed), key=lambda j: (-order[j.name], -j.cores, j.name))
    done = {n: "pass" for n in passed}
    running = []
    while (todo or running) and not stopping:
        # finished jobs
        for j in list(running):
            rc = j.proc.poll()
            secs = time.time() - j.start
            limit = j.timeout or max(1800, 4 * j.secs)
            if rc is None and secs > limit:
                kill(j)
                j.proc.wait()
                j.status = "timeout"
                write_result(G, j, "timeout", secs, f"== timeout after {secs:.0f}s (limit {limit}s)")
            elif rc is None:
                continue
            else:
                ok = rc == 0
                if ok and j.check:
                    ok = j.check in open(os.path.join(G, j.file + ".log"), errors="replace").read()
                j.status = "pass" if ok else "fail"
                write_result(G, j, j.status, secs)
                if ok and cache and j.key:
                    cache_put(G, j, secs)
            running.remove(j)
            done[j.name] = j.status
            say(f"{j.status.upper():7} {j.name} ({secs:.0f}s)")
        # jobs whose needs failed
        for j in list(todo):
            bad = [d for d in j.deps if d in done and done[d] != "pass"]
            if bad:
                todo.remove(j)
                done[j.name] = "skipped"
                write_result(G, j, "skipped", 0, f"== needs gate {' and '.join(bad)} to pass")
                say(f"SKIPPED {j.name} (needs {bad})")
        # start what fits, in order; the first that does not fit holds the
        # cores it waits for, which later jobs may use only if they are
        # expected to end before (backfilling)
        now = time.time()
        free_c = cores - sum(min(j.cores, cores) for j in running)
        free_m = mem - sum(min(j.mem, mem) for j in running)
        hold_until, held = None, 0
        for j in list(todo):
            ready = all(d in done for d in j.deps) and all(a in done for a in j.after if a in order)
            if not ready:
                continue
            hit = cache_get(j) if cache == "rw" and j.key else None
            if hit:
                # its inputs passed before: the result again, a build's outputs restored
                if j.out:
                    cache_restore(G, j)
                write_result(G, j, "pass", 0, "")
                with open(os.path.join(G, j.file + ".result"), "w") as f:
                    f.write(hit["result"] + f"  [cached: {hit.get('run', '?')}]\n")
                j.status = "pass"
                j.cached = True
                todo.remove(j)
                done[j.name] = "pass"
                say(f"CACHED  {j.name} (as in {hit.get('run', '?')})")
                continue
            c, m = min(j.cores, cores), min(j.mem, mem)
            fits = c <= free_c and (m <= free_m or not running)
            if hold_until is not None and fits:
                # a backfill: only if it ends before the held job's cores free
                # up, or it leaves the held cores alone
                if now + j.secs > hold_until and c > free_c - held:
                    continue
            if fits:
                e = dict(env, JOBS=str(min(j.jobs, cores)))
                e.update(j.env)
                log = open(os.path.join(G, j.file + ".log"), "w")
                j.proc = subprocess.Popen(["bash", "-c", j.cmd], cwd=cwd, env=e, stdout=log, stderr=subprocess.STDOUT,
                                          stdin=subprocess.DEVNULL, start_new_session=True)
                log.close()     # (the job has its own copy)
                j.start = now
                running.append(j)
                todo.remove(j)
                free_c -= c
                free_m -= m
                say(f"start   {j.name} ({c} cores, told {min(j.jobs, cores)}, {m:.0f} GB)")
            elif hold_until is None:
                # the first in order that does not fit: when do enough cores free up?
                need, t = c - free_c, now
                for r in sorted(running, key=lambda r: r.start + r.secs):
                    if need <= 0:
                        break
                    need -= min(r.cores, cores)
                    t = max(now, r.start + r.secs)
                hold_until, held = t, c
        time.sleep(tick)

    if stopping:
        for j in running:
            kill(j, signal.SIGTERM)
        time.sleep(2 * tick)
        for j in running:
            kill(j)
            write_result(G, j, "stopped", time.time() - j.start, "== stopped")
            done[j.name] = "stopped"
    return done


def take_lock():
    """The machine: one gates run or bench at a time (kept until exit)."""
    os.makedirs(GATES, exist_ok=True)
    lock = open(LOCK, "a+")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit("gates.py: another run holds the machine (core/gates.py stop)")
    lock.seek(0)
    lock.truncate()
    lock.write(f"{os.getpid()}\n")
    lock.flush()
    return lock


def run(args):
    lock = take_lock()    # noqa: F841 (held while this process lives)

    tier = args.tier
    jobs = registry(tier, replay=bool(args.replay))
    store = None
    if args.record or args.replay:
        store = (os.path.realpath(args.record or args.replay), "record" if args.record else "replay")
        if store[1] == "record":
            args.no_cache = True          # (a cached job would record nothing)
            if not args.resume:
                store_begin(store[0])
        elif not os.path.isfile(os.path.join(store[0], "STORE.json")):
            sys.exit(f"gates.py: {store[0]}: no translation store (STORE.json)")
    if args.group:
        if args.group not in CI_GROUPS:
            sys.exit(f"gates.py: no group {args.group} (CI_GROUPS: {', '.join(CI_GROUPS)})")
        args.gates = list(CI_GROUPS[args.group]) + list(args.gates)
    if args.gates:
        want = set(args.gates)
        every = {j.name: j for t in ("full", "smoke") for j in registry(t, replay=bool(args.replay))}
        unknown = want - set(every)
        if unknown:
            sys.exit(f"gates.py: unknown gates {sorted(unknown)} (shards are named suite:k/N: core/gates.py --list)")
        jobs = [every[n] for n in sorted(want)]   # asked by name: whatever the tier
        if store and store[1] == "replay" and want & set(REPLAY_SKIP):
            sys.exit(f"gates.py: {sorted(want & set(REPLAY_SKIP))} test the translator: not in a replay")
        # what they need comes too
        by = every
        k = 0
        while k < len(jobs):
            for d in jobs[k].deps:
                if d not in {x.name for x in jobs}:
                    jobs.append(by[d])
            k += 1
        if tier != "full":
            jobs = [j if j.name not in {x.name for x in registry(tier, bool(args.replay))} else
                    next(x for x in registry(tier, bool(args.replay)) if x.name == j.name) for j in jobs]
    if store and store[1] == "replay":
        jobs = [j for j in jobs if j.name not in REPLAY_SKIP]
    if args.resume:
        stamp = args.resume
        G = os.path.join(GATES, stamp)
        passed = set()
        for j in jobs:
            try:
                if json.load(open(os.path.join(G, j.file + ".json")))["status"] == "pass":
                    passed.add(j.name)
            except (OSError, ValueError, KeyError):
                pass
        env = snapshot_env_again(G)
    else:
        stamp = time.strftime("%Y%m%d-%H%M%S")
        G = os.path.join(GATES, stamp)
        os.makedirs(G)
        passed = set()
        env = snapshot(G, store)
    if store:
        env.update(OXLIFT_TSTORE=store[0], OXLIFT_TSTORE_MODE=store[1], OXLIFT_GATES_RUN=G)
    latest = os.path.join(GATES, "latest")
    if os.path.islink(latest) or os.path.exists(latest):
        os.remove(latest)
    os.symlink(G, latest)

    cores, mem = machine()
    t_run = time.time()
    stopping = []

    def on_signal(sig, _frame):
        stopping.append(sig)
    signal.signal(signal.SIGINT, on_signal)
    signal.signal(signal.SIGTERM, on_signal)
    print(f"== gates {stamp}, tier {tier}: {len(jobs) - len(passed)} jobs on {cores} cores, {mem:.0f} GB", flush=True)
    cache = "w" if args.no_cache else "rw"     # (--no-cache: run all, store anew)
    planned = shard_plan(jobs, G, env)
    cache_keys(jobs, G, env)
    done = schedule(jobs, G, env, cores, mem, passed, stopping, cache=cache)
    if stopping:
        print("== stopped", flush=True)
        sys.exit(130)

    cache_prune()
    # the shards' balance: per suite, its longest and shortest shard that ran
    suites = {}
    for j in jobs:
        if ":" in j.name and not j.cached and done.get(j.name) == "pass":
            try:
                secs = json.load(open(os.path.join(G, j.file + ".json")))["seconds"]
            except (OSError, ValueError, KeyError):
                continue
            suites.setdefault(j.name.split(":")[0], []).append(secs)
    with open(os.path.join(G, "shards.txt"), "w") as f:
        for (suite, n), (t, timed_) in sorted(planned.items()):
            if n > 1 and min(t) > 0:
                line = (f"{suite}:*/{n} planned by the timings: longest {max(t):.0f}s, shortest {min(t):.0f}s ({max(t) / min(t):.2f}x)"
                        if timed_ else f"{suite}:*/{n} planned by file size (no timings yet): {max(t) / min(t):.2f}x")
                f.write(line + "\n")
                print("== shards " + line, flush=True)
        for suite, t in sorted(suites.items()):
            if len(t) > 1 and min(t) > 0:
                line = (f"{suite}: {len(t)} shards ran, longest {max(t):.0f}s, shortest {min(t):.0f}s "
                        f"({max(t) / min(t):.2f}x; under the load of the run)")
                f.write(line + "\n")
                print("== shards " + line, flush=True)

    lines = []
    for f in sorted(os.listdir(G)):
        if f.endswith(".result"):
            lines.append(open(os.path.join(G, f)).read().strip())
    lines.sort(key=lambda l: l.split()[1])
    with open(os.path.join(G, "summary.txt"), "w") as f:
        f.write("\n".join(lines) + "\n")
    print(f"== gates {stamp}, tier {tier}, {time.time() - t_run:.0f}s (the translator and runtime as of the start)")
    print("\n".join(lines))
    return 1 if any(l.startswith("FAIL") for l in lines) else 0


def busy_cores(secs=2.0):
    """How many cores' worth of work the machine did over `secs`."""
    def stat():
        with open("/proc/stat") as f:
            v = [int(x) for x in f.readline().split()[1:]]
        return sum(v), v[3] + v[4]          # (all, idle + iowait)
    t0, i0 = stat()
    time.sleep(secs)
    t1, i1 = stat()
    return (os.cpu_count() or 1) * (1 - (i1 - i0) / max(1, t1 - t0))


def settle(max_busy, wait):
    """Waits up to `wait` s for the machine to be quiet (at most `max_busy`
    cores busy: a build just finished leaves its load for a while). Returns
    the last measure and whether it was quiet."""
    end = time.time() + wait
    while True:
        b = busy_cores()
        if b <= max_busy or time.time() >= end:
            return b, b <= max_busy
        print(f"== waiting for a quiet machine: {b:.1f} cores busy (at most {max_busy})", flush=True)
        time.sleep(10)


TOTAL = re.compile(r"^ +TOTAL\.+ +([0-9.]+)s$", re.M)


def speedtest(prog, cpu, size):
    """speedtest1's own total, pinned to one core."""
    out = subprocess.run(["taskset", "-c", str(cpu), prog, "--memdb", "--size", str(size)],
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout
    m = TOTAL.search(out)
    if not m:
        raise RuntimeError(f"{prog}: no TOTAL line")
    return float(m.group(1))


def median(xs):
    xs = sorted(xs)
    n = len(xs)
    return xs[n // 2] if n % 2 else (xs[n // 2 - 1] + xs[n // 2]) / 2


def bench_prune(keep=2):
    """The last benches keep their programs; older ones their reports."""
    runs = sorted(d for d in os.listdir(BENCH) if d[:1].isdigit())
    for old in runs[:-keep]:
        for sub in (getattr(LG, "BENCH_PROGS", "progs").split("/")[0], "snap"):
            subprocess.run(["rm", "-rf", os.path.join(BENCH, old, sub)])


def bench(args):
    """speedtest1's times alone on the machine (D53): the safe engine
    against C -O2, alternating, pinned to one core, the median of the runs
    with their spread; the programs are the gates' (safe_progs_build, from
    the cache when it passed)."""
    lock = take_lock()    # noqa: F841 (no gates run meanwhile)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    G = os.path.join(BENCH, stamp)
    os.makedirs(G)
    latest = os.path.join(BENCH, "latest")
    if os.path.islink(latest) or os.path.exists(latest):
        os.remove(latest)
    os.symlink(G, latest)
    print(f"== bench {stamp}: the programs (the gates' builds, from the cache when they passed)", flush=True)
    env = snapshot(G)
    if not getattr(LG, "BENCH_BUILD", None):
        sys.exit(f"gates.py bench: the library {LIB} has no benchmark (libs/{LIB}/gates.py: BENCH_BUILD)")
    every = {j.name: j for j in registry("full")}
    jobs = [every[LG.BENCH_BUILD]]
    app = getattr(LG, "BENCH_APP", None) if not args.no_app else None
    if app:
        jobs.append(every[LG.BENCH_APP_BUILD])
    cache_keys(jobs, G, env)
    stopping = []
    signal.signal(signal.SIGINT, lambda *_: stopping.append(1))
    signal.signal(signal.SIGTERM, lambda *_: stopping.append(1))
    cores, mem = machine()
    done = schedule(jobs, G, env, cores, mem, (), stopping, cache="rw")
    if stopping:
        sys.exit(130)
    if any(done.get(j.name) != "pass" for j in jobs):
        print("FAIL bench: the programs did not build (" + ", ".join(f"{G}/{j.file}.log" for j in jobs) + ")")
        return 1
    lines, report = [], {"stamp": stamp, "cpu": args.cpu, "size": args.size, "runs": args.runs, "modes": {}}
    for mode, sub in (("safe", LG.BENCH_PROGS),):
        b, ok = settle(args.max_busy, args.wait)
        if not ok:
            print(f"gates.py bench: the machine is busy ({b:.1f} cores, at most {args.max_busy}): "
                  "times would mean nothing; stop what runs, or --max-busy", flush=True)
            return 2
        d = os.path.join(G, sub)
        c, r = [], []
        t0 = time.time()
        with open("/proc/stat") as f:
            s0 = [int(x) for x in f.readline().split()[1:]]
        for _ in range(args.runs):       # (in turns: a disturbance slows both alike)
            c.append(speedtest(os.path.join(d, "speedtest1.O2"), args.cpu, args.size))
            r.append(speedtest(os.path.join(d, "speedtest1"), args.cpu, args.size))
        with open("/proc/stat") as f:
            s1 = [int(x) for x in f.readline().split()[1:]]
        other = (os.cpu_count() or 1) * (1 - ((s1[3] + s1[4]) - (s0[3] + s0[4])) / max(1, sum(s1) - sum(s0))) - 1
        mc, mr = median(c), median(r)
        ratio = mr / mc
        spread = lambda xs: 100 * (max(xs) - min(xs)) / median(xs)
        bar = BENCH_MAX
        verdict = "INFO" if bar is None else ("PASS" if ratio <= bar else "FAIL")
        line = (f"{verdict} bench_{mode}  speedtest1 --size {args.size} --memdb, cpu {args.cpu}, median of {args.runs}: "
                f"C -O2 {mc:.3f}s (spread {spread(c):.0f}%), Rust {mr:.3f}s (spread {spread(r):.0f}%), "
                f"ratio {ratio:.2f} " + ("(reported; no bar is set)" if bar is None else f"(at most {bar})")
                + f"; other load {max(0.0, other):.1f} cores, {time.time() - t0:.0f}s")
        print(line, flush=True)
        lines.append(line)
        report["modes"][mode] = {"c": c, "rust": r, "c_median": mc, "rust_median": mr, "ratio": round(ratio, 3),
                                 "max": bar, "verdict": verdict.lower(), "other_load": round(max(0.0, other), 2)}
    pgo = getattr(LG, "BENCH_PGO", None) if args.pgo else None
    if pgo:
        # with profile-guided optimization on both sides
        b, ok = settle(args.max_busy, args.wait)
        if ok:
            env_pgo = dict(os.environ, PGO_PROGS=os.path.join(G, LG.BENCH_PROGS.split("/")[0]), PGO_OUT=os.path.join(G, "pgo"),
                           PGO_CPU=str(args.cpu), PGO_RUNS=str(min(args.runs, 5)), PGO_SIZE=str(args.size))
            r = subprocess.run([os.path.join(ROOT, pgo)], cwd=ROOT, env=env_pgo, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, text=True)
            last = r.stdout.strip().splitlines()[-1:] or [""]
            line = ("INFO" if r.returncode == 0 else "FAIL") + " bench_pgo  " + last[0]
            print(line, flush=True)
            lines.append(line)
            report["pgo"] = {"text": r.stdout, "verdict": "info" if r.returncode == 0 else "fail"}
    if app:
        # the application: its phases on the library's crate and on C,
        # alone like the rest, in turns
        b, ok = settle(args.max_busy, args.wait)
        if ok:
            env_app = dict(os.environ, APP_CRATE=os.path.join(G, LG.BENCH_APP_CRATE), APP_OUT=os.path.join(G, "app"),
                           APP_CPU=str(args.cpu), APP_RUNS=str(min(args.runs, 5)))
            r = subprocess.run([os.path.join(ROOT, app)], cwd=ROOT, env=env_app, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, text=True)
            total = [l for l in r.stdout.splitlines() if l.startswith("total")]
            verdict = "INFO" if r.returncode == 0 and total else "FAIL"
            line = f"{verdict} bench_app  " + (" ".join(total[0].split()) if total else r.stdout.strip()[-300:])
            print(r.stdout.rstrip(), flush=True)
            print(line, flush=True)
            lines.append(line)
            report["app"] = {"text": r.stdout, "verdict": verdict.lower()}
    with open(os.path.join(G, "bench.txt"), "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(os.path.join(G, "bench.json"), "w") as f:
        json.dump(report, f, indent=1)
        f.write("\n")
    rc = 1 if any(l.startswith("FAIL") for l in lines) else 0
    return rc


def groups_check():
    """None when CI_GROUPS names every gate of a full replay once (its
    builds may come again, as what a group needs); else what is wrong."""
    want = {j.name for j in registry("full", replay=True) if j.name not in REPLAY_SKIP}
    builds = {d for j in registry("full", replay=True) for d in j.deps}
    seen = [n for g in CI_GROUPS.values() for n in g]
    dup = sorted({n for n in seen if seen.count(n) > 1})
    unknown = sorted(set(seen) - want)
    missing = sorted(want - set(seen) - builds)
    # (a gate that reuses another's work when it passed, `after`, records
    # nothing of its own for it: the two run in one group)
    apart = sorted(f"{j.name} after {a}" for j in registry("full", replay=True) for a in j.after
                   if not any(j.name in g and a in g for g in CI_GROUPS.values()))
    if dup or unknown or missing or apart:
        return f"twice {dup}, unknown {unknown}, in none {missing}, apart {apart}"
    return None


def store_begin(d):
    """A translation store, emptied, with its STORE.json: what it is made
    from (the commits of this repository and of the translator, and whether
    they had uncommitted changes)."""
    import shutil
    if os.path.isdir(d):
        shutil.rmtree(d)
    os.makedirs(d)
    info = subprocess.run(["bash", "-c", '. core/env.sh && printf "%s\\0%s\\0%s\\0%s\\0%s" '
                           '"$(git rev-parse HEAD)" "$(git status --porcelain | wc -l)" '
                           '"$(git -C "$LANG_SRC" rev-parse HEAD)" "$(git -C "$LANG_SRC" status --porcelain | wc -l)" '
                           '"$(sha256sum "$LANG_TRANSLATOR" ${LANG_TRANSLATOR_2:-} | cut -c1-16 | tr "\\n" " " | sed "s/ $//")"'],
                          cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.split("\0")
    sys.path.insert(0, os.path.join(ROOT, "core"))
    import tstore
    with open(os.path.join(d, "STORE.json"), "w") as f:
        json.dump({"oxlift": info[0], "oxlift_changes": int(info[1]), "translator": info[2],
                   "translator_changes": int(info[3]), "cir_rust": info[4], "inputs": tstore.inputs(ROOT),
                   "made": time.strftime("%Y-%m-%d %H:%M:%S")}, f, indent=1)
        f.write("\n")


def snapshot_env_again(G):
    """A resumed run's environment: the same snapshot (not rebuilt)."""
    script = f'''cd "{ROOT}"
. core/env.sh
export OXLIFT_TRANSLATOR="{G}/snap/translator" OXLIFT_RUNTIME="{G}/snap/runtime"
[ ! -e "{G}/snap/translator2" ] || export OXLIFT_TRANSLATOR_2="{G}/snap/translator2"
. core/env.sh
export OXLIFT_LIB {EXPORT}
env -0'''
    out = subprocess.run(["bash", "-c", script], stdout=subprocess.PIPE, check=True).stdout
    env = dict(x.split("=", 1) for x in out.decode().split("\0") if "=" in x)
    env["G"] = G
    return env


def stop():
    try:
        pid = int(open(LOCK).read().split()[0])
    except (OSError, ValueError, IndexError):
        sys.exit("gates.py: no run")
    try:
        os.kill(pid, signal.SIGTERM)
    except ProcessLookupError:
        sys.exit("gates.py: no run (the last one has ended)")
    print(f"gates.py: stopping run {pid}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("gates", nargs="*")
    ap.add_argument("--tier", choices=("smoke", "full"), default="full")
    ap.add_argument("--resume", metavar="STAMP")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--runs", type=int, default=11, help="bench: runs of each program (the median counts)")
    ap.add_argument("--cpu", type=int, default=2, help="bench: the core the runs are pinned to")
    ap.add_argument("--size", type=int, default=10, help="bench: speedtest1's --size")
    ap.add_argument("--no-app", action="store_true", help="bench: speedtest1 only, not the application")
    ap.add_argument("--pgo", action="store_true", help="bench: also speedtest1 with profile-guided optimization on both sides")
    ap.add_argument("--max-busy", type=float, default=1.0,
                    help="bench: the most cores other work may use (it waits for that, then refuses)")
    ap.add_argument("--wait", type=int, default=180, help="bench: seconds to wait for a quiet machine")
    ap.add_argument("--record", metavar="DIR", help="every job run, the translator's work kept in DIR (a store)")
    ap.add_argument("--replay", metavar="DIR", help="the translator's work taken from the store DIR, not run")
    ap.add_argument("--group", metavar="NAME", help="the gates of a CI group (CI_GROUPS), with what they need")
    ap.add_argument("--groups", action="store_true", help="the CI groups' names, checked to cover every replayed gate")
    ap.add_argument("--no-cache", action="store_true",
                    help="run every job, even one whose inputs passed before (its result is stored again)")
    a = ap.parse_args()
    if a.gates == ["stop"]:
        return stop()
    if a.gates == ["bench"]:
        return bench(a)
    if a.gates[:1] == ["timings"]:
        # core/gates.py timings [STAMP]: that run's (default the latest) units'
        # seconds into libs/sqlite/tests/timings.json (commit it: the shards' plan)
        G = os.path.join(GATES, a.gates[1]) if len(a.gates) > 1 else os.path.realpath(os.path.join(GATES, "latest"))
        n = timings_write(G)
        print(f"gates.py: {n} units' seconds from {G} into {os.path.relpath(TIMINGS, ROOT)}")
        return 0 if n else 1
    if a.groups:
        err = groups_check()
        if err:
            sys.exit(f"gates.py: CI_GROUPS: {err}")
        print(" ".join(CI_GROUPS))
        return 0
    if a.list:
        jobs = registry(a.tier)
        order = remaining(jobs)
        for j in sorted(jobs, key=lambda j: (-order[j.name], j.name)):
            print(f"{j.name:13} cores {j.cores}  mem {j.mem:4.1f} GB  expected {j.secs:5d}s  path {order[j.name]:5d}s"
                  f"  needs {','.join(j.deps) or '-'}")
        return 0
    return run(a)


if __name__ == "__main__":
    sys.exit(main())
