<!-- The datasets of the generated repository's gates (gates/data/DATA.md):
libs/sqlite/data.sh fills it. -->

# The gates' datasets

Every input of the gates that is not generated, as its origin publishes
it. `SHA256SUMS` lists every file; `libs/sqlite/prepare.sh` checks them all
(and each origin's own sums, below) before it unpacks anything.

| Folder | What | Origin | Its own check | Licence |
| --- | --- | --- | --- | --- |
| `sqlite/` | SQLite @SQLITE_VERSION@: the amalgamation and the full sources (fuzzcheck's databases, the test programs, the C the translations are compared with) | [sqlite.org/download.html](https://sqlite.org/download.html) | SHA3-256 `@SQLITE_SHA3@` (amalgamation) and the source zip's, as sqlite.org lists them (toolchain.lock) | public domain |
| `sqllogictest/` | sqllogictest at check-in `@SLT_CHECKIN_SHORT@`: its driver and its 622 test files (1.1 GB unpacked), as zstd chunks of one tar | [sqlite.org/sqllogictest](https://sqlite.org/sqllogictest), check-in `@SLT_CHECKIN@` | Fossil's `manifest` (in the tar): every file's hash | MIT, BSD, CC0 or GPL, at your choice (its COPYRIGHT.md) |
| `crates/` | rusqlite @RUSQLITE_VERSION@ (its test suite, run on ox-rusqlite) | [crates.io](https://crates.io) | the SHA-256 the crates.io index lists | MIT |

From outside the repository the gates take only: crates.io, for the Rust
dependencies their packages name (pinned by Cargo.lock, which Cargo checks);
a C compiler (clang), for the C builds the translations are compared with;
zstd and the system's usual tools (`core/ci_setup.sh` installs
them on Ubuntu 24.04).
