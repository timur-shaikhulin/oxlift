# SQLite: the library's data (docs/oxlift-design.md, "A library"). Sourced
# by core/env.sh when the library is sqlite (`oxlift --lib sqlite`, the
# default); the shared tools read the LIB_* names, SQLite's own scripts
# (suites/) also the SQLITE_* ones.
LIB_LANG=c
LIB_TITLE=SQLite                                # in prose and commit messages
# The upstream release (fetch.sh: the zips' SHA3-256 as sqlite.org lists them)
SQLITE_VERSION=3550000                                        # SQLite 3.55.0
SQLITE_AMALGAMATION_SHA3=d1ae05ff834bde94ce8d795034d3727ea12fae09711b96703539ba580b824214
SQLITE_SRC_SHA3=1f452f4ec87773effe57e6cb21a437383b90837d4ad68873de3cecca3c193f0f
# rusqlite, whose tests the gate `rusqlite_api` runs on ox-rusqlite (suites/rusqlite_api.sh)
RUSQLITE_VERSION=0.43.0
RUSQLITE_SHA256=f172c4812a19b26d1c23cdb0070e69db335503dfa378b910eb857386e5b8beba   # rusqlite-0.43.0.crate, as the crates.io index lists
SLT_CHECKIN=ab599cbdd0976a63c5cfc7755588f716a7621f27         # sqllogictest (fossil https://sqlite.org/sqllogictest), 2026-10-07: the gate `slt`
LIB_VERSION=$SQLITE_VERSION
# What is translated: the amalgamation (fetch.sh puts it there)
LIB_SRC=$WORK/sqlite/sqlite-amalgamation-$SQLITE_VERSION
LIB_SOURCES=$LIB_SRC/sqlite3.c
LIB_HEADER=$LIB_SRC/sqlite3.h
# SQLite's compile-time options (options: one configuration, D7):
# SQLITE_CRATE_OPTIONS for every translation of it, the safe engine's own
# among them (the file's last section, D50), also SQLITE_SAFE_OPTIONS alone
# (for a script with options of its own: fuzzcheck's, the shell's)
SQLITE_SAFE_OPTIONS=$(sed -n '/^# safe engine only/,$p' "$LIB_DIR/options" | grep -v '^#' | tr '\n' ' ')
SQLITE_CRATE_OPTIONS="$(sed '/^# safe engine only/,$d' "$LIB_DIR/options" | grep -v '^#' | tr '\n' ' ') $SQLITE_SAFE_OPTIONS"
LIB_FLAGS="-w -I$LIB_SRC $SQLITE_CRATE_OPTIONS"
# The rules (LIB_DIR/sqlite.rules.cpp, compiled into clang)
LIB_RULES=sqlite
# The crates
LIB_CRATE=ox-sqlite
LIB_CRATE2=ox-rusqlite                          # Level 2: rusqlite's API
# (empty before fetch.sh or prepare.sh has unpacked the sources)
LIB_UPSTREAM_VERSION=$(sed -n 's/^#define SQLITE_VERSION *"\(.*\)"/\1/p' "$LIB_HEADER" 2>/dev/null || true)
LIB_CRATE_VERSION=0.1.0+sqlite.$LIB_UPSTREAM_VERSION
LIB_REPO_URL=https://github.com/timur-shaikhulin/ox-sqlite
LIB_META=("description = \"SQLite $LIB_UPSTREAM_VERSION translated to safe Rust by oxlift, with SQLite's own API\""
  "repository = \"$LIB_REPO_URL\"" 'keywords = ["sqlite", "database", "sql", "safe", "translation"]'
  'categories = ["database"]')
LIB_META2=("description = \"rusqlite's API over SQLite $LIB_UPSTREAM_VERSION translated to safe Rust by oxlift\""
  "repository = \"$LIB_REPO_URL\"" 'keywords = ["sqlite", "database", "sql", "safe", "rusqlite"]'
  'categories = ["database"]')
LIB_TESTS=$LIB_DIR/tests/crate/sqlite3           # the crates' tests and examples
LIB_TESTS2=$LIB_DIR/tests/crate/rusqlite
LIB_EXAMPLES=$LIB_DIR/tests/crate/examples/ox-sqlite
LIB_EXAMPLES2=$LIB_DIR/tests/crate/examples/ox-rusqlite
LIB_LOCKS=$LIB_DIR/tests/crate/sqlite3           # the reports' locks (core/reports)
LIB_README=$LIB_DIR/templates/crate/ox-sqlite.md
LIB_README2=$LIB_DIR/templates/crate/ox-rusqlite.md
# The upstream's notice, kept with the translation: sqlite3.h's first
# comment (its public-domain dedication and blessing)
LIB_NOTICE=NOTICE-SQLITE
LIB_NOTICE_CHECK='May you do good and not evil'
lib_notice() {
  echo "ox-sqlite is a translation of SQLite $SQLITE_VERSION (https://sqlite.org) to Rust"
  echo "by oxlift, and ox-rusqlite is built on it. SQLite is in the public domain;"
  echo "its notice, from sqlite3.h:"
  echo
  sed -n '1,/^\*\*\*\*\*/p' "$LIB_HEADER"
}
# Level 2's features checked to build (rusqlite's names)
LIB_FEATURES2=bundled-full,session,preupdate_hook,cache
LIB_HEADER_DOCS=$LIB_DIR/header_docs.py          # its header's documentation
# the system packages its suites need (core/bootstrap.sh): TCL for its TCL
# tests over the safe API (suites/tcl_eval.sh), fossil for sqllogictest's
# repository (fetch.sh)
LIB_PACKAGES="tcl8.6-dev fossil clang-18 libclang-rt-18-dev"   # (clang 18: C's PGO build, suites/pgo.sh)
