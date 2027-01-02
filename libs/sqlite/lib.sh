# SQLite: the library's data (docs/oxlift-design.md, "A library"). Sourced
# by core/env.sh when the library is sqlite (`oxlift --lib sqlite`, the
# default); the shared tools read the LIB_* names, SQLite's own scripts
# (suites/) also the SQLITE_* ones.
LIB_LANG=c
LIB_TITLE=SQLite                                # in prose and commit messages
# The input: oxlift.toml (core/libtoml.py). What is translated, its sum and
# the crates' version come from it: the library's repository's file
# (OXLIFT_TOML), or the one kept here, which the gates translate.
OXLIFT_TOML=${OXLIFT_TOML:-$LIB_DIR/oxlift.toml}
eval "$(python3 "$OXLIFT/core/libtoml.py" env "$OXLIFT_TOML")" || { echo "lib.sh: $OXLIFT_TOML" >&2; return 2 2>/dev/null || exit 2; }
[ "$OXLIFT_SOURCE_NAME" = sqlite ] || { echo "lib.sh: $OXLIFT_TOML is $OXLIFT_SOURCE_NAME's, not sqlite's" >&2; return 2 2>/dev/null || exit 2; }
export OXLIFT_TOML
# The upstream release (fetch.sh: the zips' SHA3-256 as sqlite.org lists
# them): SQLite's number of the version (3.55.0: 3550000), the
# amalgamation's sum and where it is
SQLITE_VERSION=$(IFS=. read -r a b c _ <<< "$OXLIFT_SOURCE_VERSION"; printf '%d%02d%02d00' "$a" "$b" "${c:-0}")
SQLITE_AMALGAMATION_SHA3=$OXLIFT_SOURCE_SHA3
SQLITE_URL=${OXLIFT_SOURCE_URL%/*}                              # the release's folder at sqlite.org
# (the test sources' sum: sources.txt, by the version; empty for a release
# it does not list)
SQLITE_SRC_SHA3=$(awk -v v="$OXLIFT_SOURCE_VERSION" '$1 == v { print $2 }' "$LIB_DIR/sources.txt")
# rusqlite, whose tests the gate `rusqlite_api` runs on ox-rusqlite (suites/rusqlite_api.sh)
RUSQLITE_VERSION=0.44.0
RUSQLITE_SHA256=18c59678a9392184cbb205d0b162dd5a96950101ed44679c7afbe676dd6e2cb9   # rusqlite-0.44.0.crate, as the crates.io index lists
SLT_ARCHIVE_SHA256=bf6a3f90d2890aff942884a9126036a74d8f24a7b3e74d7d62bcaf95f938ffb6   # that check-in as the release asset the platform checks fetch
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
# (empty before fetch.sh has unpacked the sources)
LIB_UPSTREAM_VERSION=$(sed -n 's/^#define SQLITE_VERSION *"\(.*\)"/\1/p' "$LIB_HEADER" 2>/dev/null || true)
LIB_CRATE_VERSION=$OXLIFT_CRATES_VERSION+sqlite.$LIB_UPSTREAM_VERSION
LIB_REPO_URL=https://github.com/timur-shaikhulin/ox-sqlite
LIB_HOMEPAGE=https://oxlift.dev
# (what a search on crates.io finds them by; crates.io takes at most five
# keywords of 20 characters: core/publish_check.py)
LIB_META=("description = \"SQLite $LIB_UPSTREAM_VERSION in pure Rust, with SQLite's own API: an embedded SQL database, SQLite's code translated from C by a program. No C compiler, also for musl and static builds; no unsafe code in the crate. FTS5 and JSON included; its files are compatible with SQLite's\""
  "homepage = \"$LIB_HOMEPAGE\"" "repository = \"$LIB_REPO_URL\"" 'documentation = "https://docs.rs/ox-sqlite"'
  'keywords = ["sqlite", "embedded-database", "sql", "pure-rust", "no-unsafe"]'
  'categories = ["database-implementations", "database"]')
LIB_META2=("description = \"rusqlite ${RUSQLITE_VERSION%.*}'s API over SQLite $LIB_UPSTREAM_VERSION in pure Rust: an embedded SQL database, SQLite's code translated from C by a program. No C compiler, also for musl and static builds; no unsafe code in the crate. FTS5 and JSON included; its files are compatible with SQLite's\""
  "homepage = \"$LIB_HOMEPAGE\"" "repository = \"$LIB_REPO_URL\"" 'documentation = "https://docs.rs/ox-rusqlite"'
  'keywords = ["sqlite", "rusqlite", "embedded-database", "pure-rust", "no-unsafe"]'
  'categories = ["database"]')
LIB_TESTS=$LIB_DIR/tests/crate/sqlite3           # the crates' tests and examples
LIB_TESTS2=$LIB_DIR/tests/crate/rusqlite
LIB_EXAMPLES=$LIB_DIR/tests/crate/examples/ox-sqlite
LIB_EXAMPLES2=$LIB_DIR/tests/crate/examples/ox-rusqlite
LIB_LOCKS=$LIB_DIR/tests/crate/sqlite3           # the reports' locks (core/reports)
# The documentation of each crate's root, its page on docs.rs (core/repo.py
# fills the @NAME@ fields)
LIB_DOCS=$LIB_DIR/templates/crate/ox-sqlite.md
LIB_DOCS2=$LIB_DIR/templates/crate/ox-rusqlite.md
# In the library's repository (crates/PKG, core/library.sh) each crate's
# README is the repository's own, written by hand: where it is, from the
# package's folder
LIB_REPO_README=../../README.md
LIB_REPO_README2=../../docs/ox-rusqlite.md
# What the checks on the other platforms read of this folder
# (core/platform_gates.py; core/library.sh copies them into platform/)
LIB_PLATFORM_FILES="options suites/rusqlite_api.py tests/ext tests/slt_api tests/crate/sqlite3/rusqlite-api.txt"
# and the data they fetch, each with its sum: a line `NAME URL SUM`
lib_platform_data() {
  echo "sqlite-amalgamation $SQLITE_URL/sqlite-amalgamation-$SQLITE_VERSION.zip sha3-256:$SQLITE_AMALGAMATION_SHA3"
  echo "sqlite-src $SQLITE_URL/sqlite-src-$SQLITE_VERSION.zip sha3-256:$SQLITE_SRC_SHA3"
  echo "rusqlite https://static.crates.io/crates/rusqlite/rusqlite-$RUSQLITE_VERSION.crate sha256:$RUSQLITE_SHA256"
  # (the check-in's tree as one archive, a release's asset of oxlift's
  # repository: the check-out in $WORK/sqlite/slt without Fossil's own
  # files, tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0,
  # xz; sqlite.org's own tarball service refuses automated fetches under
  # load)
  echo "sqllogictest https://github.com/timur-shaikhulin/oxlift/releases/download/data-sqllogictest-${SLT_CHECKIN:0:10}/sqllogictest-${SLT_CHECKIN:0:10}.tar.xz sha256:$SLT_ARCHIVE_SHA256"
}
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
# repository (fetch.sh), clang 18 for C's PGO build (suites/pgo.sh), valgrind
# for the count of locked instructions (tests/crate/rusqlite/own_connection.rs)
LIB_PACKAGES="tcl8.6-dev fossil clang-18 libclang-rt-18-dev valgrind"
