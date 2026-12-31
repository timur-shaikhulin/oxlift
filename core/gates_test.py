#!/usr/bin/env python3
"""core/gates.py's own tests: the registry of each
tier, the queue's order, and the scheduler on fake jobs (short shell
commands): cores never oversubscribed, dependencies, reservation and
backfilling, timeouts and stopping that leave no process behind.
Run: python3 core/gates_test.py (in the tier smoke)."""

import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import gates  # noqa: E402

TICK = 0.05


def job(name, cmd, cores=1, secs=1, **kw):
    # every fake job notes its start and end (seconds) in its folder
    wrapped = f'echo "start $(date +%s.%N)" > "$G/{name}.t"; {cmd}; rc=$?; echo "end $(date +%s.%N)" >> "$G/{name}.t"; exit $rc'
    return gates.Job(name, wrapped, cores=cores, mem=0.1, secs=secs, **kw)


def times(G, name):
    with open(os.path.join(G, name + ".t")) as f:
        d = dict(line.split() for line in f)
    return float(d["start"]), float(d.get("end", "inf"))


class Scheduler(unittest.TestCase):
    G = None

    def tearDown(self):
        if self.G:
            shutil.rmtree(self.G, ignore_errors=True)

    def run_jobs(self, jobs, cores, stopping=None):
        self.G = tempfile.mkdtemp(prefix="gates-test-")
        env = dict(os.environ, G=self.G)
        return gates.schedule(jobs, self.G, env, cores, 100.0, stopping=stopping, tick=TICK, cwd=self.G,
                              say=lambda m: None)

    def test_cores_are_never_oversubscribed(self):
        jobs = [job(f"j{k}", "sleep 0.4", cores=2) for k in range(4)]
        done = self.run_jobs(jobs, cores=3)
        self.assertEqual(set(done.values()), {"pass"})
        spans = sorted(times(self.G, f"j{k}") for k in range(4))
        for (s1, e1), (s2, e2) in zip(spans, spans[1:]):
            self.assertLessEqual(e1, s2 + 0.05, "two 2-core jobs ran at once on 3 cores")

    def test_a_failed_dependency_skips_its_dependants(self):
        jobs = [job("a", "exit 1"), job("b", "true", deps=("a",)), job("c", "true", deps=("b",)), job("d", "true")]
        done = self.run_jobs(jobs, cores=4)
        self.assertEqual(done, {"a": "fail", "b": "skipped", "c": "skipped", "d": "pass"})
        with open(os.path.join(self.G, "b.result")) as f:
            self.assertIn("needs gate a to pass", f.read())

    def test_dependants_wait_for_their_dependency(self):
        jobs = [job("a", "sleep 0.3"), job("b", "true", deps=("a",))]
        self.run_jobs(jobs, cores=4)
        self.assertGreaterEqual(times(self.G, "b")[0], times(self.G, "a")[1] - 0.01)

    def test_a_large_job_is_not_starved_and_short_jobs_backfill(self):
        # On 4 cores: 'run' (2 cores, 0.6 s, first: a long job depends on it)
        # starts; 'big' (3 cores, next in order) does not fit and holds the
        # cores until 'run' ends; 'short' (1 core, 0.1 s) ends before that:
        # it backfills; 'long' (1 core, 1 s) would not: it waits
        jobs = [job("run", "sleep 0.6", cores=2, secs=0.6),
                job("after_run", "true", secs=10, deps=("run",)),
                job("big", "sleep 0.2", cores=3, secs=5),
                job("long", "sleep 0.2", cores=1, secs=1),
                job("short", "sleep 0.1", cores=1, secs=0.1)]
        done = self.run_jobs(jobs, cores=4)
        self.assertEqual(set(done.values()), {"pass"})
        run, big, longj, short = (times(self.G, n) for n in ("run", "big", "long", "short"))
        self.assertLess(short[0], run[1], "the short job did not backfill")
        self.assertGreaterEqual(big[0], run[1] - 0.05)
        self.assertGreaterEqual(longj[0], big[0] - 0.05, "the long job took a core the big job waited for")

    def test_a_timeout_kills_the_whole_process_group(self):
        mark = f"gates-test-{os.getpid()}-sleeper"
        jobs = [gates.Job("slow", f"bash -c 'exec -a {mark} sleep 30' & wait", cores=1, mem=0.1, secs=1, timeout=0.5)]
        done = self.run_jobs(jobs, cores=2)
        self.assertEqual(done, {"slow": "timeout"})
        time.sleep(0.2)
        left = subprocess.run(["pgrep", "-f", mark], stdout=subprocess.PIPE).stdout.decode().split()
        self.assertEqual(left, [], "a child of the timed-out job survived")

    def test_stopping_kills_running_jobs(self):
        mark = f"gates-test-{os.getpid()}-stopped"
        stopping = []
        threading.Timer(0.3, lambda: stopping.append("stop")).start()
        jobs = [gates.Job("a", f"bash -c 'exec -a {mark} sleep 30' & wait", cores=1, mem=0.1, secs=1),
                gates.Job("b", "sleep 30", cores=1, mem=0.1, secs=1, deps=("a",))]
        done = self.run_jobs(jobs, cores=2, stopping=stopping)
        self.assertEqual(done.get("a"), "stopped")
        self.assertNotIn("b", done)
        time.sleep(0.2)
        self.assertEqual(subprocess.run(["pgrep", "-f", mark], stdout=subprocess.PIPE).stdout.split(), [])

    def test_each_job_is_told_its_cores(self):
        jobs = [gates.Job("told", 'echo "$JOBS" > "$G/told.jobs"', cores=1, mem=0.1, secs=1, jobs=3)]
        self.run_jobs(jobs, cores=8)
        with open(os.path.join(self.G, "told.jobs")) as f:
            self.assertEqual(f.read().strip(), "3")


class Cache(unittest.TestCase):
    """A job whose key passed before is not run again; a build's kept
    outputs come back, hard links included; a changed input reruns it and
    what depends on it."""

    def setUp(self):
        self.root = tempfile.mkdtemp(prefix="gates-cache-test-")
        self.saved = gates.CACHE
        gates.CACHE = os.path.join(self.root, "cache")

    def tearDown(self):
        gates.CACHE = self.saved
        shutil.rmtree(self.root, ignore_errors=True)

    def run_once(self, n, salt):
        G = os.path.join(self.root, f"run{n}")
        os.makedirs(G)
        env = dict(os.environ, G=G)
        build = gates.Job("build", 'mkdir -p "$G/b" && echo built >> "$G/runs" && echo x > "$G/b/p" && '
                          'ln "$G/b/p" "$G/b/q" && echo "== built"', cores=1, mem=0.1, secs=1, out="b", keep=("p", "q"))
        test = gates.Job("test", 'test -f "$G/b/p" && echo tested >> "$G/runs" && echo "== 1 passed, 0 failed"',
                         cores=1, mem=0.1, secs=1, deps=("build",))
        for j in (build, test):
            j.key = f"{j.name}-{salt}"
        test.key += f"-{build.key}"
        done = gates.schedule([build, test], G, env, 2, 100.0, tick=TICK, cwd=G, say=lambda m: None, cache="rw")
        runs = open(os.path.join(G, "runs")).read().split() if os.path.exists(os.path.join(G, "runs")) else []
        return done, runs, G

    def test_a_second_run_runs_nothing_and_restores_the_build(self):
        done, runs, _ = self.run_once(1, "a")
        self.assertEqual((done, runs), ({"build": "pass", "test": "pass"}, ["built", "tested"]))
        done, runs, G = self.run_once(2, "a")
        self.assertEqual((done, runs), ({"build": "pass", "test": "pass"}, []))
        p, q = os.path.join(G, "b", "p"), os.path.join(G, "b", "q")
        self.assertEqual(os.stat(p).st_ino, os.stat(q).st_ino, "the hard link came back as a copy")
        with open(os.path.join(G, "test.result")) as f:
            self.assertIn("[cached: run1]", f.read())

    def test_a_changed_key_runs_again(self):
        self.run_once(1, "a")
        done, runs, _ = self.run_once(2, "b")
        self.assertEqual(runs, ["built", "tested"])

    def test_keys_follow_inputs_and_dependencies(self):
        G = os.path.join(self.root, "keys")
        os.makedirs(os.path.join(G, "snap"))
        env = dict(os.environ)
        a = gates.Job("a", "true", inputs=("lang/c/tests",))
        b = gates.Job("b", "true", deps=("a",))
        gates.cache_keys([a, b], G, env)
        ka, kb = a.key, b.key
        a2 = gates.Job("a", "true --changed", inputs=("lang/c/tests",))
        b2 = gates.Job("b", "true", deps=("a",))
        gates.cache_keys([a2, b2], G, env)
        self.assertNotEqual(ka, a2.key)
        self.assertNotEqual(kb, b2.key, "a dependant kept its key when its dependency changed")

    def test_keys_follow_the_librarys_scripts(self):
        G = os.path.join(self.root, "keys")
        lib = os.path.join(self.root, "libs", gates.LIB)
        os.makedirs(os.path.join(G, "snap"))
        for d in ("suites", "tests"):
            os.makedirs(os.path.join(lib, d))

        def key(path, text):
            with open(os.path.join(lib, path), "w") as f:
                f.write(text)
            j = gates.Job("a", "true")
            gates.cache_keys([j], G, dict(os.environ))
            return j.key
        root, gates.ROOT = gates.ROOT, self.root
        try:
            k = key("suites/ext.sh", "one test")
            self.assertEqual(k, key("suites/ext.sh", "one test"))
            self.assertNotEqual(k, key("suites/ext.sh", "every test"), "a job kept its key when a script changed")
            k = key("options", "-DA")
            self.assertNotEqual(k, key("options", "-DB"))
            k = key("tests/a.rs", "1")
            self.assertEqual(k, key("tests/a.rs", "2"), "a test the job does not declare changed its key")
        finally:
            gates.ROOT = root


class Scripts(unittest.TestCase):
    def test_every_script_compiles(self):
        # (platform_gates.py and others run only on GitHub's machines)
        # (no list from git: the image has the sources without their history)
        found = []
        for top in ("core", "lang", "libs", "docs"):
            for d, dirs, files in os.walk(os.path.join(gates.ROOT, top)):
                dirs[:] = [x for x in dirs if x not in ("target", "build", "__pycache__")]
                found += [os.path.join(d, f) for f in files if f.endswith(".py")]
        self.assertIn(os.path.join(gates.ROOT, "core", "platform_gates.py"), found)
        for path in found:
            with self.subTest(path), open(path, encoding="utf-8") as f:
                compile(f.read(), path, "exec")


class Registry(unittest.TestCase):
    def test_tiers(self):
        names = {t: {j.name for j in gates.registry(t)} for t in ("smoke", "full")}
        # (a library without gates.py: its crate job, in both tiers)
        both = {"lit", "gates_test", "confidential", "crt", "safe", "refusals", "examples"} | {f"{n}_crate" for n in gates.libraries() if not gates.lib_gates(n)}
        smoke_only = {"safe_check", "crate_check", "api_ux_check"}
        # (a place may name gates it cannot run: OXLIFT_SKIP_GATES)
        both -= set(os.environ.get("OXLIFT_SKIP_GATES", "").split())
        self.assertEqual(names["smoke"], both | smoke_only)
        self.assertTrue(both < names["full"])
        self.assertFalse(smoke_only & names["full"])
        for t in names:
            for j in gates.registry(t):
                for d in j.deps:
                    self.assertIn(d, names[t], f"{t}: {j.name} needs {d}, not in the tier")

    def test_full_keeps_every_check(self):
        cmd = {j.name: j.cmd for j in gates.registry("full")}
        # every shard of each sharded suite, k/N with the shard's own k
        for suite, n, var in (("safe_slt", 10, "SLT_FILES"), ("safe_slt_api", 4, "SLT_API_FILES")):
            for k in range(n):
                g = f"{suite}:{k}/{n}"
                self.assertIn(g, cmd)
                self.assertIn(f"{var}=$G/shards/{suite}.{k}-of-{n}.txt", cmd[g])
        for g in ("det", "safe_fuzz", "safe_ext", "crate", "rusqlite_api", "api", "api_ux",
                  "safe_speed", "safe_shell", "safe_progs_build", "safe_slt_api_build"):
            self.assertIn(g, cmd)
        # (D66: the reports on cir-rust's function bodies are gone with them)
        for g in ("records", "locals"):
            self.assertNotIn(g, cmd)
        # (D59: the gates of the removed mode stay gone)
        for g in ("sys", "progs_build", "shell", "fuzz", "speed", "tcl", "sys_ext", "sys_crate", "rusqlite"):
            self.assertNotIn(g, cmd)

    def test_packing_is_balanced_and_the_same_every_time(self):
        import random
        rnd = random.Random(7)
        times = {f"f{i:03}": rnd.choice([1, 2, 3, 50, 120]) * rnd.random() for i in range(300)}
        a, ta = gates.pack(times, 8)
        b, tb = gates.pack(dict(reversed(list(times.items()))), 8)
        self.assertEqual(a, b, "the packing depends on the units' order")
        self.assertEqual(sorted(u for sh in a for u in sh), sorted(times))
        self.assertLess(max(ta) / min(ta), 1.1)

    def test_unknown_units_are_timed_by_their_size(self):
        t = gates.unit_times("s", {"a": 100, "b": 300}, {"s": {"a": 2.0}})
        self.assertEqual(t, {"a": 2.0, "b": 6.0})

    def test_shards_have_file_names(self):
        self.assertEqual(gates.file_name("safe_slt:3/10"), "safe_slt.3-of-10")
        self.assertEqual(gates.file_name("crate"), "crate")

    def test_the_order_is_the_longest_path_first(self):
        jobs = [gates.Job("a", "", secs=10), gates.Job("b", "", secs=5, deps=("a",)), gates.Job("c", "", secs=12)]
        self.assertEqual(gates.remaining(jobs), {"a": 15, "b": 5, "c": 12})


class Bench(unittest.TestCase):
    def test_the_gates_check_results_only(self):
        # (D53: the times are gates.py bench's, alone on the machine)
        for tier in ("smoke", "full"):
            for j in gates.registry(tier):
                if "oxlift run speed" in j.cmd:
                    self.assertIn("SPEED_PHASE=verify", j.cmd, j.name)

    def test_median(self):
        self.assertEqual(gates.median([3, 1, 2]), 2)
        self.assertEqual(gates.median([4, 1, 2, 3]), 2.5)

    def test_busy_cores_is_within_the_machine(self):
        b = gates.busy_cores(0.2)
        self.assertTrue(0 <= b <= (os.cpu_count() or 1) + 0.01, b)


if __name__ == "__main__":
    unittest.main()
