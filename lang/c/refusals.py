#!/usr/bin/env python3
"""What the translator refuses (docs/safe.md): for each kind of thing it has no
rule for, a small program with one planted, which must stop the translation
with an error that names it; and programs beside them that must pass, so that
an error is the planted thing's. Run by the gate `refusals`.

  ./oxlift run refusals [WORD]     (only the cases with WORD in their name)
"""
import concurrent.futures
import os
import shlex
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
MAIN = "int main(void) { return 0; }\n"
LL = 'target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"\n' \
     'target triple = "x86_64-unknown-linux-gnu"\ndefine i32 @main() {\n  ret i32 0\n}\n'

# (name, what the error must say or None, the program: C, or LLVM IR for what
# clang makes of no small C; clang's flags beside the translation's; ir-rust's)
CASES = [
    ("nothing planted", None, "#include <stdio.h>\n#include <stdarg.h>\n"
     "struct s { long a, b, c; }; static struct s g = {1, 2, 3};\n"
     "__attribute__((noinline)) static long f(struct s x, volatile int *p) { *p += 1; return x.a + *p; }\n"
     "__attribute__((noinline)) static int v(int n, ...) { va_list a; va_start(a, n); int r = va_arg(a, int); va_end(a); return r; }\n"
     "__attribute__((weak)) int w(int x) { return x / 3; }\n"
     "_Thread_local int t; _Alignas(64) char buf[64];\n"
     "int main(int n, char **s) { volatile int k = n; __atomic_add_fetch(&t, 1, __ATOMIC_SEQ_CST);\n"
     "  printf(\"%ld %d %d %d\\n\", f(g, &k), v(1, n), w(n), t + buf[n]); return 0; }\n"),
    ("IR with nothing planted", None, LL),
    ("a vector of a copied struct, on two ways into a block", None,
     LL + "define void @f(i1 %c, ptr %p, ptr %q) {\n  %a = load <3 x i64>, ptr %p\n  br i1 %c, label %x, label %y\nx:\n"
     "  %b = load <3 x i64>, ptr %q\n  br label %y\ny:\n  %v = phi <3 x i64> [ %a, %0 ], [ %b, %x ]\n"
     "  store <3 x i64> %v, ptr %p\n  store <3 x i64> %v, ptr %q\n  ret void\n}\n"),
    # types
    ("a vector", "type <4 x i32> is not handled",
     "typedef int v4 __attribute__((vector_size(16)));\n__attribute__((noinline)) v4 f(v4 a, v4 b) { return a + b; }\n" + MAIN),
    ("two floats in a struct by value", "type <2 x float> is not handled",
     "struct p { float x, y; };\n__attribute__((noinline)) float f(struct p a) { return a.x * a.y; }\n" + MAIN),
    ("long double", "type x86_fp80 is not handled", "long double f(long double x) { return x * 2; }\n" + MAIN),
    ("_Float16", "type half is not handled", "_Float16 g; void f(void) { g = g * g; }\n" + MAIN),
    ("an integer of more than 128 bits", "type i256 is not handled",
     "void f(_BitInt(256) *p) { *p = *p * 3 + 1; }\n" + MAIN),
    ("another address space", "type ptr addrspace(256) is not handled",
     "int f(int __seg_gs *p) { return *p; }\n" + MAIN),
    ("a variable of another address space", "address space 256 is not handled: g",
     "extern int __seg_gs g;\nint f(void) { return g; }\n" + MAIN),
    # structs in memory
    ("a struct as a variadic argument", "a struct as a variadic argument, passed in memory, is not handled, in g",
     "#include <stdarg.h>\nstruct s { long a, b, c; };\n__attribute__((noinline)) long f(int n, ...) {\n"
     "  va_list a; va_start(a, n); struct s x = va_arg(a, struct s); va_end(a); return x.b; }\n"
     "long g(struct s *p) { return f(1, *p); }\n" + MAIN),
    ("a struct by value to a function of others", "a struct passed by value to other",
     "struct s { long a, b, c; };\nint other(struct s x);\nint g(struct s *p) { return other(*p); }\n" + MAIN),
    # attributes, calling conventions, calls
    ("setjmp", "a function that returns twice (setjmp, vfork) has no safe Rust, of _setjmp",
     "#include <setjmp.h>\njmp_buf b; int f(void) { return setjmp(b); }\n" + MAIN),
    ("longjmp", "a call to longjmp in f", "#include <setjmp.h>\nextern jmp_buf b; void f(void *p) { longjmp(p, 1); }\n" + MAIN),
    ("a naked function", "attribute naked is not handled, of f",
     "__attribute__((naked)) void f(void) { __asm__(\"ret\"); }\n" + MAIN),
    ("floating point's environment", "attribute strictfp is not handled",
     "#pragma STDC FENV_ACCESS ON\ndouble f(double a, double b) { return a / b; }\n" + MAIN),
    ("flushed denormals", "attribute denormal_fpenv", "double f(double a, double b) { return a / b; }\n" + MAIN,
     "-fdenormal-fp-math=preserve-sign"),
    ("an attribute it has not heard of", 'attribute "a-new-one" is not handled, of f',
     LL + 'define void @f() "a-new-one" {\n  ret void\n}\n'),
    ("an attribute of a parameter", "attribute nest is not handled, of f", LL + "define void @f(ptr nest %p) {\n  ret void\n}\n"),
    ("an attribute of a call", "attribute swiftself is not handled, in a call",
     LL + "define void @f(ptr %g, ptr %p) {\n  call void %g(ptr swiftself %p)\n  ret void\n}\n"),
    ("a calling convention", "calling convention 79 is not handled, of f",
     "__attribute__((ms_abi)) int f(int a) { return a; }\n" + MAIN),
    ("a call that must be a tail call", "a call that must be a tail call is not handled, in f",
     "__attribute__((noinline)) int g(int a);\nint f(int a) { __attribute__((musttail)) return g(a); }\n"
     "int g(int a) { return a ? f(a - 1) : 0; }\n" + MAIN),
    ("an operand bundle", "operand bundle kcfi is not handled, in f",
     "int f(int (*g)(int)) { return g(1); }\n" + MAIN, "-fsanitize=kcfi"),
    ("inline assembly", "inline assembly in f", "int f(int a) { __asm__(\"incl %0\" : \"+r\"(a)); return a; }\n" + MAIN),
    # instructions, constants, intrinsics
    ("compare and exchange", "instruction cmpxchg is not handled, in f",
     "int f(int *p) { return __sync_bool_compare_and_swap(p, 1, 2); }\n" + MAIN),
    ("an atomic operation", "atomicrmw nand is not handled, in f",
     "int f(int *p) { return __atomic_fetch_nand(p, 5, __ATOMIC_SEQ_CST); }\n" + MAIN),
    ("a computed goto", "terminator indirectbr is not handled, in f",
     "int f(int n) { static void *t[] = {&&a, &&b, &&c}; goto *t[n]; a: return 5; b: n *= 3; goto *t[n & 1]; c: return n; }\n" + MAIN),
    ("an exception's cleanup", "terminator invoke is not handled",
     "void g(void); void c(int *p) { g(); }\nvoid f(void) { __attribute__((cleanup(c))) int x = 0; g(); }\n" + MAIN, "-fexceptions"),
    ("an intrinsic", "intrinsic llvm.returnaddress.p0 is not handled", "void *f(void) { return __builtin_return_address(0); }\n" + MAIN),
    ("an intrinsic of an odd width", "intrinsic llvm.bswap.i48 is not handled",
     LL + "define i48 @f(i48 %x) {\n  %r = call i48 @llvm.bswap.i48(i48 %x)\n  ret i48 %r\n}\n"),
    ("a checked addition of an odd width", "intrinsic llvm.uadd.with.overflow.i65 is not handled",
     LL + "define i1 @f(i65 %x) {\n  %r = call {i65, i1} @llvm.uadd.with.overflow.i65(i65 %x, i65 1)\n"
     "  %o = extractvalue {i65, i1} %r, 1\n  ret i1 %o\n}\n"),
    ("a fused multiply and add", "intrinsic llvm.fmuladd.f64 is not handled",
     "__attribute__((target(\"fma\"))) double f(double a, double b, double c) { return a * b + c; }\n" + MAIN),
    ("a variadic argument of a type", "a variadic argument of type float is not handled, in f",
     LL + "define i32 @v(i32 %n, ...) {\n  ret i32 0\n}\ndefine void @f() {\n  call i32 (i32, ...) @v(i32 1, float 1.0)\n  ret void\n}\n"),
    ("half an address", "ptrtoint (ptr @a to i32) is not handled", LL + "@a = global i32 1\n@b = global i32 ptrtoint (ptr @a to i32)\n"),
    ("a local's alignment", "a local aligned to 64 bytes is not handled, in f",
     "void g(void *);\nvoid f(void) { _Alignas(64) char b[64]; g(b); }\nvoid g(void *p) { *(volatile char *)p = 1; }\n" + MAIN,
     "-fno-inline"),
    ("signatures of one name", "have one name",
     LL + "define void @f(ptr %g) {\n  call void %g({{i64, i64}} zeroinitializer)\n  call void %g({{i64}, i64} zeroinitializer)\n  ret void\n}\n"),
    # what a module has beside functions
    ("a constructor", "llvm.global_ctors is not handled: functions that run before main",
     "int x;\n__attribute__((constructor)) static void f(void) { x = 1; }\n" + MAIN),
    ("a destructor", "llvm.global_dtors is not handled: functions that run after main",
     "int x;\n__attribute__((destructor)) static void f(void) { x = 1; }\n" + MAIN, "-fno-use-cxa-atexit -fno-register-global-dtors-with-atexit"),
    ("a section the system runs", "section .init_array is not handled: p",
     "static void f(void) {}\n__attribute__((section(\".init_array\"), used)) void (*p)(void) = f;\n" + MAIN),
    ("assembly beside the functions", "inline assembly outside a function", "__asm__(\".globl z\");\n" + MAIN),
    ("an ifunc", "ifunc f is not handled",
     "static int one(void) { return 1; }\nstatic void *pick(void) { return one; }\nint f(void) __attribute__((ifunc(\"pick\")));\n" + MAIN),
    ("a weak function that is nowhere", "weak symbol maybe is not defined",
     "__attribute__((weak)) int maybe(void);\nint f(void) { return maybe ? maybe() : 0; }\n" + MAIN),
    ("a variable that is nowhere", "variable environ is defined nowhere", "extern char **environ;\nchar *f(void) { return environ[0]; }\n" + MAIN),
    ("the ends of a section", "variable __start_tab is defined nowhere",
     "__attribute__((section(\"tab\"), used)) int a = 1;\nextern int __start_tab[];\nint f(void) { return __start_tab[0]; }\n" + MAIN),
    ("an alias into an object", "alias b into the middle of an object is not handled",
     LL + "@a = global [2 x i32] [i32 1, i32 2]\n@b = alias i32, getelementptr (i8, ptr @a, i64 4)\n"),
    ("a thread's variable in a library", "thread_local variable t is not handled in a library",
     "_Thread_local int t;\nint f(void) { return ++t; }\n", "", "--lib --crt=crate::crt"),
    ("a variable of others' making", "externally initialized variable g is not handled", LL + "@g = externally_initialized global i32 1\n"),
    ("data before a function", "data before a function", LL + "define void @f() prefix i32 7 {\n  ret void\n}\n"),
    ("a machine of 32 bits", "is not handled, in", "int f(int a) { return a; }\n" + MAIN, "-m32"),
    ("another machine", "target aarch64-unknown-linux-gnu is not handled", LL.replace("x86_64", "aarch64")),
]

# (the same, of a library: its files, of which a.h is the API; `./oxlift c --lib`)
LIB_CASES = [
    ("a header's enums", None, {
        "a.h": '#include "b.h"\nenum color { RED, GREEN = 5 };\ntypedef enum { ONE = -1 } num_t;\nenum { ALONE = 3 };\n'
               "enum size grow(enum color c, num_t n);\n",
        "b.h": "#ifndef B_H\n#define B_H\nenum size { SMALL, BIG = 0x80000000 };\n#define LIMIT 9\n#endif\n",
        "a.c": '#include "a.h"\nenum size grow(enum color c, num_t n) { return c == GREEN && n == ONE ? BIG : SMALL; }\n'},
     ("color_GREEN: u32 = 5", "num_t_ONE: i32 = -1", "ALONE: u32 = 3", "size_BIG: u32 = 2147483648", "LIMIT: i32 = 9")),
    ("a constant of two values", "the constant LIMIT has two values", {
        "a.h": "#define LIMIT 9\nint f(int a);\n", "b.h": "#define LIMIT 10\nint g(int a);\n",
        "a.c": '#include "a.h"\nint f(int a) { return a; }\nint g(int a) { return a; }\n'}, ()),
    ("an integer of an odd width in the API", "in '!cir.func<(!cir.int<s, 24, bitint>)", {
        "a.h": "_BitInt(24) f(_BitInt(24) a);\n", "a.c": '#include "a.h"\n_BitInt(24) f(_BitInt(24) a) { return a - 1; }\n'}, ()),
    ("two symbols of one name", "two symbols of the name helper_tu1", {
        "a.h": "int f(int a);\n",
        "a.c": '#include "a.h"\n__attribute__((noinline)) static int helper(int a) { return a + 1; }\n'
               "int helper_tu1(int a) { return a; }\nint f(int a) { return helper(a); }\n",
        "b.c": "__attribute__((noinline)) static int helper(int a) { return a + 2; }\nint g(int a) { return helper(a); }\n"}, ()),
]


def env():
    out = subprocess.run(["bash", "-c", f'. "{ROOT}/core/env.sh" && printf "%s\\0" "$CLANG_C" "$CXXFLAGS_FIXED" "$IRFLAGS" "$IR_RUST"'],
                         stdout=subprocess.PIPE, check=True).stdout.decode().split("\0")
    return out[0], shlex.split(out[1]) + shlex.split(out[2]), out[3]


def verdict(name, want, rc, said, more=""):
    if want is None:
        ok = rc == 0 and not more
    else:
        # (refused: not ended by a signal, which subprocess gives as a negative code)
        ok = rc > 0 and want in said
    lines = [x for x in said.splitlines() if "error" in x or "ir-rust:" in x or "cir-rust:" in x or "oxlift:" in x]
    first = next((x for x in lines if want and want in x), (lines or ["nothing said"])[0])
    return ok, f"{'pass' if ok else 'FAIL'} {name}: " + (f"exit {rc}: {more or first}" if want or not ok else "translated")


def program(e, case):
    name, want, text, *more = case
    flags, args = (more + ["", ""])[:2]
    cc, ccflags, ir_rust = e
    with tempfile.TemporaryDirectory(prefix="refusals-") as d:
        src = os.path.join(d, "a.ll" if text.startswith("target ") else "a.c")
        with open(src, "w") as f:
            f.write(text)
        if src.endswith(".c"):
            r = subprocess.run([cc, *ccflags, "-w", *shlex.split(flags), "-c", src, "-o", d + "/a.bc"], stderr=subprocess.PIPE, text=True)
            if r.returncode:
                return False, f"FAIL {name}: clang: {r.stderr.strip().splitlines()[0]}"
            src = d + "/a.bc"
        r = subprocess.run([ir_rust, *shlex.split(args), src, "-o", d + "/out"], stderr=subprocess.PIPE, text=True)
        return verdict(name, want, r.returncode, r.stderr)


def library(e, case):
    name, want, files, consts = case
    with tempfile.TemporaryDirectory(prefix="refusals-") as d:
        for n, text in files.items():
            with open(os.path.join(d, n), "w") as f:
                f.write(text)
        heads = [x for n in ("a.h", "b.h") if n in files and (n == "a.h" or '"b.h"' not in files["a.h"])
                 for x in ("--api-header", os.path.join(d, n))]
        # (what must pass is compiled too: a type of no name is rustc's to find)
        r = subprocess.run([os.path.join(ROOT, "oxlift"), "c", "--lib", *heads, "-o", d + "/out", "--name", "planted",
                            *(["--no-build"] if want else []), *(os.path.join(d, n) for n in files if n.endswith(".c"))],
                           stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        missing = []
        if want is None and r.returncode == 0:
            with open(d + "/out/src/api_consts.rs") as f:
                have = f.read()
            missing = [c for c in consts if f"pub const {c};" not in have]
        return verdict(name, want, r.returncode, r.stdout, f"no constant {', '.join(missing)}" if missing else "")


def main(a):
    e = env()
    word = a[0] if a else ""
    todo = [(program, c) for c in CASES if word in c[0]] + [(library, c) for c in LIB_CASES if word in c[0]]
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS") or os.cpu_count())) as ex:
        got = list(ex.map(lambda x: x[0](e, x[1]), todo))
    for _, line in got:
        print(line)
    bad = sum(not ok for ok, _ in got)
    print(f"== {len(got) - bad} passed, {bad} failed")
    return 1 if bad or not got else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
