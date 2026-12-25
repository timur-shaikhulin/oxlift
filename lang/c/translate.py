"""oxlift: translate a C program or library into one Rust crate of safe
Rust and build it.

  ./oxlift c -p build/compile_commands.json -o out/        (any build system)
  ./oxlift c -o out/ a.c b.c -- -Iinclude -DNDEBUG          (sources + flags)

Inputs: a compilation database (CMake -DCMAKE_EXPORT_COMPILE_COMMANDS=ON,
Meson, `bear -- make`, ...) or C source files with common flags after `--`.
Each translation unit is compiled with its own flags (minus the ones that
only control output, dependency files, optimisation or the target CPU,
which the translator fixes) by the pinned clang to LLVM IR at -O2; ir-rust
translates all of them at once into one crate of safe Rust over oxlift's
runtime, crt, whose memory checks every access (docs/safe.md). A library's
units are compiled to ClangIR too, and cir-rust writes its API over
ir-rust's functions. cargo builds the crate.

Outputs in OUT: tu<k>.bc (a library: tu<k>.cir too), Cargo.toml, src/
(main.rs, or lib.rs and src/engine/ir, and the functions in parts), and
  * a program (default): OUT/<name>          (exactly one unit defines main)
  * --lib: a library crate, crt inside it as src/crt/ (no `unsafe` in it:
    its root forbids it); --package-version, --package-license (SPDX),
    --package-rust-version, --package-readme PATH (its README.md and
    documentation), --package-meta 'KEY = VALUE' (a manifest field),
    --package-file NAME=PATH (a file copied into it), --package-notice PATH
    (its NOTICE, the package's name put in), --crate-tests DIR and
    --crate-examples DIR. With --api-header H (or the rules' header) the
    header's functions are its API in safe Rust (Level 1, docs/api.md).
  * --lib with the library's Level 2 rules and --level2-out DIR: also DIR,
    a package of Level 2 (rusqlite's shape) over the crate's `capi`,
    depending on it by path and exact version; --level2-name its package
    name, --level2-readme, --level2-meta, --level2-tests, --level2-examples.
  * --c: also the C program, built by the pinned clang at -O0, as
    OUT/<name>.c, the reference the translation is compared with; -l NAME,
    -L DIR and --link-arg ARG for its link.

Exit codes: 0 done; 3 something the translator refuses (the message says
what); 10 clang rejected a unit; 12 rustc failed; 2 usage error.
"""
import argparse
import concurrent.futures
import json
import os
import re
import shlex
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "core"))

C_EXT = {".c"}
# where oxlift is: named in the first line of every Rust file it writes
OXLIFT_URL = "https://github.com/timur-shaikhulin/oxlift"

# Flags dropped from a unit's command: output and dependency files, the
# optimisation level and target CPU (the translation's reference is the
# C build at -O0 for the baseline CPU, both fixed by core/env.sh), and
# instrumentation that has no meaning for the Rust program.
DROP_WITH_ARG = {"-o", "-MF", "-MT", "-MQ", "--serialize-diagnostics"}
DROP = re.compile(r"-c$|-S$|-E$|-M{1,2}D?$|-MP$|-O.*|-march=.*|-mtune=.*|-mcpu=.*|-flto.*|-fsanitize.*"
                  r"|-fprofile.*|-fcoverage.*|-ftest-coverage|-fsplit-dwarf.*|-gsplit-dwarf|-pipe"
                  r"|-fdiagnostics-color.*|-fcolor-diagnostics|-W[le],.*")


def env():
    """The settings core/env.sh makes (the pinned toolchain and fixed flags)."""
    out = subprocess.run(["bash", "-c", f'. "{ROOT}/core/env.sh" && '
                          'printf "%s\\0" "$CLANG_C" "$CXXFLAGS_FIXED" "$CIRFLAGS" "$OXLIFT" "$MALLOC_CONF" '
                          '"$CIR_RUST" "$CIRFLAGS_C" "$BINDGEN" "$LIB_RULES" '
                          '"$IR_RUST" "$IRFLAGS"'],
                         stdout=subprocess.PIPE, check=True).stdout
    keys = ("clang_c", "cxxflags", "cirflags", "root", "malloc_conf", "cir_rust", "cirflags_c", "bindgen",
            "lib_rules", "ir_rust", "irflags")
    e = dict(zip(keys, out.decode().split("\0")))
    os.environ["MALLOC_CONF"] = e["malloc_conf"]     # rustc's allocator (see env.sh)
    os.environ["CIR_RUST"] = e["cir_rust"]           # the translator
    return e


def cir_rust():
    """The translator, cir-rust (core/env.sh: $CIR_RUST)."""
    if not os.environ.get("CIR_RUST"):
        os.environ["CIR_RUST"] = subprocess.run(["bash", "-c", f'. "{ROOT}/core/env.sh" && printf %s "$CIR_RUST"'],
                                                stdout=subprocess.PIPE, check=True).stdout.decode()
    return os.environ["CIR_RUST"]


def parallel(fn, items, jobs):
    """fn over items, results in item order; the first failure (in item
    order, so the reported error does not depend on timing) stops it."""
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, jobs)) as ex:
        futures = [ex.submit(fn, k, x) for k, x in enumerate(items)]
        return [f.result() for f in futures]


def target_cfg(triple):
    """Rust's cfg of a target triple (arch-vendor-os[-env]): the conditions
    under which a translation made for it may be built."""
    p = triple.split("-")
    if len(p) < 3:
        raise ValueError(f"target triple '{triple}'")
    arch = {"i386": "x86", "i486": "x86", "i586": "x86", "i686": "x86", "arm64": "aarch64"}.get(p[0], p[0])
    if arch.startswith("arm") or arch.startswith("thumb"):
        arch = "arm"                  # (armv7, thumbv7em, ...)
    os_ = {"darwin": "macos"}.get(p[2], p[2])
    cfg = [f'target_arch = "{arch}"', f'target_os = "{os_}"']
    if len(p) > 3:
        cfg.append(f'target_env = "{re.sub(r"(eabihf|eabi|[0-9.]+)$", "", p[3])}"')
    return ", ".join(cfg)


def units_from_db(path, pattern):
    with open(path) as f:
        db = json.load(f)
    units, seen = [], {}
    for e in db:
        args = e.get("arguments") or shlex.split(e["command"])
        d = e.get("directory", ".")
        src = os.path.normpath(os.path.join(d, e["file"]))
        if pattern and not re.search(pattern, src):
            continue
        if src in seen and seen[src] != args:
            sys.exit(f"oxlift: {src} is compiled twice with different flags; choose one with --filter")
        if src in seen:
            continue
        seen[src] = args
        units.append(dict(src=src, dir=d, args=args[1:]))
    return units


def unit_options(args):
    """Compile options ClangIR cannot take but the translator can: the unit
    is compiled to CIR without them and they are recorded in the .cir
    (mark_options), for cir-rust. -ftrapv: signed overflow traps (the last of
    -ftrapv/-fno-trapv counts; it outranks -fwrapv, as in clang)."""
    last = [a for a in args if a in ("-ftrapv", "-fno-trapv")]
    return ["trapv"] if last and last[-1] == "-ftrapv" else []


def cir_flags(args):
    """args for the ClangIR compile: without what unit_options takes over.
    Under -ftrapv, -fwrapv goes too: the source-level signed operations keep
    their no-signed-wrap flag, which is what the translator checks."""
    trapv = "trapv" in unit_options(args)
    return [a for a in args if a not in ("-ftrapv", "-fno-trapv") and not (trapv and a == "-fwrapv")]


OPTIONS_LINE = "// oxlift-options:"


def mark_options(cir, options):
    """Record unit options as a comment line at the top of the .cir."""
    if not options:
        return
    with open(cir) as f:
        text = f.read()
    with open(cir, "w") as f:
        f.write(f"{OPTIONS_LINE} {' '.join(options)}\n{text}")


def clean(args, src):
    """A unit's flags without the source file and the dropped flags."""
    out, skip = [], False
    for a in args:
        if skip:
            skip = False
            continue
        if a in DROP_WITH_ARG:
            skip = True
            continue
        if a.startswith("-o") and len(a) > 2 or DROP.fullmatch(a):
            continue
        if a == src or os.path.basename(a) == os.path.basename(src) and a.endswith(os.path.basename(src)):
            continue
        out.append(a)
    return out


def header_flags(flags):
    """The flags that decide what a header declares."""
    return [f for f in clean(flags, "") if f.startswith(("-I", "-D", "-U", "-std=", "-include"))]


# (Rust's numbers for C's names of them, on the one target there is)
NUMBERS = {"c_char": "i8", "c_schar": "i8", "c_uchar": "u8", "c_short": "i16", "c_ushort": "u16", "c_int": "i32",
           "c_uint": "u32", "c_long": "i64", "c_ulong": "u64", "c_longlong": "i64", "c_ulonglong": "u64"}


def constants(e, header, flags, target, seen):
    """A header's constants as Rust (`pub const`, safe: numbers, and text
    as C-string literals), by the same pinned bindgen step as declarations;
    nothing else of the header (its functions, types and variables are
    the API's own). Those of the headers it includes are in too, but for
    the system's. A constant of an enum has the number type behind the
    enum's name, so no type is named that the crate does not have. seen:
    the constants of the headers before, {name: its line}: a name is
    written once, and a second value for it is an error."""
    h = os.path.abspath(header)
    tmp = target + ".bindgen.rs"
    r = subprocess.run([e["clang_c"], *header_flags(flags), "-MM", "-MT", "x", h], stdout=subprocess.PIPE, text=True)
    if r.returncode != 0:
        sys.exit(f"oxlift: {header}: clang rejected the header")
    files = shlex.split(r.stdout.replace("\\\n", " "))[1:]
    allow = [x for f in dict.fromkeys([h, *files]) for x in ("--allowlist-file", re.escape(f))]
    cmd = [e["bindgen"], h, *allow, "--blocklist-function", ".*",
           "--use-core", "--generate-cstr", "--default-macro-constant-type", "signed", "--no-doc-comments",
           "--rust-target", "1.85", "--rust-edition", "2024", "-o", tmp, "--", *header_flags(flags)]
    run(cmd, 14)
    text = open(tmp).read()
    os.remove(tmp)
    types = dict(re.findall(r"^pub type (\w+) = ([^;]*);$", text, re.M))
    items = []
    for x in re.findall(r"^pub const \w+: [^;]*;$", text, re.M | re.S):
        name, ty, value = re.fullmatch(r"pub const (\w+): (.*?) = (.*);", " ".join(x.split())).groups()
        while ty in types:
            ty = types[ty]
        ty = NUMBERS.get(ty.removeprefix("::core::ffi::"), ty)
        if not re.fullmatch(r"[iu](8|16|32|64|128)|f32|f64|bool|&(::core::ffi::|\[u8).*", ty):
            sys.exit(f"oxlift: {header}: the constant {name} has a type that is not handled: {ty}")
        line = f"pub const {name}: {ty} = {value};\n"
        if seen.setdefault(name, line) != line:
            sys.exit(f"oxlift: {header}: the constant {name} has two values: {seen[name].strip()} {line.strip()}")
        if name not in {n for n, _ in items} and seen[name] is line:
            items.append((name, line))
    with open(target, "w") as f:
        f.write(f"// Generated by oxlift. Do not edit.\n// ({os.path.basename(h)}'s constants, by bindgen)\n")
        f.write("".join(line for _, line in items))
    return len(items)


def header_api(clang, header, flags, variables=None):
    """The functions a public header declares and the records it leaves
    opaque (declared, never defined in it): a library's API, and the
    handles of its API in safe Rust (cir-rust --api-export). From clang's
    AST (JSON), whose locations name a file only when it changes.
    variables: a set the header's global variables are added to."""
    lang = "c++" if os.path.splitext(header)[1] in (".hpp", ".hh", ".hxx") else "c"
    r = subprocess.run([clang, "-x", lang, *flags, "-fsyntax-only", "-Xclang", "-ast-dump=json", header],
                       stdout=subprocess.PIPE)
    if r.returncode != 0:
        sys.exit(f"oxlift: {header}: clang rejected the header")
    header = os.path.realpath(header)
    cur = [None]
    fns, declared, defined = set(), [], set()

    def track(loc):
        if not isinstance(loc, dict):
            return
        for k in ("spellingLoc", "expansionLoc"):
            if k in loc:
                track(loc[k])
        if "file" in loc:
            cur[0] = os.path.realpath(loc["file"])

    def walk(n, top):
        track(n.get("loc"))
        here = cur[0]
        r = n.get("range", {})
        track(r.get("begin"))
        track(r.get("end"))
        if top and here == header and n.get("name"):
            if n.get("kind") == "FunctionDecl" and n.get("storageClass") != "static":
                fns.add(n["name"])
            elif n.get("kind") == "VarDecl" and variables is not None:
                variables.add(n["name"])
            elif n.get("kind") == "RecordDecl":
                (defined.add if n.get("completeDefinition") else declared.append)(n["name"])
        for x in n.get("inner", []):
            walk(x, False)
    for x in json.loads(r.stdout).get("inner", []):
        walk(x, True)
    return sorted(fns), sorted({n for n in declared if n not in defined})


def target_triple(e, flags):
    """The target the pinned clang compiles for with these flags."""
    return subprocess.run([e["clang_c"], *e["cxxflags"].split(), *flags, "-print-target-triple"],
                          stdout=subprocess.PIPE, check=True).stdout.decode().strip()


def translator(cmd):
    """cir-rust or ir-rust: what it says is its own; its exit code is ours."""
    r = subprocess.run(cmd)
    if r.returncode != 0:
        sys.exit(r.returncode)


def run(cmd, code, cwd=None):
    r = subprocess.run(cmd, cwd=cwd)
    if r.returncode != 0:
        print(f"oxlift: failed: {shlex.join(cmd)}", file=sys.stderr)
        sys.exit(code)


def crt_dependencies(crt):
    """The safe runtime's own [dependencies], [target.'cfg(...)'.dependencies]
    and [features] lines (lang/c/crt/Cargo.toml: on Windows jiff-tzdb,
    nix and file-guard by a feature): a library crate that folds crt in depends on what
    crt does and has its features, but for `host`, which is not in it.
    Returns (plain_lines, target_sections, features: {name: its line})."""
    plain, target_blocks, features = [], [], {}
    section = None
    cur_target = None
    with open(os.path.join(crt, "Cargo.toml")) as f:
        for line in f:
            line = line.rstrip("\n")
            if line.startswith("["):
                if cur_target is not None:
                    target_blocks.append("\n".join(cur_target))
                    cur_target = None
                section = line.strip()
                if re.fullmatch(r"\[target\..+\.dependencies\]", section):
                    cur_target = [section]
                continue
            m = re.match(r"(\w+) = \[", line)
            if section == "[features]" and m and m[1] not in ("default", "host"):
                features[m[1]] = line
            if section == "[dependencies]" and line.strip():
                plain.append(line)
            elif cur_target is not None and line.strip():
                cur_target.append(line)
    if cur_target is not None:
        target_blocks.append("\n".join(cur_target))
    return "\n".join(plain), "\n\n".join(target_blocks), features


def main():
    argv = sys.argv[1:]
    extra = []
    if "--" in argv:
        i = argv.index("--")
        argv, extra = argv[:i], argv[i + 1:]
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                 formatter_class=argparse.RawDescriptionHelpFormatter, epilog=__doc__)
    ap.add_argument("sources", nargs="*", help="source files (instead of -p)")
    ap.add_argument("-p", "--compile-commands", metavar="JSON", help="compilation database")
    ap.add_argument("--filter", metavar="REGEX", help="only database entries whose file matches")
    ap.add_argument("-o", "--out", required=True, help="output directory")
    ap.add_argument("--name", help="crate name (default: the output directory's name)")
    ap.add_argument("--lib", action="store_true", help="build a library, not a program")
    ap.add_argument("-l", dest="libs", action="append", default=[], metavar="NAME", help="with --c: link a library")
    ap.add_argument("-L", dest="libdirs", action="append", default=[], metavar="DIR", help="with --c: library directory")
    ap.add_argument("--link-arg", action="append", default=[], help="with --c: pass to the linker")
    ap.add_argument("--package-version", metavar="V", default="0.1.0", help="with --lib: the crate's version (default 0.1.0)")
    ap.add_argument("--package-license", metavar="EXPR", help="with --lib: the licence (SPDX expression)")
    ap.add_argument("--package-rust-version", metavar="V", help="with --lib: the minimum Rust (rust-version)")
    ap.add_argument("--package-readme", metavar="PATH", help="with --lib: its README.md, also the crate's documentation")
    ap.add_argument("--package-readme-path", metavar="REL",
                    help="with --lib: the manifest's `readme` is REL (a file outside the package, in its "
                         "repository); the crate's documentation is its description, not that file")
    ap.add_argument("--level2-readme-path", metavar="REL", help="the same for Level 2's package")
    ap.add_argument("--package-meta", action="append", default=[], metavar="'KEY = VALUE'",
                    help="with --lib: a line of the manifest's [package] (TOML), e.g. description = \"...\"")
    ap.add_argument("--package-file", action="append", default=[], metavar="NAME=PATH",
                    help="with --lib: copy PATH into the crate as NAME (licence texts, notices)")
    ap.add_argument("--package-notice", metavar="PATH",
                    help="with --lib: PATH written into each package as NOTICE, @PACKAGE@ in it the package's name")
    ap.add_argument("--origin", metavar="TEXT",
                    help="what the C is, named in the first line of each generated Rust file (\"SQLite 3.55.0\")")
    ap.add_argument("--c", dest="c_build", action="store_true",
                    help="also build the C program (pinned clang, -O0) as OUT/<name>.c, to compare")
    ap.add_argument("--header-docs", metavar="SCRIPT",
                    help="with --lib: the library's parser of its header's documentation (a Python file whose "
                         "docs(text, functions, constants) gives each name its Markdown lines)")
    ap.add_argument("--api-header", action="append", default=[], metavar="H",
                    help="with --lib: the functions this public header declares are the API in safe Rust, "
                         "the records it leaves opaque its handles")
    ap.add_argument("--rules", metavar="LIB",
                    help="the library whose rules apply (rules/libs/<lib>/<lib>.rules.cpp, compiled "
                         "into clang and cir-rust; Library.h). With --lib, its api header is the default --api-header")
    ap.add_argument("--rules-subset", action="store_true",
                    help="with --rules: the sources are a part of the library (a test): rule symbols they do "
                         "not define are reported, not errors")
    ap.add_argument("--crate-tests", metavar="DIR", help="with --lib: the crate's tests (copied to OUT/tests)")
    ap.add_argument("--level2-out", metavar="DIR",
                    help="with --lib --name: Level 2 (rusqlite's shape) as a package of its own in DIR")
    ap.add_argument("--level2-name", metavar="PKG", help="with --level2-out: its package name (default: DIR's name)")
    ap.add_argument("--level2-readme", metavar="PATH", help="with --level2-out: its README.md, also its documentation")
    ap.add_argument("--level2-meta", action="append", default=[], metavar="'KEY = VALUE'",
                    help="with --level2-out: a manifest field of its own")
    ap.add_argument("--level2-tests", metavar="DIR", help="with --level2-out: its tests (copied to DIR/tests)")
    ap.add_argument("--level2-examples", metavar="DIR", help="with --level2-out: its examples (copied to DIR/examples)")
    ap.add_argument("--crate-examples", metavar="DIR", help="with --lib: the crate's examples (copied to OUT/examples)")
    ap.add_argument("--no-build", action="store_true", help="stop after writing the Rust")
    ap.add_argument("-j", "--jobs", type=int, default=os.cpu_count() or 1)
    a = ap.parse_args(argv)
    if bool(a.compile_commands) == bool(a.sources):
        ap.error("give either -p compile_commands.json or source files")

    if a.compile_commands:
        units = units_from_db(a.compile_commands, a.filter)
        for u in units:
            u["args"] += extra
    else:
        units = [dict(src=os.path.abspath(s), dir=os.getcwd(), args=list(extra)) for s in a.sources]
    if not units:
        sys.exit("oxlift: no translation units")
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    name = re.sub(r"\W", "_", a.name or os.path.basename(out.rstrip("/")))
    e = env()

    # the library's config: checked first (its errors, file:line:col), read
    # as cir-rust normalizes it
    config = None
    rules_path = None
    if a.rules:
        r = subprocess.run([cir_rust(), "--check-rules", a.rules],
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        if r.returncode != 0:
            sys.exit(f"oxlift: rules {a.rules}:\n{r.stderr.rstrip()}")
        config = json.loads(r.stdout)
        # the rule file: where its entries are (rules/.../NAME.rules.cpp:LINE)
        root = ROOT
        locs = [x["loc"].rsplit(":", 1)[0] for x in config.get("entries", []) if x.get("loc")]
        a.rules_path = rules_path = os.path.join(root, locs[0]) if locs else None
        # a library's API is its header's functions
        if not a.api_header and a.lib and config.get("api", {}).get("header") and units:
            h = os.path.join(os.path.dirname(units[0]["src"]), config["api"]["header"])
            if not os.path.exists(h):
                sys.exit(f"oxlift: rules {a.rules}: api header {config['api']['header']}: not next to {units[0]['src']}")
            a.api_header = [h]

    cirs, c_objs = [], []
    tasks, cir_options = [], []
    # The functions come from the optimized LLVM IR by ir-rust (D66,
    # docs/safe.md). A program is ir-rust's whole; a library also
    # has cir-rust's side, which knows C's types (its API layers, each
    # function there a call of ir-rust's), so its units are compiled to
    # ClangIR too.
    a.irs = []
    cc = e["clang_c"]
    for k, u in enumerate(units):
        if os.path.splitext(u["src"])[1] not in C_EXT:
            sys.exit(f"oxlift: {u['src']}: not a C source (oxlift translates C)")
        flags = clean(u["args"], u["src"])
        # (common flags apply to every unit: a C++ -std= is not a C unit's)
        flags = [f for f in flags if not (f.startswith("-std=") and "++" in f)]
        # (the unit's own flags, then ours: -O2 whatever it asked for)
        bc = os.path.join(out, f"tu{len(cirs)}.bc")
        tasks.append(([cc, *flags, *e["cxxflags"].split(), *e["irflags"].split(), "-c", u["src"], "-o", bc], u["dir"]))
        a.irs.append(bc)
        cir = os.path.join(out, f"tu{len(cirs)}.cir")
        if a.lib:
            cflags = e["cirflags_c"].split()
            if config:
                cflags += ["-mllvm", f"-cir-oxlift-rules={a.rules}"]
            tasks.append(([cc, *cir_flags(flags), *e["cxxflags"].split(), *e["cirflags"].split(), *cflags, u["src"], "-o", cir],
                          u["dir"]))
            cir_options.append((cir, unit_options(flags)))
        cirs.append(cir)
        if a.c_build:
            nobj = os.path.join(out, f"c{k}.o")
            c_objs.append(([cc, *flags, *e["cxxflags"].split(), "-O0", "-c", u["src"], "-o", nobj], u["dir"], nobj))

    print(f"== 1. {len(units)} units -> {'LLVM IR (-O2) and ClangIR' if a.lib else 'LLVM IR (-O2)'}", flush=True)
    parallel(lambda k, t: run(t[0], 10, cwd=t[1]), tasks, a.jobs)
    for cir, opts in cir_options:
        mark_options(cir, opts)
    a.extra_flags = extra
    return safe_build(e, out, name, cirs, c_objs, a)


def described(code, meta_lines, rel):
    """A package whose README is its repository's (the manifest's `readme`
    is REL): its root `code` documented by its description, every public
    item documented (the compiler holds it)."""
    desc, repo = "", ""
    for m in meta_lines:
        k, _, v = m.partition("=")
        if k.strip() == "description":
            desc = v.strip().strip('"')
        if k.strip() == "repository":
            repo = v.strip().strip('"')
    lines = [desc + "." if desc and not desc.endswith(".") else desc or "A translation made with oxlift."]
    if repo:
        lines += ["", f"What it is, how it is checked and how to start: <{repo}>."]
    doc = "".join("#![doc = " + json.dumps(l) + "]\n" for l in lines)
    return re.sub(r'^#!\s*\[\s*(deny|forbid)\(unsafe_code\)\s*\]',
                  lambda m: doc + f"#![{m.group(1)}(unsafe_code)]\n#![deny(missing_docs)]", code, count=1, flags=re.M)


def readme(path, out, code, opt):
    """README.md copied into the package OUT, and made the documentation of
    its root `code` (before its unsafe_code attribute): its examples run as
    doctests."""
    if not os.path.isfile(path):
        sys.exit(f"oxlift: {opt}: no file '{path}'")
    shutil.copy(path, os.path.join(out, "README.md"))
    # every public item documented: the compiler holds it
    return re.sub(r'^#!\s*\[\s*(deny|forbid)\(unsafe_code\)\s*\]',
                  r'#![doc = include_str!("../README.md")]\n#![\1(unsafe_code)]\n#![deny(missing_docs)]', code, count=1, flags=re.M)


def generated_deps(rs, more=()):
    """A crate's other dependencies: what the generated code names in
    `// oxlift:dependency NAME = SPEC` lines (Level 2's pattern; an optional
    one is a feature of its own: rusqlite's names), and its plain features
    from `// oxlift:feature NAME = [...]` lines, and `more`: manifest text."""
    deps, feat_lines = "", list(more)
    with open(rs) as f:
        for line in f:
            line = line.strip()
            if line.startswith("// oxlift:dependency "):
                deps += line[len("// oxlift:dependency "):] + "\n"
            elif line.startswith("// oxlift:feature "):
                feat_lines.append(line[len("// oxlift:feature "):])
    if feat_lines:
        deps += "\n[features]\n" + "\n".join(sorted(set(feat_lines))) + "\n"
    return deps


def docs_rs_meta(target):
    return f"""
[package.metadata.docs.rs]
# (the translation builds for the target it was made for only)
targets = ["{target}"]
all-features = true
"""


def notice(a, out, pkg):
    """--package-notice: the package's NOTICE, its name in it."""
    if not a.package_notice:
        return
    if not os.path.isfile(a.package_notice):
        sys.exit(f"oxlift: --package-notice: no file '{a.package_notice}'")
    with open(a.package_notice) as f:
        text = f.read()
    with open(os.path.join(out, "NOTICE"), "w") as f:
        f.write(text.replace("@PACKAGE@", pkg))


def stamp_copied(a, folder, what):
    """The first lines of the Rust files a package is given as they are
    written in oxlift (its runtime, its tests): what each is, that it is
    not edited in the package, and the package's licence. Not "generated
    from" the library: these are not translations of it."""
    if not (a.lib and os.path.isdir(folder)):
        return
    line = f"// {what} oxlift ({OXLIFT_URL}), copied here by it. Do not edit.\n"
    if a.package_license:
        line += f"// SPDX-License-Identifier: {a.package_license}\n"
    for d, _, files in sorted(os.walk(folder)):
        for n in sorted(files):
            p = os.path.join(d, n)
            if not n.endswith(".rs"):
                continue
            with open(p) as f:
                code = f.read()
            if not code.startswith(line):
                with open(p, "w") as f:
                    f.write(line + code)


def stamp(a, dirs):
    """The first lines of every Rust file the translators wrote under dirs:
    that oxlift generated it, from what (--origin), and, for a package with
    a licence, its SPDX line. No commit or date: the line changes only with
    what it names."""
    line = f"// @generated by oxlift ({OXLIFT_URL})" + (f" from {a.origin}" if a.origin else "") + ". Do not edit.\n"
    if a.lib and a.package_license:
        line += f"// SPDX-License-Identifier: {a.package_license}\n"
    for d in dirs:
        for folder, _, files in sorted(os.walk(d)):
            for n in sorted(files):
                p = os.path.join(folder, n)
                if not n.endswith(".rs"):
                    continue
                with open(p) as f:
                    code = f.read()
                new = re.sub(r"\A// Generated by [^\n]*Do not edit\.\n", lambda m: line, code, count=1)
                if new != code:
                    with open(p, "w") as f:
                        f.write(new)


def level2_package(a, l2, engine_out, engine_pkg, engine_meta, target):
    """Level 2's package in l2: its root as cir-rust wrote it,
    its README, tests and files, and a manifest depending on the engine
    package (engine_out, named engine_pkg) by path and exact version (its
    build metadata left out: Cargo ignores it in a requirement)."""
    rs = os.path.join(l2, "src", "lib.rs")
    with open(rs) as f:
        code = f.read()
    meta = "".join(l for l in engine_meta.splitlines(True) if l.startswith(("license =", "rust-version =")))
    if a.level2_readme_path:
        code = described(code, a.level2_meta, a.level2_readme_path)
        meta += f'readme = "{a.level2_readme_path}"\n'
    elif a.level2_readme:
        code = readme(a.level2_readme, l2, code, "--level2-readme")
        meta += 'readme = "README.md"\n'
    with open(rs, "w") as f:
        f.write(code)
    meta += "".join(m + "\n" for m in a.level2_meta)
    for x in a.package_file:
        n, _, path = x.partition("=")
        shutil.copy(path, os.path.join(l2, n))
    pkg = a.level2_name or os.path.basename(l2)
    notice(a, l2, pkg)
    if a.level2_examples:
        # the cookbook: run by the crate's checks, linked from its README
        shutil.copytree(a.level2_examples, os.path.join(l2, "examples"), dirs_exist_ok=True)
    if a.level2_tests:
        shutil.copytree(a.level2_tests, os.path.join(l2, "tests"), dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("*.txt"))
    if not re.fullmatch(r"[A-Za-z0-9_-]+", pkg):
        sys.exit(f"oxlift: --level2-name: '{pkg}'")
    rel = os.path.relpath(engine_out, l2)
    engine_dep = f'{engine_pkg} = {{ version = "={a.package_version.split("+")[0]}", path = "{rel}" }}'
    # (the runtime's features are the engine's: passed on to it)
    _, _, features = crt_dependencies(os.environ.get("OXLIFT_RUNTIME") or os.path.join(HERE, "crt"))
    more = [f'{x} = ["{engine_pkg}/{x}"]' for x in features]
    with open(os.path.join(l2, "Cargo.toml"), "w") as f:
        f.write(f"""[package]
name = "{pkg}"
version = "{a.package_version}"
edition = "2024"
{meta}
[dependencies]
{engine_dep}
{generated_deps(rs, more)}
[profile.release]
debug = false
{docs_rs_meta(target) if target else ""}""")


def safe_build(e, out, name, cirs, c_objs, a):
    """The whole program in safe Rust over crt::Runtime (docs/safe.md): one
    cir-rust run over all units, a Cargo crate depending on lang/c/crt (a
    library: crt inside it), built with cargo."""
    root = os.path.dirname(HERE)
    src = os.path.join(out, "src")
    os.makedirs(src, exist_ok=True)
    rs = os.path.join(src, "lib.rs" if a.lib else "main.rs")
    if not a.lib:
        print("== 2. LLVM IR -> Rust", flush=True)
        shutil.rmtree(os.path.join(src, "fns"), ignore_errors=True)
        iargs = [e["ir_rust"], *a.irs, "-o", src]
        translator(iargs)
        return cargo(e, out, name, src, rs, c_objs, a, None)
    # a library: cir-rust's side (the API layers over the engine, and the
    # signatures it calls through pointers), then the engine itself
    print("== 2. ClangIR -> Rust (the library's API)", flush=True)
    sigs = os.path.join(out, "ir-sigs.txt")
    args = [cir_rust(), cirs[0]] + [f"--link={c}" for c in cirs[1:]] + ["-o", rs, "--lib", "--internal-crt", f"--ir-sigs={sigs}"]
    if a.lib and a.api_header:
        # the API: the public header's functions and the records it leaves opaque
        fns, handles, variables, includes, consts, seen = set(), set(), set(), [], [], {}
        hflags = header_flags(a.extra_flags)
        for k, h in enumerate(a.api_header):
            f, hs = header_api(e["clang_c"], os.path.abspath(h), hflags, variables)
            fns |= set(f)
            handles |= set(hs)
            # its constants, a file the API includes
            cfile = "api_consts.rs" if k == 0 else f"api_consts{k}.rs"
            constants(e, h, a.extra_flags, os.path.join(src, cfile), seen)
            includes.append(cfile)
            # their names and types: the typed groups the rules make
            for m in re.finditer(r"^pub const (\w+): (\w+) = ", open(os.path.join(src, cfile)).read(), re.M):
                consts.append(f"const {m.group(1)} {m.group(2)}")
        # the first header's documentation: its functions' in the
        # export (with an example a crate test directory gives), its
        # constants' in their file
        doc_lines = []
        htext = open(os.path.abspath(a.api_header[0])).read()
        hdocs = {}
        if a.header_docs:
            import importlib.util
            spec = importlib.util.spec_from_file_location("header_docs", os.path.abspath(a.header_docs))
            header_docs = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(header_docs)
            hdocs = header_docs.docs(htext, fns, {c.split()[1] for c in consts})
        examples = os.path.join(a.crate_tests, "doc_examples") if a.crate_tests else ""
        for fn in sorted(fns):
            lines = list(hdocs.get(fn, []))
            ex = os.path.join(examples, fn + ".rs") if examples else ""
            if lines and ex and os.path.exists(ex):
                lines += ["", "Example:", "", "```"] + open(ex).read().rstrip("\n").split("\n") + ["```"]
            doc_lines += [f"doc {fn} {x}" for x in lines]
        cpath = os.path.join(src, includes[0])
        ctext = open(cpath).read()
        def const_doc(m):
            d = hdocs.get(m.group(1)) or [f"The header's constant `{m.group(1)}`."]
            return "".join(f"///{(' ' + x) if x else ''}\n" for x in d) + m.group(0)
        open(cpath, "w").write(re.sub(r"^pub const (\w+):", const_doc, ctext, flags=re.M))
        table = os.path.join(out, "api-export.txt")
        with open(table, "w") as f:
            f.write("".join(f"fn {x}\n" for x in sorted(fns)) + "".join(f"handle {x}\n" for x in sorted(handles)) +
                    "".join(f"global {x}\n" for x in sorted(variables)) + "".join(f"include {x}\n" for x in includes) +
                    "".join(f"{x}\n" for x in consts) + "".join(f"{x}\n" for x in doc_lines))
        args.append(f"--api-export={table}")
        # the API's pointer facts, with the library's rules
        args.append(f"--api-facts={os.path.join(out, 'api.json')}")
        if a.rules:
            args.append(f"--rules={a.rules}")
    l2 = None
    if a.level2_out:
        # Level 2, a crate of its own over this one's capi
        if not (a.lib and a.api_header and a.name):
            sys.exit("oxlift: --level2-out needs --lib, --name and the API (--api-header or --rules)")
        l2 = os.path.abspath(a.level2_out)
        if os.path.exists(l2):
            shutil.rmtree(l2)
        os.makedirs(os.path.join(l2, "src"))
        args += [f"--level2-out={os.path.join(l2, 'src', 'lib.rs')}", f"--level2-engine={a.name.replace('-', '_')}"]
    translator(args)
    if a.lib and a.api_header:
        # a constant's doc links only functions Level 1 has
        have = set(re.findall(r"^\s*pub fn (\w+)", open(rs).read(), re.M))
        cpath = os.path.join(src, "api_consts.rs")
        ctext = open(cpath).read()
        ctext = re.sub(r"\[(`[^`]*`)\]\(crate::Library::(\w+)\)", lambda m: m.group(0) if m.group(2) in have else m.group(1), ctext)
        open(cpath, "w").write(ctext)
    # the engine itself: the optimized program, a module of the crate
    # (src/engine/ir, its functions in parts), with the signatures
    # cir-rust's side calls through
    print("== 2b. LLVM IR -> Rust (the engine)", flush=True)
    ir_dir = os.path.join(src, "engine", "ir")
    shutil.rmtree(ir_dir, ignore_errors=True)
    os.makedirs(ir_dir)
    iargs = [e["ir_rust"], "--lib", "--crt=crate::crt", f"--sigs={sigs}", *a.irs, "-o", ir_dir]
    translator(iargs)
    return cargo(e, out, name, src, rs, c_objs, a, l2)


def cargo(e, out, name, src, rs, c_objs, a, l2):
    """The translation's Rust (src) made a Cargo package and built."""
    if a.lib:
        crt_src = os.environ.get("OXLIFT_RUNTIME") or os.path.join(HERE, "crt")
        crt_dst = os.path.join(src, "crt")
        if os.path.exists(crt_dst):
            shutil.rmtree(crt_dst)
        os.makedirs(crt_dst, exist_ok=True)
        for src_name, dst_name in (("lib.rs", "mod.rs"), ("c.rs", "c.rs"), ("fmt.rs", "fmt.rs"),
                                   ("linux_abi.rs", "linux_abi.rs"), ("objects.rs", "objects.rs"),
                                   ("ops.rs", "ops.rs"), ("posix.rs", "posix.rs"), ("zone.rs", "zone.rs")):
            # (not host.rs: what only the programs call, with unsafe)
            dst_p = os.path.join(crt_dst, dst_name)
            with open(os.path.join(crt_src, "src", src_name)) as f:
                code = f.read()
            # (without the programs' module: each `#[cfg(feature = "host")]`
            # goes with what it is on: a line, or a block with its attributes)
            code = re.sub(r'^( *)#\[cfg\(feature = "host"\)\]\n(?:\1#\[[^\n]*\]\n)*\1(?:[^\n]*;|[^\n]*\{\n(?:(?!\1\})[^\n]*\n)*\1\})\n',
                          "", code, flags=re.M)
            if dst_name == "mod.rs":
                # (crt's own root denies unsafe_code for host's sake; in the
                # crate the root forbids it: no level of its own)
                code = re.sub(r'^#!\[deny\(unsafe_code\)\]\n', "// (unsafe_code: forbidden at the crate's root)\n",
                              code, count=1, flags=re.M)
                code = re.sub(r"; what only the programs call, with `unsafe`,\s*(?://!\s*)?in `host`\.", ".", code, count=1)
            with open(dst_p, "w") as f:
                f.write(code)
            os.chmod(dst_p, 0o644)
    if a.lib and a.crate_examples:
        # the cookbook
        shutil.copytree(a.crate_examples, os.path.join(out, "examples"), dirs_exist_ok=True)
    if a.lib and a.crate_tests:
        # (the Rust tests and their data: not the measurement lists kept beside them)
        shutil.copytree(a.crate_tests, os.path.join(out, "tests"), dirs_exist_ok=True,
                        ignore=shutil.ignore_patterns("*.txt"))
    # a library crate's package facts (the --package-* options): its
    # target guard, README (also the crate's documentation, its examples run
    # as doctests), licence, files, version, minimum Rust, manifest lines
    meta, target = "", None
    if a.lib:
        target = target_triple(e, a.extra_flags)
        with open(rs) as f:
            code = f.read()
        if a.package_readme_path:
            code = described(code, a.package_meta, a.package_readme_path)
            meta += f'readme = "{a.package_readme_path}"\n'
        elif a.package_readme:
            code = readme(a.package_readme, out, code, "--package-readme")
            meta += 'readme = "README.md"\n'
        if target == "x86_64-unknown-linux-gnu":
            guard = (
                "// Translated for x86_64-unknown-linux-gnu (LP64 little-endian guest ABI);\n"
                "// `crt` maps guest constants and syscalls to the tested 64-bit little-endian hosts below.\n"
                "#[cfg(not(any(\n"
                '    all(target_arch = "x86_64", target_os = "linux", any(target_env = "gnu", target_env = "musl")),\n'
                '    all(target_arch = "aarch64", target_os = "linux", any(target_env = "gnu", target_env = "musl")),\n'
                '    all(target_arch = "aarch64", target_os = "macos"),\n'
                '    all(target_arch = "x86_64", target_os = "windows"),\n'
                '    all(target_arch = "aarch64", target_os = "windows"),\n'
                ")))]\n"
                'compile_error!("this crate is a translation of C made for x86_64-unknown-linux-gnu '
                '(LP64 little-endian guest ABI); it cannot be built for another target");\n\n'
            )
        else:
            guard = (f"// Translated for {target}: that target's type sizes, record layouts and\n"
                     "// calling conventions are in the translation, so it builds for no other.\n"
                     f"#[cfg(not(all({target_cfg(target)})))]\n"
                     f'compile_error!("this crate is a translation of C made for {target} (that target\'s '
                     "type sizes, record layouts and calling conventions are built into it); it cannot be "
                     'built for another target");\n\n')
        if "\nmod crt;\n" in code:
            code = code.replace("\nmod crt;\n", "\n" + guard + "mod crt;\n", 1)
        else:
            code = re.sub(r'\n\n(?=pub use crt::Ptr|\n)', "\n\n" + guard, code, count=1)
        with open(rs, "w") as f:
            f.write(code)
        for x in a.package_file:
            n, sep, path = x.partition("=")
            if not sep or not n or "/" in n or not os.path.isfile(path):
                sys.exit(f"oxlift: --package-file NAME=PATH: '{x}'")
            shutil.copy(path, os.path.join(out, n))
        if a.package_rust_version:
            meta = f'rust-version = "{a.package_rust_version}"\n' + meta
        if a.package_license:
            meta = f'license = "{a.package_license}"\n' + meta
        meta += "".join(m + "\n" for m in a.package_meta)
    deps = generated_deps(os.path.join(src, "lib.rs")) if a.lib else ""
    # (a library's package name may keep its hyphens: Cargo makes the
    # crate's name from it, as `name` is)
    pkg = a.name if a.lib and a.name and re.fullmatch(r"[A-Za-z0-9_-]+", a.name) else name
    if l2:
        level2_package(a, l2, out, pkg, meta, target)
    if a.lib:
        notice(a, out, pkg)
    stamp(a, [src] + ([os.path.join(l2, "src")] if l2 else []))
    stamp_copied(a, os.path.join(src, "crt"), "The runtime of")
    for pkg_dir in [out] + ([l2] if l2 else []):
        stamp_copied(a, os.path.join(pkg_dir, "tests"), "A test of this crate, from")
        stamp_copied(a, os.path.join(pkg_dir, "examples"), "An example of this crate, from")
    with open(os.path.join(out, "Cargo.toml"), "w") as f:
        prof = "" if a.lib else 'panic = "abort"\n'
        crt_path = os.environ.get("OXLIFT_RUNTIME") or os.path.join(HERE, "crt")
        if a.lib:
            crt_dep, crt_target_deps, features = crt_dependencies(crt_path)
            target_sec = (crt_target_deps + "\n\n") if crt_target_deps else ""
            if features:
                target_sec += "[features]\n" + "".join(x + "\n" for x in features.values()) + "\n"
        else:
            # (a program locks files as its C build does, beside which it is run)
            crt_dep, target_sec = f'crt = {{ path = "{crt_path}", features = ["byte_range_locks"] }}', ""
        docs_rs = docs_rs_meta(target) if a.lib and target else ""
        f.write(f"""[package]
name = "{pkg}"
version = "{a.package_version}"
edition = "2024"
{meta}
[dependencies]
{crt_dep}
{deps}
{target_sec}[profile.release]
debug = false
{prof}{docs_rs}""")
    if a.no_build:
        print(f"== Rust in {src}")
        return
    if os.environ.get("OXLIFT_CHECK_ONLY") and not a.lib:
        # (the gates' tier smoke: the translation and the compiler's front
        # end, no code generation and no program: `cargo check`)
        print("== 3. cargo check (OXLIFT_CHECK_ONLY)", flush=True)
        r = subprocess.run(["cargo", "check", "--release", "--quiet", "--manifest-path", os.path.join(out, "Cargo.toml")])
        if r.returncode != 0:
            sys.exit(12)
        print(f"== checked: {out}")
        return
    print("== 3. cargo build", flush=True)
    r = subprocess.run(["cargo", "test" if a.lib else "build", "--release", "--quiet", "--manifest-path",
                        os.path.join(out, "Cargo.toml")])
    if r.returncode != 0:
        sys.exit(12)
    if a.lib:
        print(f"== library crate: {out} (src/lib.rs)")
        return
    target = os.path.join(out, name)
    tdir = os.environ.get("CARGO_TARGET_DIR") or os.path.join(out, "target")
    shutil.copy(os.path.join(tdir, "release", name), target)
    print(f"== program: {target}")
    if a.c_build and not a.lib:
        parallel(lambda k, t: run(t[0], 13, cwd=t[1]), c_objs, a.jobs)
        cc = [e["clang_c"], *e["cxxflags"].split(), "-O0", *[n[2] for n in c_objs]]
        cc += [f"-L{d}" for d in a.libdirs] + [f"-l{x}" for x in a.libs] + [f"-Wl,{x}" for x in a.link_arg]
        run(cc + ["-o", os.path.join(out, name + ".c")], 13)
        print(f"== C build: {out}/{name}.c")




if __name__ == "__main__":
    main()
