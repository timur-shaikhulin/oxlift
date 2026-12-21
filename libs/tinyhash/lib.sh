# tinyhash: a second, tiny library: its data is all oxlift
# needs to make and check its crate (core/crate.sh; the gate
# tinyhash_crate). No rules, no Level 2, no suites, no repository.
LIB_LANG=c
LIB_TITLE=tinyhash
LIB_VERSION=1
LIB_SRC=$LIB_DIR/src
LIB_SOURCES=$LIB_SRC/tinyhash.c
LIB_HEADER=$LIB_SRC/tinyhash.h
LIB_FLAGS=-w
LIB_CRATE=ox-tinyhash
LIB_UPSTREAM_VERSION=1.0.0
LIB_CRATE_VERSION=0.1.0
LIB_META=("description = \"tinyhash, a test library, translated to safe Rust\"")
LIB_TESTS=$LIB_DIR/tests
