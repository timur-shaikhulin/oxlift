"""The C module (docs/oxlift-design.md, "A language module"): what the
shared part (core/langs.py) asks of a language."""

# the word of the command: `oxlift c ...`
NAME = "c"
# the driver: sources to Rust, a program or (--lib) crates
TRANSLATE = "lang/c/translate.py"
# its own suites (`oxlift run NAME`)
SUITES = {"c-tests": "lang/c/test.sh", "refusals": "lang/c/refusals.py", "examples": "examples/run.sh"}
# its lit tests' folders: the core rules' and, as C rules, the libraries'
LIT = ("lang/c/rules", "libs")


def jobs(J, SMOKE, S, END):
    """Its gates: the rules' lit tests, the runtime's tests (the run's
    snapshot of it), the translator's C tests, what it refuses (a planted
    case of each kind), the examples (as their C builds, and their Rust the
    committed one: a test of the translator)."""
    return [
        J("lit", "./oxlift run lit", 1, 0.5, 5, tiers=SMOKE),
        J("crt", '. ./toolchain.lock; (cd "$G/snap/runtime" && export CARGO_TARGET_DIR=$G/crt-target; cargo test --release && cargo test --release --features byte_range_locks '
          # (its own numbers for the system are the system's: host.rs, same_numbers)
          '&& for t in $CRATE_TARGETS; do case $t in *windows*) ;; *) cargo check --tests --target $t || exit 1;; esac; done)', 1, 1, 25,
          tiers=SMOKE, jobs=2),
        J("safe", "./oxlift run c-tests", 2, 3, 40, tiers=SMOKE, jobs=4, inputs=("lang/c/tests",)),
        J("refusals", "./oxlift run refusals", 1, 1, 20, tiers=SMOKE, jobs=2),
        J("examples", "EXAMPLES_OUT=$G/examples ./oxlift run examples", 2, 3, 40, tiers=SMOKE, jobs=4,
          inputs=("examples", "README.md")),
    ]


# the system packages its toolchain needs (core/bootstrap.sh): building LLVM
PACKAGES = ("cmake", "ninja-build", "clang", "lld", "libstdc++-14-dev")
