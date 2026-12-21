# oxlift's documents

What is true now.

| Document | What |
| --- | --- |
| [decisions.md](decisions.md) | the rules: the priorities, the decisions in force, the definition of done. The plan is not in this repository: it is the owner's GitHub project `oxlift` |
| [oxlift-design.md](oxlift-design.md) | the application: the `oxlift` command, its layout, the C module, a library's data |
| [development.md](development.md) | working on oxlift: setup, commands, gates, determinism, the LLVM branch, the ox-sqlite repository |
| [../examples/](../examples/README.md) | small C programs beside their Rust, and a guide to reading the Rust |
| [safe.md](safe.md) | how the translation works: the memory, pointers, the functions from the optimized program, a library's typed side, the speed and profiling |
| [api.md](api.md) | the two APIs: Level 1 (SQLite's own, typed) and Level 2 (rusqlite's shape) |
| [bench.md](bench.md) | the speed against C and how it is measured |
| [gates-design.md](gates-design.md) | the gate driver: scheduler, cache, shards, tiers, benchmarks |
| [ci-gates.md](ci-gates.md) | the gates in the ox-sqlite repository's CI, without the translators |
| [api-coverage.md](api-coverage.md), [api-facts.md](api-facts.md), [api-ux.md](api-ux.md), [rusqlite-api.md](rusqlite-api.md) | the measured reports the gates check (each written by its tool's `--write`) |
