# Contributing to oxlift

Contributions and partners are welcome. This page says what can be
contributed, and on what terms.

## What you can contribute

The crates oxlift makes are generated: every file of a repository like
[ox-sqlite](https://github.com/timur-shaikhulin/ox-sqlite) comes from this
one, so **the `ox-*` repositories take no edits by hand**. A fix or an
improvement is made here, and reaches a crate when it is generated
again. What that leaves, and where it goes:

| What | Where |
| --- | --- |
| a bug of a crate (a result that differs from the C library's, a panic, a build that fails) | an issue in the crate's repository, with the smallest input that shows it |
| a C library to translate | `libs/NAME/`: its data (`lib.sh`), its rules, its tests (`libs/tinyhash` is the smallest example) |
| rules: facts a library's source does not state (which pointer is a buffer and how long, what a result code means) | `libs/NAME/*.rules.cpp`, `lang/c/rules/` |
| oracles: tests that compare the translation with the C build (suites, fuzzing, differential checks) | `libs/NAME/suites/`, `lang/c/tests/`, the gates |
| the translator, the runtime, the gates | `lang/c/` (the translator's source is `lang/c/llvm/oxlift-clang.patch`), `core/` |
| the documents and the examples | `docs/`, `examples/` |

Nothing in that table needs more than what is public. The most useful
things to bring from outside:

- **a library**: a C library as a folder of data, with its own tests as
  the first oracle;
- **rules** for a library that is here or for a new one;
- **an oracle**: a suite, a fuzzer or a differential check that can show
  the translation wrong;
- **an issue** in the crate's repository;
- **a reproduction**: a smaller input for a bug already reported, or the
  same bug on another platform.

No change may add `unsafe`, in the crates or in what they depend on: the gate
`no_unsafe` refuses it ([docs/safe.md](docs/safe.md)).

A change is done when the full gates pass (`./oxlift test --tier full`),
the translation is byte-identical on two runs, and the documents say what
is true after it ([docs/development.md](docs/development.md)). A pull
request runs them all on GitHub's machines: you do not need one that can
build LLVM.

## What is not public

The project's internal process is not public, and no contribution needs
it: the translator's source, the rules, the gates and the documents that
explain them are here. If a comment, a document or a review leans on
something you cannot see, say so; it is ours to put right.

For everyone who works on the project from inside, agents included:
nothing from its private repositories goes into a public place, neither a
file nor an excerpt nor a paraphrase. A public place is this repository
and every other public one (files, commits and their messages, pull
requests, issues, comments, CI logs and artifacts), what is generated
from them (READMEs, changelogs, crates, images) and any other site. What
becomes public is the owner's decision, item by item: when work here
needs something from there, stop and ask. The gate `confidential`, and
the same check in CI on every push and pull request, finds files and
texts that carry the private files' marker; it does not find a text
copied without it.

## Licence of contributions

oxlift is licensed under MIT OR Apache-2.0, and contributions are
accepted under the same terms (inbound = outbound): by contributing you
agree that your contribution is licensed under either of the MIT license
or the Apache License, Version 2.0, at the choice of whoever receives
it, without additional terms. A change to the translator
(`lang/c/llvm/oxlift-clang.patch`) is a change to LLVM and is under
LLVM's licence, Apache-2.0 WITH LLVM-exception.

There is no contributor licence agreement.

## Sign your commits off

Each commit carries a sign-off line, which states that you wrote the
change or have the right to submit it under the licence above (the
[Developer Certificate of Origin](https://developercertificate.org/),
version 1.1):

```
Signed-off-by: Your Name <your@email>
```

`git commit -s` adds it. No bot checks it yet; it is checked by reading.
