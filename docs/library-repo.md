# A library's repository

How a translated library is kept in a repository of its own (`ox-sqlite`
is the first), made from one input and checked by oxlift's images. The
same layout serves every library; only the input's `[source]` differs.

```
ox-sqlite/
├── oxlift.toml      the input
├── crates/          the translation: ox-sqlite/, ox-rusqlite/
├── platform/        the platform checks' script, tests and data.lock
├── reports/         the gates' results: status.json, STATUS.md
├── README.md, docs/, examples/    written by hand
└── .github/         calls oxlift's shared workflow
```

## The input: oxlift.toml

```toml
[source]
name    = "sqlite"
version = "3.55.0"
url     = "https://sqlite.org/2026/sqlite-amalgamation-3550000.zip"
sha3    = "..."        # the sum sqlite.org publishes

[images]
oxlift = "ghcr.io/timur-shaikhulin/oxlift@sha256:..."
gates  = "ghcr.io/timur-shaikhulin/oxlift-gates@sha256:..."

[crates]
version = "0.1.0"      # written into each Cargo.toml by the translator
```

`core/libtoml.py` reads and checks it. `[source] name` is the library's
folder here (`libs/NAME`: its rules, tests and data); the version, the sum
and the crates' version come from the file and nowhere else
(`libs/sqlite/lib.sh` evaluates it; `libs/sqlite/oxlift.toml` is the copy
oxlift's own gates translate, `OXLIFT_TOML` names another). The images
are named by digest, never by a tag.

## The zones

| Zone | Written by | Checked how |
| --- | --- | --- |
| `oxlift.toml` | a pull request | `core/libtoml.py check`; the source's sum when it is fetched |
| `crates/`, `platform/` | `./oxlift library -o DIR` only | `./oxlift library --check DIR`: translated again, byte-identical; then the gates and the platform checks |
| `reports/` | `core/reports.py write DIR`, by the pipeline that changes `crates/` | `core/reports.py check DIR`: its versions and digests are oxlift.toml's, STATUS.md is exactly what status.json gives, no gate in it failed |
| `README.md`, `docs/`, `examples/` | people and agents | `core/written.py DIR`: links, headings, the source's version in the text, the examples built and run on `crates/`, the READMEs' code blocks run as tests (`docs/readme-tests`), the texts that change with a release well formed ("A release") |

`./oxlift library -o DIR` fetches the source, checks its sum, translates
it (`core/crate.sh` with `CRATE_LAYOUT=repo`) and writes `DIR/crates/PKG`
(the manifest, the licences, `NOTICE`, the upstream's notice, `src/`,
`tests/`) and `DIR/platform/` (`core/platform_gates.py`, `toolchain.lock`,
the library's `LIB_PLATFORM_FILES`, and `data.lock`: each dataset's URL
and sum). A crate's `readme` is the repository's own file
(`../../README.md`), so the translation has nothing in it that a change
of the text changes; its documentation's first lines are its description.

`reports/status.json` holds what passed, the speed against C (times and
instructions: a run's times move with the machine, the instructions by
less than 1%, so a change between versions is read from the
instructions), the crates' weight and the platforms; `STATUS.md` is made
from it.

## The images

Two container images on GHCR, built from one commit of oxlift by
`.github/workflows/images.yml` (`images/Dockerfile`) and carrying its
version (`VERSION`, `oxlift --version`):

| Image | Holds |
| --- | --- |
| `ghcr.io/timur-shaikhulin/oxlift` | the translator: clang with oxlift's patch, `ir-rust`, `cir-rust`, the rules compiled in, bindgen, the driver, the pinned Rust; LLVM's licence and oxlift's NOTICE in `/opt/oxlift` |
| `ghcr.io/timur-shaikhulin/oxlift-gates` | `FROM` the first: what the gates need besides |

The long stage, LLVM with the translators, is built from the folder
`images/context.sh` makes (the pinned versions, the patch, the rules, its
script) and is kept as a layer in the registry: a version that changes
none of them does not compile LLVM. When one changes, the compilations go
through sccache, whose store is GitHub's cache, so only what changed is
compiled.

Tags are the version and the commit (`sha-...`); the workflow stops
rather than move a version's tag. The datasets are not in the images: the
gates fetch them and check their sums.

oxlift's version says what a release does to the libraries' translated
code: a patch changes no library's code (byte-identical), a minor changes
code and not the crates' behaviour or public API, a major needs an action
(the public API, the format of `oxlift.toml` or of the rules). While the
version is `0.y.z`, `0.y` plays the part of major.

## The CI of a library's repository

One workflow, `.github/workflows/library.yml` here, which the library's
own CI calls:

1. the source is fetched and its sum checked;
2. it is translated with the `oxlift` image;
3. `crates/` and `platform/` must be byte-identical to the translation;
4. the gates run with the `gates` image, one group a runner;
5. the platform checks run on Linux ARM64, macOS ARM64 and Windows x86-64,
   and `musl` on both Linux machines, from `platform/`;

and the hand-written zone's checks. Where the CI is started by hand or by
another workflow (the factory's and the release's pull requests: GitHub
starts none for a pull request a workflow opens), the library's `ci.yml`
writes its result on the commit as the status `CI passed`, which the
ruleset counts. A job GitHub found no machine for (macOS, at times)
is started again by itself (`retry.yml`); a job that ran and failed is
not. A pull request that touches only that
zone skips 1 to 5. The last job, `CI passed`, is the one a ruleset
requires.

A library's own workflows name the shared ones by commit, never by branch.

## The factory

`.github/workflows/factory.yml`, called every night: when the images of
oxlift's `VERSION` are newer than the ones `oxlift.toml` names, or the
library's source has a newer release (`libs/NAME/latest.py`), it changes
the input, translates, runs the gates and the benchmark, writes
`reports/`, adds a line to the changelog and opens a pull request that
merges by itself when `CI passed` is green. A run that fails opens an
issue labelled `factory` (or adds to the open one) with a link to its
logs, and so does a CI that fails on the factory's pull request
(`retry.yml`). GitHub tells no workflow of the end of a CI that a workflow
started, so that CI's last job starts the library's `retry.yml` itself.

## What the crates stand on

`.github/workflows/dependencies.yml`, called every night, looks at the
dependencies' newest versions, the ones a user's cargo takes today: more
`unsafe` than oxlift's list has (`core/no_unsafe.sh check --newest`), and
known problems in the RustSec database (`core/advisories.sh`). A finding
opens an issue labelled `dependencies`, once. No pull request waits for it.

## A release

Merging into `main` is not a release. After a merge, and every night for
the merges the factory made, `.github/workflows/release.yml` keeps one pull request, "Release X.Y.Z",
up to date: the crates' next version (the present one, if it was never
released), the changelog's unreleased part closed under it, and `README.md`
and `docs/` as they are from the release on. It never
merges by itself. Its CI fails while an issue labelled `likelihood:high`
is open, and until QA (the input `qa` of `library.yml`: a repository
whose `qa.yml` has a job "Checked COMMIT") has passed on the commit of
`main` it releases. Merging it starts the
publication, which waits for the owner's approval in the environment
`release`: the tag, the GitHub release and, where the repository's
variable `CRATES_IO` is `true`, the crates on crates.io.

If a publication stops half way (the tag is there, a crate is not on
crates.io), remove the cause, then start `release.yml` by hand or merge
anything into `main`: it asks for the approval again and publishes, from the
tag, only the crates that are missing. Rerunning the failed job does not
work, for the tag exists.

A text that is true only until the release stands in `README.md` or `docs/`
as a block, with the text that takes its place:

```html
<!-- until the release -->
It is not on crates.io yet.
<!-- at the release
It is on crates.io.
-->
```

A reader sees the first text, since the second is a comment. The release's
pull request leaves the second one alone (`core/factory.py release`).
Each mark is a line of its own; what is nearly a block, or not closed, fails
in `core/written.py` and stops the release. crates.io shows a crate's README
as it was in the commit the crate was published from, and takes its relative
links from the crate's folder, so the READMEs use full addresses
(`https://github.com/.../blob/main/...`); a release with another one, or with
a block left, fails in `core/written.py`. The documentation of a
crate's root, its page on docs.rs, is not written there: the translator makes
it from the library's text here (`LIB_DOCS`, `libs/NAME/templates/`).

**Before a publication**, `core/publish_check.py DIR` looks at the crates of
a checkout as crates.io and docs.rs will take them: a dry run of both
together, each package's files, licences and size, the manifests, and the
documentation built from the packages. `cargo publish --dry-run` in one
crate's folder is not enough: ox-rusqlite needs an ox-sqlite that is not on
crates.io yet.

**The first version** of a crate is published by hand, with a token:
crates.io's trusted publishing, which `release.yml` uses, is set up for a
crate that exists, and for each crate separately. From a clean checkout of the release's commit: `cargo
publish` in `crates/ox-sqlite`, then in `crates/ox-rusqlite`, which depends on
it by exact version. After that trusted publishing is set up for both and
`CRATES_IO` set to `true`.

## Its issues

A bug nothing has happened to for longer than its period (14 days; 3
with the label `likelihood:high`) gets the label `needs-decision` and a
comment (`issues.yml`); the label goes when a person answers. What is not
going to be fixed is closed with the label `known-limitation` and listed
in the README's limits.
