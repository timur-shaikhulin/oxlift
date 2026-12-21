# Common settings for the scripts (sourced). Everything that influences the
# generated code or the binaries is fixed here or in toolchain.lock.
OXLIFT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
. "$OXLIFT/toolchain.lock"
# Where the translator's toolchain and the libraries' sources live
# (core/bootstrap.sh, core/fetch.sh): $WORK/<language toolchain>, $WORK/<library>.
WORK=${OXLIFT_WORK:-$(dirname "$OXLIFT")}
export OXLIFT WORK
PY=python3
# The library (libs/LIB: docs/oxlift-design.md, "A library"): OXLIFT_LIB,
# default libs/DEFAULT's; its lib.sh gives the LIB_* names the shared
# tools read (and its own scripts' names).
OXLIFT_LIB=${OXLIFT_LIB:-$(cat "$OXLIFT/libs/DEFAULT")}
LIB_DIR=$OXLIFT/libs/$OXLIFT_LIB
[ -f "$LIB_DIR/lib.sh" ] || { echo "env.sh: no library $OXLIFT_LIB (libs/*/lib.sh)" >&2; return 2 2>/dev/null || exit 2; }
. "$LIB_DIR/lib.sh"
export OXLIFT_LIB LIB_DIR
# The library's language (lang/LANG: its toolchain's settings, and
# LANG_TRANSLATOR, LANG_RUNTIME and LANG_TOOLS for the shared tools: the
# translator, the runtime its translations use, the tools whose builds
# decide the results)
LANG_DIR=$OXLIFT/lang/$LIB_LANG
[ -f "$LANG_DIR/env.sh" ] || { echo "env.sh: $OXLIFT_LIB's language '$LIB_LANG' is not known; known: $(cd "$OXLIFT/lang" && ls -d */ | tr -d / | tr '\n' ' ')" >&2; return 2 2>/dev/null || exit 2; }
. "$LANG_DIR/env.sh"
export LANG_DIR
# Reproducible inputs: no absolute paths in __FILE__ or debug info, a fixed
# __DATE__/__TIME__, a fixed baseline CPU on both sides.
export SOURCE_DATE_EPOCH=0
# Cargo offline (the dependencies this machine has fetched before): the
# gates' builds take nothing new from crates.io. OXLIFT_CARGO_OFFLINE=
# (empty): online, for a machine that has fetched nothing yet (a CI's runner)
export CARGO_OFFLINE=${OXLIFT_CARGO_OFFLINE---offline}
# every rustc under one memory budget the user's processes share: tests use
# the whole machine at once, a large build waits until its memory fits
# (core/rustc_mem.py; docs/gates-design.md)
export RUSTC_WRAPPER=$OXLIFT/core/rustc_mem.py
export PYTHONHASHSEED=0
# (the gates read what cargo and rustc say: no colours in it, whatever a CI sets)
export CARGO_TERM_COLOR=never
# rustc's allocator (jemalloc) returns freed pages to the OS after a delay;
# on large crates (SQLite: 50 MB of Rust) it then faults them back in all
# the time and spends 90% of its time in the kernel (18 min instead of 1).
# Never purging fixes that; it changes nothing in what rustc produces.
export MALLOC_CONF=dirty_decay_ms:-1,muzzy_decay_ms:-1

