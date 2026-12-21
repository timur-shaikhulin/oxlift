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
| `README.md`, `docs/`, `examples/` | people and agents | `core/written.py DIR`: links, headings, the source's version in the text, the examples built and run on `crates/`, the READMEs' code blocks run as tests (`docs/readme-tests`) |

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
5. the platform checks run on Linux ARM64, macOS ARM64 and Windows x86-64
   from `platform/`;

and the hand-written zone's checks. A pull request that touches only that
zone skips 1 to 5. The last job, `CI passed`, is the one a ruleset
requires.
