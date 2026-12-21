#!/usr/bin/env python3
"""rustc under a shared memory budget (cargo's RUSTC_WRAPPER, set by
core/env.sh). Tests use the whole machine at once: every job starts, the
CPU is shared; a large compilation (a translation of SQLite: 2 to 5 GB) first takes its estimated memory from one budget shared by all
processes of the user, and waits while it does not fit, so builds never run
the machine out of memory (the kernel would kill one). Small compilations
take nothing. Benchmarks time alone anyway (core/gates.py bench).

Estimate: the crate's Rust source (the .rs files under its root file's
folder) times GB_PER_MB (0.2 for a crate that forbids unsafe code: safe
mode; 0.15 otherwise), at least 1 GB; below 1 GB of estimate, no budget.
Budget: OXLIFT_MEM_GB, else the machine's memory less 3 GB. The holders are
files in OXLIFT_MEM_DIR (default /tmp/oxlift-mem-$USER): `PID GB`, pruned
when their process is gone.
Usage (by cargo): rustc_mem.py RUSTC ARGS..."""
import fcntl
import os
import sys
import time

SAFE_GB_PER_MB, SYS_GB_PER_MB = 0.2, 0.15


def estimate(args):
    roots = [a for a in args if a.endswith(".rs") and not a.startswith("-") and os.path.isfile(a)]
    if not roots:
        return 0.0
    root = roots[0]
    size = 0
    for d, _, fs in os.walk(os.path.dirname(os.path.abspath(root))):
        size += sum(os.path.getsize(os.path.join(d, f)) for f in fs if f.endswith(".rs"))
    mb = size / (1 << 20)
    with open(root, errors="replace") as f:
        safe = "forbid(unsafe_code)" in f.read(4096)
    return mb * (SAFE_GB_PER_MB if safe else SYS_GB_PER_MB)


def budget():
    if os.environ.get("OXLIFT_MEM_GB"):
        return float(os.environ["OXLIFT_MEM_GB"])
    with open("/proc/meminfo") as f:
        total = next(int(l.split()[1]) for l in f if l.startswith("MemTotal:")) / (1 << 20)
    return max(1.0, total - 3)


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def hold(gb):
    """Wait until gb fits in the budget; record this process as a holder."""
    d = os.environ.get("OXLIFT_MEM_DIR") or f"/tmp/oxlift-mem-{os.environ.get('USER', 'user')}"
    os.makedirs(d, exist_ok=True)
    cap = budget()
    gb = min(gb, cap)                    # (larger than the machine: alone)
    me = os.path.join(d, str(os.getpid()))
    waited = False
    while True:
        with open(os.path.join(d, "lock"), "w") as lk:
            fcntl.flock(lk, fcntl.LOCK_EX)
            used = 0.0
            for n in os.listdir(d):
                if not n.isdigit():
                    continue
                p = os.path.join(d, n)
                try:
                    pid, g = open(p).read().split()
                except (OSError, ValueError):
                    continue
                if alive(int(pid)):
                    used += float(g)
                else:
                    os.remove(p)
            if used + gb <= cap or used == 0:
                with open(me, "w") as f:
                    f.write(f"{os.getpid()} {gb:.1f}\n")
                return me
        if not waited:
            print(f"rustc_mem: waiting for {gb:.1f} GB of {cap:.1f} GB (used {used:.1f})", file=sys.stderr, flush=True)
            waited = True
        time.sleep(1)


def main():
    rustc, args = sys.argv[1], sys.argv[2:]
    gb = estimate(args)
    if gb < 1:
        os.execv(rustc, [rustc] + args)
    me = hold(max(gb, 1.0))
    try:
        # (rustc a child, this process the holder while it runs)
        import subprocess
        sys.exit(subprocess.call([rustc] + args))
    finally:
        try:
            os.remove(me)
        except OSError:
            pass


if __name__ == "__main__":
    main()
