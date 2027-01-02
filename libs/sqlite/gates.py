"""SQLite's gates (core/gates.py reads them: docs/gates-design.md): its
jobs, the groups of its repository's CI, its sharded suites and
its benchmark. Every command runs at the repository's root with $G the
run's folder; JOBS is the job's cores."""
import os

# The gates' groups for the ox-sqlite repository's CI (docs/ci-gates.md):
# each a runner of its own (GitHub's public ubuntu-24.04: 4 cores, 16 GB),
# its gates and what they need run there by core/gates.py --group;
# packed by the times of a full run (about 15 minutes each at most, the
# crate's checks the longest). Every gate of the library is in one group
# (core/gates_test.py checks it).
CI_GROUPS = {
    "crate": ("crate", "api_ux", "api"),
    "rusqlite_api": ("rusqlite_api", "crt", "gates_test", "safe"),
    "no_unsafe": ("no_unsafe",),
    # (safe_ext reuses safe_fuzz's programs when it passed)
    "safe_ext": ("safe_fuzz", "safe_ext"),
    "safe_progs_a": ("safe_shell", "safe_speed") + tuple(f"safe_slt:{k}/10" for k in range(5)),
    "safe_progs_b": tuple(f"safe_slt:{k}/10" for k in range(5, 10)),
    "safe_api": tuple(f"safe_slt_api:{k}/4" for k in range(4)),
}
# the sharded suites: their work folders under the run (results/*.secs)
SHARD_WORK = {"safe_slt": "safe_progs/slt", "safe_slt_api": "safe_slt_api"}
# their units' seconds (core/gates.py timings --write), the shards packed by them
TIMINGS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "tests", "timings.json")
# what the run's environment exports for the jobs (lib.sh's names)
EXPORT = ("SLT_CHECKIN", "SQLITE_VERSION")
# the benchmark (D53): the build that makes its programs, and where they are
BENCH_BUILD = "safe_progs_build"
BENCH_PROGS = "safe_progs/speed"
# the application benchmark: its script and the build it reads (the
# crates, under the run's folder)
BENCH_APP = "libs/sqlite/suites/app.sh"
BENCH_APP_BUILD = "crate_translate"
BENCH_APP_CRATE = "crate"
# speedtest1 with profile-guided optimization on both sides (bench --pgo)
BENCH_PGO = "libs/sqlite/suites/pgo.sh"


def shard_units(env):
    """sqllogictest's test files (the sharded suites' units), with their sizes."""
    tree = os.path.join(env["WORK"], "sqlite", "slt", env["SLT_CHECKIN"][:10], "test")
    out = {}
    for d, _, fs in os.walk(tree):
        for f in fs:
            if f.endswith(".test"):
                full = os.path.join(d, f)
                out[os.path.relpath(full, tree)] = os.path.getsize(full)
    return out


def jobs(J, SMOKE, S, END):
    """SQLite's jobs (a safe build of SQLite takes about 4 GB)."""
    # (what a build's dependants read of it: the programs by their names)
    PROGS = ("progs", "progs.c", "progs.O2", "shell", "speed", "slt")
    CRATE_IN = ("libs/sqlite/tests/crate", "libs/sqlite/templates/crate", "LICENSE-MIT", "LICENSE-APACHE")
    SHARD_IN = ("libs/sqlite/tests/timings.json",)
    # (name, command, reserved cores, memory GB, expected s: measured under
    # load in the runs of 2026-12-16; jobs: the cores it is told to use)
    jobs = [
        # smoke's short forms: the safe programs and the crates translated and
        # checked by the compiler's front end (a safe build takes over 5 minutes)
        J("safe_check", "OXLIFT_CHECK_ONLY=1 PROGS_OUT=$G/safe_check ./oxlift run progs", 1, 4, 150,
          tiers=S, verdict=r"^== checked", inputs=("libs/sqlite/tests/progs",)),
        J("crate_check", "LIB_CRATE_OUT=$G/crate_check CRATE_CHECK_ONLY=1 ./oxlift crate", 1, 4, 160, tiers=S,
          inputs=CRATE_IN),
        # the friendliness report (D56) on smoke's checked crates
        J("api_ux_check", "UX_CRATE=$G/crate_check UX_OUT=$G/api_ux_check ./oxlift report api-ux --check", 2, 4, 60, tiers=S,
          deps=("crate_check",), verdict=END, inputs=("libs/sqlite/tests/crate",)),
        # one translation of SQLite for the shell, speedtest1 and sqllogictest
        # (./oxlift run progs); their tests after it
        J("safe_progs_build", "PROGS_OUT=$G/safe_progs ./oxlift run progs", 1, 4, 420, verdict=END,
          inputs=("libs/sqlite/tests/progs",), out="safe_progs", keep=PROGS),
        J("safe_shell", "SQLITE_OUT=$G/safe_progs/shell ./oxlift run shell", 1, 1, 10, jobs=2,
          deps=("safe_progs_build",), inputs=("libs/sqlite/tests/shell",)),
        J("safe_fuzz", "FUZZCHECK_OUT=$G/safe_fuzz FUZZCHECK_JOBS=$JOBS ./oxlift run fuzzcheck",
          1, 4, 290, jobs=2, check="== SAME", out="safe_fuzz", keep=("fuzzcheck", "fuzzcheck.c")),
        # the crate translated first: what reads it starts while its checks run
        J("crate_translate", "LIB_CRATE_OUT=$G/crate CRATE_TRANSLATE_ONLY=1 ./oxlift crate", 1, 4, 150,
          verdict=END, inputs=CRATE_IN, out="crate"),
        J("crate", "LOCKS_COUNTED=1 LIB_CRATE_OUT=$G/crate CRATE_REUSE=1 ./oxlift crate", 1, 4, 500, jobs=2,
          deps=("crate_translate",), inputs=CRATE_IN),
        # no `unsafe` in the crates or under them but what libs/sqlite/unsafe.txt
        # names, on every target
        J("no_unsafe", "NO_UNSAFE_BUILD=$G/no_unsafe core/no_unsafe.sh test && "
          "NO_UNSAFE_BUILD=$G/no_unsafe core/no_unsafe.sh check $G/crate", 1, 2, 240, jobs=4,
          deps=("crate_translate",), verdict=END, inputs=("libs/sqlite/unsafe.txt",)),
        J("safe_speed", "SPEED_PHASE=verify SPEED_REUSE=1 SPEED_OUT=$G/safe_progs/speed "
          "./oxlift run speed", 1, 1, 30, jobs=2, deps=("safe_progs_build",)),
        J("det", "DET_OUT=$G/det ./oxlift det", 4, 8, 250, tiers=("full",), inputs=CRATE_IN + ("libs/sqlite/tests/progs",)),
    ]
    # the long suites in shards with fixed names, `suite:k/N`: every
    # N-th file of the list largest first, so shards of about equal time, the
    # same on every machine and core count; each a job of its own of about 2
    # minutes on 2 cores, so the scheduler spreads them over what is free
    for name, n, secs in (("safe_slt", 10, 120),):
        build = "safe_progs"
        for k in range(n):
            jobs.append(J(f"{name}:{k}/{n}", f"SLT_OUT=$G/{build}/slt SLT_WORK=$G/{build}/slt/shard{k} "
                          f"SLT_FILES=$G/shards/{name}.{k}-of-{n}.txt SLT_REUSE=1 ./oxlift run slt", 2, 2, secs,
                          deps=(build + "_build",), inputs=SHARD_IN))
    jobs += [
        # after the crates: they read the crates this run made: $G/crate/ox-sqlite, $G/crate/ox-rusqlite
        J("api", "COV_CRATE=$G/crate/ox-sqlite COV_OUT=$G/api ./oxlift report api-coverage --check && "
          "FACTS_CRATE=$G/crate/ox-sqlite FACTS_OUT=$G/api_facts ./oxlift report api-facts --check", 1, 1, 5,
          deps=("crate_translate",), verdict=END, inputs=("libs/sqlite/tests/crate",)),
        J("api_ux", "UX_CRATE=$G/crate UX_OUT=$G/api_ux ./oxlift report api-ux --check", 2, 4, 60,
          deps=("crate_translate",), verdict=END, inputs=("libs/sqlite/tests/crate",)),
        J("rusqlite_api", "RAPI_CRATE=$G/crate/ox-rusqlite RAPI_OUT=$G/rusqlite_api ./oxlift report rusqlite-api --check", 1, 4, 245,
          deps=("crate_translate",), jobs=2, verdict=END, inputs=("libs/sqlite/tests/crate",)),
        J("safe_slt_api_build", "SLT_API_CRATE=$G/crate SLT_API_OUT=$G/safe_slt_api SLT_API_BUILD_ONLY=1 "
          "./oxlift run slt-api", 1, 4, 200, deps=("crate_translate",), verdict=END, inputs=("libs/sqlite/tests/slt_api",),
          out="safe_slt_api", keep=("target/release/safe_slt_api",)),
    ]
    for k in range(4):
        jobs.append(J(f"safe_slt_api:{k}/4", f"SLT_API_CRATE=$G/crate SLT_API_OUT=$G/safe_slt_api "
                      f"SLT_API_WORK=$G/safe_slt_api/shard{k} SLT_API_FILES=$G/shards/safe_slt_api.{k}-of-4.txt "
                      f"SLT_API_REUSE=1 ./oxlift run slt-api", 2, 2, 130, deps=("safe_slt_api_build",), verdict=END,
                      inputs=("libs/sqlite/tests/slt_api",) + SHARD_IN))
    jobs += [
        # (full: the five-mode fuzzcheck reuses safe_fuzz's programs when they passed)
        J("safe_ext", "SAFE_EXT_CRATE=$G/crate SAFE_EXT_OUT=$G/safe_ext "
          "SAFE_EXT_FUZZCHECK_DIR=$(grep -qs '^PASS' $G/safe_fuzz.result && echo $G/safe_fuzz) "
          "./oxlift run ext",
          4, 8, 440, deps=("crate_translate",), after=("safe_fuzz",), jobs=6, verdict=END, inputs=("libs/sqlite/tests/ext",)),
    ]
    return jobs
