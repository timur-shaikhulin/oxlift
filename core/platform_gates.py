#!/usr/bin/env python3
"""Cross-platform shipped-crate gate runner (Linux x86-64, Linux ARM64,
macOS ARM64, Windows x86-64). Stdlib-only Python 3.

Subcommands (run from the ox-sqlite repository root):
  crate                        no-C, no-unsafe, no-crate::, deps, tests,
                               examples, ox-rusqlite feature matrix,
                               cargo package --list, cargo doc, OTHER_TARGET
  msrv                         verify rust-version = "1.93.0" and cargo test --release
  rusqlite-api                 run rusqlite's extracted test suite against ox-rusqlite
  musl                         this machine's Linux with musl instead of glibc:
                               the tests, then those of byte_range_locks
  safe-ext                     mp-wal-crash + C recovery, c-interop, dbfuzz-api, oom-ioerr
  slt --shard K --total N      run shard K/N of safe_slt_api (sqllogictest)
"""

import argparse
import concurrent.futures
import difflib
import os
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
import zipfile

REPO_ROOT = pathlib.Path.cwd().resolve()
# platform/ (core/library.sh) holds this script, toolchain.lock and the
# library's files; the crates are in crates/; the data is fetched by
# data.lock's lines (NAME URL SUM) and checked
PLATFORM_DIR = REPO_ROOT / "platform"
CRATES_ROOT = REPO_ROOT / "crates"


def lib_path(*parts):
    """A file of the library's data (its options, suites, tests)."""
    return PLATFORM_DIR.joinpath(*parts)


def fetched(name):
    """The dataset NAME of data.lock, fetched once into build/platform-data
    and checked against its sum; its path."""
    import hashlib
    import urllib.request
    for line in (PLATFORM_DIR / "data.lock").read_text(encoding="utf-8").splitlines():
        f = line.split()
        if len(f) == 3 and f[0] == name:
            url, (kind, _, want) = f[1], f[2].partition(":")
            break
    else:
        raise FileNotFoundError(f"platform/data.lock has no {name}")
    d = REPO_ROOT / "build" / "platform-data"
    d.mkdir(parents=True, exist_ok=True)
    path = d / url.rsplit("/", 1)[1]
    def digest():
        h = hashlib.new({"sha3-256": "sha3_256", "sha256": "sha256"}[kind])
        with path.open("rb") as fh:
            for block in iter(lambda: fh.read(1 << 20), b""):
                h.update(block)
        return h.hexdigest()
    if not (path.is_file() and digest() == want):
        for attempt in range(4):
            try:
                req = urllib.request.Request(url, headers={"User-Agent": "oxlift-platform-checks"})
                with urllib.request.urlopen(req, timeout=120) as r, path.open("wb") as out:
                    shutil.copyfileobj(r, out, length=1 << 20)
                break
            except OSError as e:
                if attempt == 3:
                    raise
                print(f"fetch {name}: {e}; again", flush=True)
                import time
                time.sleep(10 * (attempt + 1))
        got = digest()
        if got != want:
            raise RuntimeError(f"{name}: {url} has the {kind} sum {got}, and data.lock names {want}")
    return path


def _read_lock(key, default):
    lock_path = PLATFORM_DIR / "toolchain.lock"
    if not lock_path.is_file():
        return default
    for line in lock_path.read_text(encoding="utf-8").splitlines():
        m = re.match(rf"^{re.escape(key)}=([^\s#]+)", line)
        if m:
            return m.group(1).strip('"')
    return default


OTHER_TARGET = _read_lock("OTHER_TARGET", "i686-unknown-linux-gnu")
EXPECTED_MSRV = _read_lock("RUST_MIN_VERSION", "1.93.0")
CRT_FILES = ("mod.rs", "c.rs", "fmt.rs", "linux_abi.rs", "objects.rs", "ops.rs", "posix.rs", "zone.rs")
SAFE_DEPS = {
    "ox-sqlite": ({"jiff-tzdb"}, {"nix", "file-guard"}),
    "ox-rusqlite": (
        {"ox-sqlite"},
        {
            "fallible-iterator",
            "fallible-streaming-iterator",
            "bitflags",
            "chrono",
            "time",
            "jiff",
            "uuid",
            "url",
            "serde_json",
            "csv",
        },
    ),
}
RUSQLITE_FEATURES = ("i128_blob", "uuid", "url", "serde_json", "chrono", "time", "jiff", "csvtab")


def run(cmd, cwd=None, env=None, check=True, capture=False, timeout=None):
    shown = " ".join(str(x) for x in cmd)
    print(f"+ {shown}" + (f"  [cwd={cwd}]" if cwd else ""), flush=True)
    return subprocess.run(
        [str(x) for x in cmd],
        cwd=str(cwd) if cwd else None,
        env=env,
        check=check,
        capture_output=capture,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def strip_comments_and_strings(s):
    res, i, n = [], 0, len(s)
    while i < n:
        c = s[i]
        if s.startswith("//", i):
            j = s.find("\n", i)
            i = n if j < 0 else j
            res.append(" ")
        elif s.startswith("/*", i):
            d, j = 1, i + 2
            while j < n and d:
                if s.startswith("/*", j):
                    d, j = d + 1, j + 2
                elif s.startswith("*/", j):
                    d, j = d - 1, j + 2
                else:
                    j += 1
            i = j
            res.append(" ")
        elif c == '"' or (
            s[i : i + 2] in ('b"', 'c"') and (i == 0 or not (s[i - 1].isalnum() or s[i - 1] == "_"))
        ):
            j = i + (2 if c != '"' else 1)
            while j < n and s[j] != '"':
                j += 2 if s[j] == "\\" else 1
            i = j + 1
            res.append(" ")
        elif s[i : i + 2] in ('r"', "r#") or s[i : i + 3] in ('br"', "br#", 'cr"', "cr#"):
            m = re.match(r'(?:b|c)?r(#*)"', s[i:])
            if m and (i == 0 or not (s[i - 1].isalnum() or s[i - 1] == "_")):
                hashes = m.group(1)
                j = s.find('"' + hashes, i + m.end())
                i = n if j < 0 else j + 1 + len(hashes)
                res.append(" ")
            else:
                res.append(c)
                i += 1
        elif c == "'" and i + 1 < n and (s[i + 1] == "\\" or (i + 2 < n and s[i + 2] == "'")):
            j = (s.find("'", i + 3) + 1) if s[i + 1] == "\\" else (i + 3)
            i = j
            res.append(" ")
        else:
            res.append(c)
            i += 1
    return "".join(res)


def manifest_deps(text):
    m = tomllib.loads(text)
    tables = [m] + list(m.get("target", {}).values())
    out = set()
    for t in tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for name, spec in t.get(kind, {}).items():
                out.add(spec.get("package", name) if isinstance(spec, dict) else name)
    return out


def check_no_c_no_unsafe_deps(pkg):
    d = CRATES_ROOT / pkg
    src = d / "src"
    csrc = [
        str(p.relative_to(d))
        for p in sorted(src.rglob("*"))
        if p.is_file() and p.suffix in (".c", ".h", ".cpp")
    ]
    if csrc:
        raise AssertionError(f"{pkg}: C sources found under src/: {csrc}")
    manifest_text = (d / "Cargo.toml").read_text(encoding="utf-8")
    if re.search(r"^cc\s*=", manifest_text, re.M):
        raise AssertionError(f"{pkg}: Cargo.toml declares cc")
    path_lines = [ln.strip() for ln in manifest_text.splitlines() if "path = " in ln]
    if pkg == "ox-sqlite":
        if path_lines:
            raise AssertionError(f"{pkg}: unexpected path deps: {path_lines}")
    else:
        if len(path_lines) != 1 or not re.fullmatch(
            r'ox-sqlite\s*=\s*\{\s*version\s*=\s*"=[0-9.]+"\s*,\s*path\s*=\s*"\.\./ox-sqlite"\s*\}',
            path_lines[0],
        ):
            raise AssertionError(f"{pkg}: unexpected path deps: {path_lines}")

    lib_rs = (src / "lib.rs").read_text(encoding="utf-8")
    if not re.search(r"^#!\[forbid\(unsafe_code\)\]$", lib_rs, re.M):
        raise AssertionError(f"{pkg}: src/lib.rs missing #![forbid(unsafe_code)]")

    crt_dir = src / "crt"
    if pkg == "ox-sqlite":
        actual = sorted(p.name for p in crt_dir.iterdir() if p.is_file())
        if actual != sorted(CRT_FILES):
            raise AssertionError(f"ox-sqlite: src/crt files {actual} != {sorted(CRT_FILES)}")

    rs_files = []
    for top in ("src", "tests"):
        td = d / top
        if td.is_dir():
            for p in sorted(td.rglob("*.rs")):
                if "target" not in p.parts:
                    rs_files.append(p)
    build_rs = d / "build.rs"
    if build_rs.is_file():
        rs_files.append(build_rs)

    for p in rs_files:
        rel = p.relative_to(d).as_posix()
        cleaned = strip_comments_and_strings(p.read_text(encoding="utf-8"))
        m = re.search(r"\b(allow|warn|deny|expect)\s*\(\s*unsafe_code\b", cleaned)
        if m:
            raise AssertionError(f"{pkg}/{rel}: {m.group(0)} under forbid(unsafe_code)")
        if re.search(r"\bunsafe\b", cleaned):
            raise AssertionError(f"{pkg}/{rel}: contains keyword unsafe")
        if pkg == "ox-sqlite" and rel.startswith("src/crt/") and rel != "src/crt/mod.rs":
            if "crate::" in cleaned:
                raise AssertionError(f"{pkg}/{rel}: contains crate::")

    required, optional = SAFE_DEPS[pkg]
    deps = manifest_deps(manifest_text)
    missing = required - deps
    extra = deps - required - optional
    if missing or extra:
        raise AssertionError(f"{pkg}: deps mismatch missing={sorted(missing)} extra={sorted(extra)}")
    print(f"pass {pkg}: no C, no unsafe ({len(rs_files)} Rust files), no crate::, deps={sorted(deps)}", flush=True)


def cmd_crate(_args):
    for pkg in ("ox-sqlite", "ox-rusqlite"):
        check_no_c_no_unsafe_deps(pkg)

    # 1. cargo test --release + examples; a warning in our crates is an error,
    # also in what is only this platform's
    deny = {**os.environ, "RUSTFLAGS": "-Dwarnings"}
    for pkg in ("ox-sqlite", "ox-rusqlite"):
        d = CRATES_ROOT / pkg
        run(["cargo", "test", "--release", "--no-fail-fast"], cwd=d, env=deny)
        if os.name == "nt":
            # (its locks are others then, and a locked file can be copied, which
            # some of the tests do; for Linux the gate `crate` has it)
            run(["cargo", "test", "--release", "--no-fail-fast", "--features", "byte_range_locks"], cwd=d, env=deny)
        examples_dir = d / "examples"
        if examples_dir.is_dir():
            for ex in sorted(examples_dir.glob("*.rs")):
                run(["cargo", "run", "--release", "--quiet", "--example", ex.stem], cwd=d, env=deny)
        print(f"pass {pkg}: tests and examples", flush=True)

    # 2. ox-rusqlite feature matrix
    with tempfile.TemporaryDirectory(prefix="ox-feat-") as td:
        env = os.environ.copy()
        env["CARGO_TARGET_DIR"] = td
        env["CARGO_PROFILE_DEV_OPT_LEVEL"] = "0"
        env["CARGO_PROFILE_DEV_DEBUG"] = "0"
        env["CARGO_PROFILE_DEV_INCREMENTAL"] = "false"
        rusq = CRATES_ROOT / "ox-rusqlite"
        # (debug builds, on the 2 MB a test's thread has: no RUST_MIN_STACK, ox-sqlite#67)
        env.pop("RUST_MIN_STACK", None)
        run(["cargo", "test", "--no-default-features", "--test", "features", "--test", "stack", "--quiet"], cwd=rusq, env=env)
        for feat in RUSQLITE_FEATURES:
            run(["cargo", "test", "--features", feat, "--test", "features", "--quiet"], cwd=rusq, env=env)
        # (every test: most of assign.rs, tables.rs and others need a feature)
        run(
            ["cargo", "test", "--release", "--all-features", "--quiet"],
            cwd=rusq,
            env=env,
        )
    print(f"pass ox-rusqlite: feature_matrix ({len(RUSQLITE_FEATURES) + 2} configurations)", flush=True)

    # 3. cargo package --list, cargo doc, OTHER_TARGET refusal
    with tempfile.TemporaryDirectory(prefix="ox-pkg-") as td:
        doc_target = pathlib.Path(td) / "doc-target"
        other_target = pathlib.Path(td) / "other-target"
        for pkg in ("ox-sqlite", "ox-rusqlite"):
            d = CRATES_ROOT / pkg
            manifest = tomllib.loads((d / "Cargo.toml").read_text(encoding="utf-8"))
            lic = manifest["package"].get("license")
            if lic != "MIT OR Apache-2.0":
                raise AssertionError(f"{pkg}: unexpected license {lic!r}")

            r = run(["cargo", "package", "--list", "--allow-dirty"], cwd=d, capture=True)
            listed = {ln.strip().replace("\\", "/") for ln in r.stdout.splitlines() if ln.strip()}
            # (the README: the package's own, or the repository's file the
            # manifest names, which Cargo packs under its own name)
            readme = pathlib.PurePosixPath(manifest["package"].get("readme", "README.md")).name
            need = {"LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "NOTICE-SQLITE", readme, "src/lib.rs"}
            if pkg == "ox-sqlite":
                need.add("src/api_consts.rs")
                need.update(f"src/crt/{f}" for f in CRT_FILES)
            missing = sorted(need - listed)
            if missing:
                raise AssertionError(f"{pkg}: cargo package --list missing {missing}")
            print(f"pass {pkg}: package & license ({len(listed)} files)", flush=True)

            env_doc = os.environ.copy()
            env_doc["CARGO_TARGET_DIR"] = str(doc_target)
            run(["cargo", "doc", "--no-deps", "--quiet"], cwd=d, env=env_doc)
            idx_html = doc_target / "doc" / pkg.replace("-", "_") / "index.html"
            if not idx_html.is_file():
                raise AssertionError(f"{pkg}: missing rustdoc {idx_html}")
            # (the crate's first screen, not an empty page: its fixed words)
            if "translated to Rust by a program" not in " ".join(idx_html.read_text(encoding="utf-8", errors="replace").split()):
                raise AssertionError(f"{pkg}: rustdoc's front page does not say what the crate is")
            print(f"pass {pkg}: documentation", flush=True)

            env_other = os.environ.copy()
            env_other["CARGO_TARGET_DIR"] = str(other_target)
            ro = run(
                ["cargo", "check", "--lib", "--quiet", "--target", OTHER_TARGET],
                cwd=d,
                env=env_other,
                check=False,
                capture=True,
            )
            combined = ro.stdout + ro.stderr
            if ro.returncode == 0 or "it cannot be built for another target" not in combined:
                raise AssertionError(
                    f"{pkg}: OTHER_TARGET={OTHER_TARGET} rc={ro.returncode}, output={combined[-500:]}"
                )
            print(f"pass {pkg}: refuses unsupported target {OTHER_TARGET}", flush=True)


def cmd_msrv(_args):
    ver = run(["rustc", "--version"], capture=True).stdout.strip()
    print(f"MSRV toolchain: {ver}", flush=True)
    for pkg in ("ox-sqlite", "ox-rusqlite"):
        d = CRATES_ROOT / pkg
        manifest = tomllib.loads((d / "Cargo.toml").read_text(encoding="utf-8"))
        rv = manifest["package"].get("rust-version")
        if rv != EXPECTED_MSRV:
            raise AssertionError(f"{pkg}: rust-version={rv!r}, expected {EXPECTED_MSRV!r}")
        run(["cargo", "test", "--release", "--no-fail-fast"], cwd=d)
        print(f"pass {pkg}: MSRV {rv} tests", flush=True)


def cmd_musl(_args):
    """The crates' tests as static programs (Alpine's C library)."""
    target = f"{platform.machine()}-unknown-linux-musl"
    # (cargo test of a target the toolchain has no std for says so)
    for pkg in ("ox-sqlite", "ox-rusqlite"):
        d = CRATES_ROOT / pkg
        run(["cargo", "test", "--release", "--no-fail-fast", "--target", target], cwd=d)
        run(["cargo", "test", "--release", "--no-fail-fast", "--target", target, "--features", "byte_range_locks"], cwd=d)
        print(f"pass {pkg}: tests on {target}", flush=True)


def cmd_rusqlite_api(_args):
    archive = fetched("rusqlite")
    script = lib_path("suites", "rusqlite_api.py")
    lock_file = lib_path("tests", "crate", "sqlite3", "rusqlite-api.txt")

    with tempfile.TemporaryDirectory(prefix="ox-rapi-") as td:
        td_path = pathlib.Path(td)
        with tarfile.open(archive, "r:gz") as tf:
            tf.extractall(td_path)
        extracted = [p for p in td_path.iterdir() if p.is_dir() and p.name.startswith("rusqlite-")]
        if not extracted:
            raise RuntimeError(f"failed to locate extracted rusqlite dir in {td_path}")
        src_dir = extracted[0]
        out_dir = td_path / "out"
        env = os.environ.copy()
        env["CARGO_OFFLINE"] = ""
        run([sys.executable, script, src_dir, CRATES_ROOT / "ox-rusqlite", out_dir], env=env)

        report_text = (out_dir / "report.md").read_text(encoding="utf-8")
        print(report_text.split("## What the failures need")[0].strip(), flush=True)

        got_lines = (out_dir / "lock.txt").read_text(encoding="utf-8").splitlines()
        want_lines = lock_file.read_text(encoding="utf-8").splitlines()
        got_map = {}
        for ln in got_lines:
            name, _, rest = ln.partition(" ")
            got_map[name] = rest
        n_pass = sum(1 for v in got_map.values() if v == "pass")
        n_fail = sum(1 for v in got_map.values() if v.startswith("fail"))
        if n_fail != 0:
            fails = [ln for ln in got_lines if " fail" in ln][:20]
            raise AssertionError(f"rusqlite_api: {n_fail} failures:\n" + "\n".join(fails))
        if n_pass < 300:
            raise AssertionError(f"rusqlite_api: unexpectedly low pass count {n_pass}")

        if os.name != "nt":
            if got_lines != want_lines:
                diff = "\n".join(
                    difflib.unified_diff(want_lines, got_lines, fromfile=str(lock_file), tofile="lock.txt", lineterm="")
                )
                raise AssertionError(f"rusqlite_api lock mismatch:\n{diff[:4000]}")
            print(f"pass rusqlite_api: exact lock match ({n_pass} pass, 0 fail)", flush=True)
        else:
            missing = []
            for ln in want_lines:
                name, _, rest = ln.partition(" ")
                if rest == "pass":
                    gv = got_map.get(name, "<missing>")
                    if gv != "pass" and gv != "n/a: not built with the features":
                        missing.append(f"{name}: expected pass (or cfg(unix) n/a), got {gv!r}")
            if missing:
                raise AssertionError("rusqlite_api Windows mismatch:\n" + "\n".join(missing[:20]))
            print(f"pass rusqlite_api (Windows): {n_pass} pass, 0 fail (all Unix-pass tests matched or cfg(unix) n/a)", flush=True)


def load_sqlite_options(windows):
    opts_file = lib_path("options")
    out = []
    for raw in opts_file.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if windows and (
            line.startswith("-DHAVE_USLEEP")
            or line == "-D_POSIX_THREAD_SAFE_FUNCTIONS"
            or line == "-DHAVE_LOCALTIME_R"
            or line.startswith("-DSQLITE_DEFAULT_UNIX_VFS=")
        ):
            continue
        out.append(line)
    return out


def _filter_compiler_opts(cc_name, opts):
    if "clang" in cc_name.lower():
        return list(opts)
    return [o for o in opts if not o.startswith("-fgnuc-version=")]


def compile_c_sqlite_shell(amalg_dir, out_bin, opts):
    srcs = [str(amalg_dir / "sqlite3.c"), str(amalg_dir / "shell.c")]
    if os.name != "nt":
        cc = shutil.which("clang") or shutil.which("cc") or shutil.which("gcc")
        if not cc:
            raise RuntimeError("no C compiler (clang/cc/gcc) found on PATH")
        cc_opts = _filter_compiler_opts(os.path.basename(cc), opts)
        cmd = [cc, "-O2", "-w", f"-I{amalg_dir}"] + cc_opts + srcs + ["-lpthread", "-ldl", "-lm", "-o", str(out_bin)]
        run(cmd)
        return out_bin

    # Windows: prefer MinGW gcc, then clang, then MSVC cl.exe via vswhere+vcvars64.
    gcc = shutil.which("gcc")
    if gcc:
        gcc_opts = _filter_compiler_opts(os.path.basename(gcc), opts)
        cmd = [gcc, "-O2", "-w", f"-I{amalg_dir}"] + gcc_opts + srcs + ["-o", str(out_bin)]
        run(cmd)
        return out_bin
    clang = shutil.which("clang")
    if clang:
        cmd = [clang, "-O2", "-w", f"-I{amalg_dir}"] + opts + srcs + ["-o", str(out_bin)]
        run(cmd)
        return out_bin

    # Fallback: MSVC cl.exe via vswhere
    vswhere = pathlib.Path(r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe")
    if vswhere.is_file():
        r = run(
            [
                str(vswhere),
                "-latest",
                "-products",
                "*",
                "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                "-property",
                "installationPath",
            ],
            capture=True,
        )
        vs_path = r.stdout.strip()
        if vs_path:
            vcvars = pathlib.Path(vs_path) / "VC" / "Auxiliary" / "Build" / "vcvars64.bat"
            cl_opts = " ".join(o.replace("-D", "/D", 1) for o in opts if o.startswith("-D"))
            bat = (
                f'call "{vcvars}" >nul && '
                f'cl /nologo /O2 /W0 /I"{amalg_dir}" {cl_opts} '
                f'"{amalg_dir / "sqlite3.c"}" "{amalg_dir / "shell.c"}" '
                f'/Fe:"{out_bin}" /Fo:"{out_bin.parent}\\"'
            )
            run(["cmd", "/C", bat])
            return out_bin
    raise RuntimeError("no C compiler (gcc/clang/MSVC cl.exe) found on Windows")


def cmd_safe_ext(_args):
    amalg_zip, src_zip = fetched("sqlite-amalgamation"), fetched("sqlite-src")

    with tempfile.TemporaryDirectory(prefix="ox-ext-") as td:
        td_path = pathlib.Path(td)
        amalg_dir = td_path / "amalg"
        corpus_dir = td_path / "corpus"
        amalg_dir.mkdir()
        corpus_dir.mkdir()

        with zipfile.ZipFile(amalg_zip) as zf:
            for info in zf.infolist():
                base = pathlib.PurePosixPath(info.filename).name
                if base in ("sqlite3.c", "sqlite3.h", "shell.c"):
                    (amalg_dir / base).write_bytes(zf.read(info))

        corpus_files = []
        with zipfile.ZipFile(src_zip) as zf:
            for info in zf.infolist():
                p = pathlib.PurePosixPath(info.filename)
                if len(p.parts) >= 2 and p.parts[-2] == "test" and (
                    (p.name.startswith("fuzzdata") and p.name.endswith(".db"))
                    or p.name == "dbfuzz2-seed1.db"
                ):
                    dst = corpus_dir / p.name
                    dst.write_bytes(zf.read(info))
                    corpus_files.append(dst)
        corpus_files.sort()
        if not corpus_files:
            raise RuntimeError("no fuzzdata/dbfuzz2 corpus files extracted")

        cshell_name = "sqlite3.exe" if os.name == "nt" else "sqlite3.c"
        cshell = td_path / "bin" / cshell_name
        cshell.parent.mkdir(parents=True)
        opts = load_sqlite_options(windows=(os.name == "nt"))
        # (with SQLite's own file access, `unix`, as programs have it)
        opts = [o for o in opts if not o.startswith("-DSQLITE_DEFAULT_UNIX_VFS=")]
        compile_c_sqlite_shell(amalg_dir, cshell, opts)

        runner_dir = td_path / "runner"
        shutil.copytree(lib_path("tests", "ext"), runner_dir)
        cargo_toml = runner_dir / "Cargo.toml"
        cargo_toml.write_text(
            cargo_toml.read_text(encoding="utf-8").replace("@CRATE_PATH@", CRATES_ROOT.as_posix()),
            encoding="utf-8",
        )
        run(["cargo", "build", "--release", "--manifest-path", runner_dir / "Cargo.toml"])
        safe_ext_bin = runner_dir / "target" / "release" / ("safe_ext.exe" if os.name == "nt" else "safe_ext")

        # 1. mp-wal-crash + C recovery checks
        mp_dir = td_path / "mp_wal_crash"
        run([safe_ext_bin, "mp-wal-crash", "--dir", mp_dir])
        expected = (mp_dir / "crash_count.txt").read_text(encoding="utf-8").strip()
        r_crash = run(
            [cshell, "-batch", "-noheader", mp_dir / "crash.db", "PRAGMA integrity_check; SELECT count(*) FROM c;"],
            capture=True,
        )
        got_crash = r_crash.stdout.replace("\r\n", "\n").strip()
        if got_crash != f"ok\n{expected}":
            raise AssertionError(f"mp_wal_crash C parity mismatch: got {got_crash!r}, expected {'ok\\n' + expected!r}")
        # (on Linux C is kept out of a file of ours by a folder in the place of
        # its journal, also after a crash. As the README says: an empty folder
        # goes; else the journal in it takes its place, or that of the link to it)
        guard = mp_dir / "crash_raw_c.db-journal"
        if guard.is_dir():
            journals = [j.rename(mp_dir / "crash_raw_c.db-hot") for j in list(guard.iterdir())]
            if guard.is_symlink():
                guard.unlink()
            else:
                guard.rmdir()
            for journal in journals:
                journal.rename(guard)
        r_raw = run(
            [
                cshell,
                "-batch",
                "-noheader",
                mp_dir / "crash_raw_c.db",
                "PRAGMA integrity_check; SELECT count(*), min(seq), max(seq), count(*) = max(seq) FROM c WHERE round = 1;",
            ],
            capture=True,
        )
        raw_out = r_raw.stdout.replace("\r\n", "\n").strip()
        lines = raw_out.splitlines()
        if "ok" not in lines or not any(re.fullmatch(r"\d+\|1\|\d+\|1", ln) for ln in lines):
            raise AssertionError(f"mp_wal_crash C raw WAL recovery mismatch: {raw_out!r}")
        print(f"pass safe_ext mp_wal_crash (crash_rows={expected}, C recovery ok)", flush=True)

        # 2. c-interop
        run([safe_ext_bin, "c-interop", "--dir", td_path / "c_interop", "--c-shell", cshell])
        print("pass safe_ext c_interop", flush=True)
        run([safe_ext_bin, "c-beside", "--dir", td_path / "c_beside", "--c-shell", cshell])
        if sys.platform in ("linux", "win32"):
            run(["cargo", "build", "--release", "--features", "byte_range_locks", "--manifest-path", runner_dir / "Cargo.toml"])
            run([safe_ext_bin, "c-beside", "--dir", td_path / "c_beside_fcntl", "--c-shell", cshell])
        print("pass safe_ext c_beside", flush=True)

        # 3. dbfuzz-api
        run([safe_ext_bin, "dbfuzz-api", "--corpus"] + corpus_files)
        print(f"pass safe_ext dbfuzz_api ({len(corpus_files)} corpus files)", flush=True)

        # 4. oom-ioerr
        run([safe_ext_bin, "oom-ioerr", "--dir", td_path / "oom_ioerr"])
        print("pass safe_ext oom_ioerr", flush=True)


def extract_sqllogictest(dst_dir):
    # (one .tar.xz, a release's asset: Python reads it without a tool)
    dst_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fetched("sqllogictest"), mode="r:xz") as tf:
        tf.extractall(dst_dir)


def cmd_slt(args):
    with tempfile.TemporaryDirectory(prefix="ox-slt-") as td:
        td_path = pathlib.Path(td)
        slt_dir = td_path / "slt"
        extract_sqllogictest(slt_dir)
        test_root = (slt_dir / "test").resolve()

        runner_dir = td_path / "slt_api"
        shutil.copytree(lib_path("tests", "slt_api"), runner_dir)
        cargo_toml = runner_dir / "Cargo.toml"
        cargo_toml.write_text(
            cargo_toml.read_text(encoding="utf-8").replace("@CRATE_PATH@", CRATES_ROOT.as_posix()),
            encoding="utf-8",
        )
        run(["cargo", "build", "--release", "--manifest-path", runner_dir / "Cargo.toml"])
        exe = str((runner_dir / "target" / "release" / ("safe_slt_api.exe" if os.name == "nt" else "safe_slt_api")).resolve())

        files = sorted(test_root.rglob("*.test"), key=lambda p: (-p.stat().st_size, str(p)))
        mine = [(f, opt) for i, f in enumerate(files) if i % args.total == args.shard for opt in (0, -1)]
        jobs = max(1, os.cpu_count() or 2)
        print(f"shard {args.shard}/{args.total}: {len(mine)} runs on {jobs} workers", flush=True)
        pat = re.compile(r"(\d+) errors out of (\d+) tests")

        # (against a hang only: index/delete/10000 makes and deletes 20,000 journal
        # files, 2 s on Linux and minutes on a Windows machine of GitHub)
        limit = 1200

        def run_one(item):
            f, opt = item
            rel = str(f.relative_to(test_root))
            start = time.monotonic()
            with tempfile.TemporaryDirectory(prefix="slt-") as run_td:
                try:
                    r = subprocess.run(
                        [exe, "--optimizer", str(opt), "--integrity-check", str(f)],
                        cwd=run_td,
                        capture_output=True,
                        text=True,
                        encoding="utf-8",
                        errors="replace",
                        timeout=limit,
                    )
                except subprocess.TimeoutExpired:
                    return "none", -1, 0, rel, opt, f"not finished after {limit} s", time.monotonic() - start
            m = pat.search(r.stdout)
            errs = int(m.group(1)) if m else -1
            ntest = int(m.group(2)) if m else 0
            return r.returncode, errs, ntest, rel, opt, (r.stdout + r.stderr)[-500:], time.monotonic() - start

        passed = failed = total_tests = 0
        times = []
        with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as ex:
            for rc, errs, ntest, rel, opt, tail, secs in ex.map(run_one, mine):
                total_tests += ntest
                times.append((secs, rel, opt))
                if rc == 0 and errs == 0:
                    passed += 1
                else:
                    failed += 1
                    print(f"FAIL {rel} [opt={opt}] rc={rc} errs={errs}: {tail}", flush=True)
        for secs, rel, opt in sorted(times, reverse=True)[:5]:
            print(f"slowest: {secs:.1f} s {rel} [opt={opt}]", flush=True)
        print(f"SUMMARY shard {args.shard}/{args.total}: {passed} passed, {failed} failed, {total_tests} total queries", flush=True)
        if failed:
            sys.exit(1)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("crate")
    sub.add_parser("msrv")
    sub.add_parser("musl")
    sub.add_parser("rusqlite-api")
    sub.add_parser("safe-ext")
    p_slt = sub.add_parser("slt")
    p_slt.add_argument("--shard", type=int, required=True)
    p_slt.add_argument("--total", type=int, required=True)
    args = ap.parse_args()
    {
        "crate": cmd_crate,
        "msrv": cmd_msrv,
        "musl": cmd_musl,
        "rusqlite-api": cmd_rusqlite_api,
        "safe-ext": cmd_safe_ext,
        "slt": cmd_slt,
    }[args.cmd](args)


if __name__ == "__main__":
    main()
