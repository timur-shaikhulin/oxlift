# oxlift's documents

What is true now.

| Document | What |
| --- | --- |
| [oxlift-design.md](oxlift-design.md) | the application: the `oxlift` command, its layout, the C module, a library's data |
| [development.md](development.md) | working on oxlift: setup, commands, gates, determinism, the LLVM branch, the ox-sqlite repository |
| [../examples/](../examples/README.md) | small C programs beside their Rust, and a guide to reading the Rust |
| [safe.md](safe.md) | how the translation works: the memory, pointers, the functions from the optimized program, a library's typed side, the speed and profiling |
| [api.md](api.md) | the two APIs: Level 1 (SQLite's own, typed) and Level 2 (rusqlite's shape) |
| [bench.md](bench.md) | the speed against C and how it is measured |
| [site/](site/README.md) | the website, [oxlift.dev](https://oxlift.dev): one page, built from ox-sqlite's status report |
| [library-repo.md](library-repo.md) | a library's repository: its input `oxlift.toml`, the generated zones, the reports, the images, the shared CI |
| [gates-design.md](gates-design.md) | the gate driver: scheduler, cache, shards, tiers, benchmarks |
| [ci-gates.md](ci-gates.md) | the gates in the ox-sqlite repository's CI, without the translators |
