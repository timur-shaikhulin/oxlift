# Releases: the design

How versions of the translator, its gates and the ox crates are made,
checked and published. **Decided by the owner on 2026-12-21; not built
yet.** Until it is built, docs/development.md and docs/ci-gates.md say
how things work today. This file is a design, not a plan: it says what
the result is, not in what order it is made. The order is in the owner's
GitHub project `oxlift`.

Out of scope here, by the owner's word: the `oxlift-llvm` repository
(it stays as it is), and the details of the crates' release process
(what is fixed about it is in "Main and release" below).

## Principles

1. **One place where things change.** A fix is made in oxlift (the
   translator, the rules, the gates). Nobody edits a library's
   translated code by hand.
2. **One input for a library.** A library's repository holds one file,
   `oxlift.toml`, and its translated code must be the translation that
   file names, byte for byte.
3. **Two lines of checks.** The gates are deterministic and block a
   merge into `main`. QA is exploratory and blocks a release. What QA
   finds moves into the gates.
4. **Automatic up to the release.** What passes its checks merges by
   itself. A failure becomes an item in the project, not a pull request
   waiting for someone. A release happens only when the owner approves.
5. **One place for bugs, one for plans.** The product's bugs are issues
   of the library's repository (`ox-sqlite`). The order of work is in
   the project `oxlift`. No repository holds a plan.

## The images

The translator and the gates are published as two public container
images on GHCR, both built from one commit of oxlift and carrying the
same version:

| Image | Holds | Used by |
| --- | --- | --- |
| `ghcr.io/timur-shaikhulin/oxlift` | the translator's binaries (clang, `ir-rust`, `cir-rust`), clang's resource directory, the C rules and every library's rules, the licences | anyone who translates; the base of the second image |
| `ghcr.io/timur-shaikhulin/oxlift-gates` | `FROM oxlift@DIGEST`, plus the gates (`oxlift`, `core/`, `lang/`, `libs/`), the pinned Rust toolchain, the C toolchain of core/ci_setup.sh, the datasets | the libraries' CI, QA, anyone who checks a version |

- **Public.** The owner's strategy is to open everything step by step.
  The translator's sources are public since 2026-12-21 (the repository
  `oxlift`, the patch in it); the binaries and the rules are public as
  these images. A public image needs no access grants and no token to
  pull.
- **The rules are in the image**, readable. Before the first public tag
  they are read through for anything that is not meant to be public.
- **The gates call the real translator.** With the translator public,
  the published gates no longer answer its calls from a recorded store.
  `core/tstore.py` (`--record`, `--replay`) stays as a cache for local
  work and CI; it stops being the way the gates are published.
- **Which gates are public.** Every gate of a library, and `det` (the
  translation twice, byte-identical). `lit` and `examples` test the
  translator itself and stay internal.
- **Tags.** A semantic version and the commit's hash, both immutable.
  Whatever runs an image names it by digest; nothing uses `latest`.
- **One workflow to run them.** A reusable GitHub workflow in oxlift
  ("translate and check a library by its `oxlift.toml`") is what every
  library's CI calls, so the steps are written once.

Not Docker: the platform checks on Linux ARM64, macOS ARM64 and Windows
x86-64 (`core/platform_gates.py`: `crate`, `msrv`, `rusqlite-api`,
`safe-ext`, `slt`) cannot run in a Linux x86-64 container. They stay
scripts, placed in the library's repository by the translator
(`platform/`).

## The version of oxlift

Semantic versioning, defined by what a new version does to the
libraries' translated code:

| Part | What changed | In a library's repository |
| --- | --- | --- |
| patch | the translated code of every library is byte-identical (the translator's speed, its messages, new tests in the gates) | a pull request that changes only `oxlift.toml`; no release of the crates is needed |
| minor | the code differs; the crates' behaviour and public API are the same | a pull request with the code translated again, the full gates |
| major | something needs an action: the crates' public API, the format of `oxlift.toml`, or the format of the rules changes | handled by hand |

- **Checked, not promised.** A library's CI fails when the image's
  version says patch and the translated code differs.
- **Over the whole family.** The part is decided over every library:
  patch only if no library's code changed. So releasing oxlift
  translates every library and compares before the version is given.
- **`0.x` until the sources are open** and the formats are stable:
  `0.y` plays the part of major, `0.y.z` of everything else.
- **The crates' versions are separate.** They follow each crate's public
  API and its library's version, not oxlift's number. oxlift's part
  only gives the least part a crate's next release can have.

## A library's repository

`ox-sqlite` is the first. The same layout serves every library; only
`[source]` differs.

```
ox-sqlite/
├── oxlift.toml      the input
├── crates/          the translation: ox-sqlite/, ox-rusqlite/
├── platform/        the platform checks' scripts
├── reports/         the gates' results
├── README.md, docs/, examples/    written by people and agents
└── .github/         calls oxlift's reusable workflow
```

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
version = "0.3.0"      # written into each Cargo.toml by the translator
```

SQLite is translated from its release's amalgamation, so the source is
pinned by version and the archive's sum, not by a commit.

| Zone | Written by | Checked how |
| --- | --- | --- |
| `oxlift.toml` | a pull request | the source's sum; the `gates` image is built on the `oxlift` image named beside it |
| `crates/`, `platform/` | the translator only | byte-identical to the translation `oxlift.toml` names; then the gates and the platform checks |
| `reports/` | the pipeline that changes `crates/`, only | its versions and digests are `oxlift.toml`'s; `STATUS.md` is exactly what `status.json` gives. The numbers are not measured again |
| `README.md`, `docs/`, `examples/` | people and agents | Markdown lint, links, the examples built and run on `crates/`, the READMEs' code blocks run as tests, SQLite's version in the text is `oxlift.toml`'s |

**What CI does with `oxlift.toml`:**

1. fetches the source and checks its sum;
2. translates it with the `oxlift` image;
3. compares the result with `crates/` and `platform/`: byte-identical,
   or the check fails (this also catches any edit by hand);
4. runs the gates' groups with the `gates` image;
5. runs the platform checks on the other platforms.

A pull request that touches only the free zone skips steps 1 to 5 and
runs the free zone's checks, so a change of the text merges in minutes.

**What leaves the repository:** `gates/translations/` (the recorded
translations) and the rest of `gates/` except what becomes `platform/`.

### The READMEs

Written by hand, in the free zone, with nothing in them that changes
from version to version.

- The root `README.md` is also the README of the crate `ox-sqlite`; the
  crate `ox-rusqlite` has a short one in `docs/`. Each generated
  `Cargo.toml` names its file in `readme` (Cargo copies it into the
  package; to be confirmed with `cargo package --list` before the first
  release made this way).
- They hold what outlives a release: what the crate is, what it
  guarantees, a short start, how it is checked, the licence. Speed and
  platforms are a link to `reports/STATUS.md`. Installation is shown as
  `cargo add`, so no crate version stands in the text.
- A small test crate in the free zone includes each README as
  documentation, so `cargo test` builds and runs every code block.
- crates.io shows a README as it was when the version was published. A
  change of the text shows on GitHub at once and on crates.io with the
  next release.

### reports/

Speed and platform support are results of the gates, not text, and not
a translation: a measurement differs a little from run to run, so they
cannot be compared byte for byte.

- `status.json` holds the results (speed against C by suite, size, each
  platform with its checks' outcome) and what they were measured on:
  the images' digests, the source's version, the date, the machine.
  `STATUS.md` is generated from it.
- Written only by the pipeline, in the pull request that changes
  `crates/`, so `main` always describes itself.
- The platforms' part is deterministic; CI compares it with what the
  platform jobs found.
- Speed is measured on one and the same machine, named in the report,
  so a change between versions is the code's and not the runner's.

## Main and release

Merging into `main` and releasing the crates are two separate events.
Not every change is released.

| | A merge into `main` | A release of the crates |
| --- | --- | --- |
| What it is | a new checked state | a publication on crates.io |
| When | on every change | when something worth releasing has gathered |
| Who decides | CI: green checks, merged automatically | the owner |
| Can be undone | yes | no (a version on crates.io can only be yanked) |

**Into `main`, automatically** (D61 stays: by pull request, merged when
`CI passed` is green, no direct push by anyone, agents included):

- a new version of the source, or a new image of oxlift, opens a pull
  request that changes `oxlift.toml`, `crates/`, `platform/` and
  `reports/`, and adds a line to the changelog's unreleased part;
- only the factory's pull requests merge by themselves. A pull request
  from outside never does, even into the free zone;
- a pull request that cannot merge (red CI; a major version of oxlift)
  becomes an item in the project `oxlift` with a link to the logs.

**The release, by the owner's approval only.** Its details are for
later; this much is fixed:

- a release is its own pull request, which changes the crates' version
  (`[crates]` in `oxlift.toml`, and through the translator each
  `Cargo.toml`) and closes the changelog's unreleased part. It is kept
  open and up to date, so approving it is the whole act;
- the owner's approval is enforced by the platform, not by agreement: a
  protected GitHub environment with the owner as required reviewer, and
  crates.io's trusted publishing instead of a stored token. No agent
  can publish around the owner;
- **a release is blocked while `ox-sqlite` has an open issue labelled
  `likelihood:high`.** This is a required check on the release's pull
  request, so an attempt to release is caught by CI;
- after the merge: a tag `vX.Y.Z`, both crates published, a GitHub
  release. The tag fixes that version's `reports/`.

Usually not worth a release by themselves: a patch of oxlift, a minor
of oxlift with no effect a user sees, a change of the documentation.

## QA (ox-sqlite-qa)

| | The gates | QA |
| --- | --- | --- |
| Nature | deterministic, fast | exploratory, long, partly random |
| Blocks | a merge into `main` | a release |
| Lives in | the image `oxlift-gates` | the repository `ox-sqlite-qa` |

- **Its input is `oxlift.toml`.** QA takes a commit of `ox-sqlite` and
  reads the source's version from its `oxlift.toml`. `ci/versions.env`
  and keeping it in step by hand go away.
- **What it checks:** `main` every night (it is ahead of the releases),
  and the commit of the release's pull request.
- **Bugs of the product are issues of `ox-sqlite`**, whoever finds
  them, QA or a user: one public place, beside the crate.
  `ox-sqlite-qa` keeps only issues about QA itself (`qa-gap`).
- **From a bug to its fix:**
  1. QA confirms the bug and files the issue in `ox-sqlite`, with its
     `likelihood` label;
  2. the issue is added to the project `oxlift`, status Inbox,
     automatically;
  3. the fix is made in oxlift, never in `ox-sqlite`;
  4. the new image's pull request merges, the bug's scenario in
     `regressions/` passes, and the issue is closed automatically with
     the version that fixed it;
  5. the reproduction becomes a gate, so the bug cannot return.
- **QA finds, the gates keep.** A check that has become stable and
  deterministic moves into the gates; QA does not repeat what a gate
  already does.
- **No issue stays without movement.** Every issue has a visible state.
  What the owner decides not to fix is closed as a known limitation and
  listed in `reports/STATUS.md`. An issue with no movement for longer
  than its period (shorter for `likelihood:high`) is set to Needs
  decision in the project.
- **Its plan is in the project.** `PLAN.md`'s order and statuses move
  to the project `oxlift` when the repository stops being experimental;
  `coverage.md` stays, as a record. The release conditions written in
  `PLAN.md` become the checks on the release's pull request.
- QA has no versions; it releases nothing.

## What this changes in the decisions in force

To be carried into docs/decisions.md by the commits that build it:

| Decision | Now | Becomes |
| --- | --- | --- |
| D15 | both repositories private until the release | done in part on 2026-12-21: `oxlift` is public, with the translator's source as its patch; the binaries and the rules are public as images too |
| D60 | `ox-sqlite` carries its gates and their recorded translations in `gates/` | the gates are the image `oxlift-gates` and call the translator; `ox-sqlite` keeps only `platform/` |
| D61 | every version reaches `main` by a pull request merged on `CI passed` | the same, and a merge is no longer a release |
| "Generated, not written" | every file of the `ox-sqlite` repository comes from `./oxlift publish`, the READMEs from templates | `crates/`, `platform/` and `reports/` are generated; the READMEs, `docs/` and `examples/` are written by hand |

## Open points

Not decided or not verified on 2026-12-21:

- the licence of the binaries and of the rules (the gates' scripts are
  MIT or Apache-2.0 already);
- where the images are built: LLVM is heavy for GitHub's hosted
  runners;
- that a public GHCR package cannot be made private again (to check
  before the first public tag);
- that Cargo packages a README from outside the crate's folder as
  described above;
- the periods after which an issue without movement is raised;
- whether the datasets are in the `gates` image or fetched and checked
  when it runs.
