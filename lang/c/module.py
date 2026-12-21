"""The C module (docs/oxlift-design.md, "A language module"): what the
shared part (core/langs.py) asks of a language."""

# the word of the command: `oxlift c ...`
NAME = "c"
# the driver: sources to Rust, a program or (--lib) crates
TRANSLATE = "lang/c/translate.py"
# its own suites (`oxlift run NAME`)
SUITES = {"c-tests": "lang/c/test.sh", "examples": "examples/run.sh"}
# its lit tests' folders: the core rules' and, as C rules, the libraries'
LIT = ("lang/c/rules", "libs")
# what its translation reads besides the translator's own commit (the
# translation store, core/tstore.py: INPUTS)
INPUTS = ("lang/c/translate.py", "lang/c/env.sh", "lang/c/rules")


def jobs(J, SMOKE, S, END):
    """Its gates: the rules' lit tests, the runtime's tests (the run's
    snapshot of it), the translator's C tests, the examples (as their C
    builds, and their Rust the committed one: a test of the translator)."""
    return [
        J("lit", "./oxlift run lit", 1, 0.5, 5, tiers=SMOKE),
        J("crt", '(cd "$G/snap/runtime" && CARGO_TARGET_DIR=$G/crt-target cargo test --release)', 1, 1, 15,
          tiers=SMOKE, jobs=2),
        J("safe", "./oxlift run c-tests", 2, 3, 40, tiers=SMOKE, jobs=4, inputs=("lang/c/tests",)),
        J("examples", "EXAMPLES_OUT=$G/examples ./oxlift run examples", 2, 3, 40, tiers=SMOKE, jobs=4,
          inputs=("examples", "README.md")),
    ]


# the system packages its toolchain needs (core/bootstrap.sh): building LLVM
PACKAGES = ("cmake", "ninja-build", "clang", "lld", "libstdc++-14-dev")
# the packages a machine without the translator needs (core/ci_setup.sh):
# a clang for the C builds the translations are compared with
CI_PACKAGES = ("clang-18", "llvm-18", "lld-18", "libclang-18-dev", "libclang-rt-18-dev", "libgcc-14-dev",
               "libstdc++-14-dev")
