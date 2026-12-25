# The gates in a library's repository

The CI of a library's repository ([library-repo.md](library-repo.md))
runs the library's gates before a pull request is merged: the same
`./oxlift test` as here, in the image `oxlift-gates`, with the real
translator. Anyone can run them the same way, from the repository's root:

```sh
gates=$(sed -n 's/^gates *= *"\(.*\)".*/\1/p' oxlift.toml)
docker run --rm --security-opt seccomp=unconfined -v "$PWD:/work:ro" \
  -e OXLIFT_TOML=/work/oxlift.toml -e OXLIFT_CARGO_OFFLINE= --entrypoint bash "$gates" \
  -c 'cd /opt/oxlift/src && ./oxlift fetch && ./oxlift test --group safe_api'
```

`OXLIFT_TOML` names the input that is translated, `OXLIFT_CARGO_OFFLINE=`
(empty) lets cargo fetch the dependencies, and `./oxlift fetch` fetches
the datasets and checks their sums. `seccomp=unconfined` is for the
debugger one suite uses.

## The groups

Each group of `CI_GROUPS` (`libs/sqlite/gates.py`) has a runner of its own
(GitHub's public `ubuntu-24.04`: 4 cores, 16 GB). `./oxlift test --groups`
prints them and checks that they name every gate of the library once (a
group's builds run again in each group that needs them); `./oxlift test
--group NAME` runs one. The gates that test the translator itself
(`TRANSLATOR_GATES` in core/gates.py: `lit`, `det`, `examples`,
`refusals`, `confidential`) are in no group: they belong to oxlift's own
gates. The image has no `llvm-lit`, so
a whole run in it leaves `lit` out (`OXLIFT_SKIP_GATES`).

## The other platforms

`platform/platform_gates.py` runs from the library's repository, without
the image, on Linux ARM64, macOS ARM64 and Windows x86-64: `crate`,
`msrv`, `rusqlite-api`, `safe-ext` and `slt` (in two shards). It takes
`crates/` as they are, and fetches the datasets `platform/data.lock` names
and checks their sums. `musl` runs the crates' own tests on Linux x86-64
and ARM64 as static programs, with musl instead of glibc.
