# Speed against C

The translation of SQLite keeps every access inside its instance's
memory, and that costs time. This page says how it is measured and what
it is today. The aim is to be as fast as safe Rust allows (D65).

## Today

`./oxlift bench --size 100 --runs 7`, 2026-12-31: the engine from the
optimized program (D66), in one linear memory (D65); SQLite compiled as
for GCC 5.4 (`-fgnuc-version`) on both sides.

| Workload | C at `-O2` | the translation | Ratio | Instructions |
| --- | --- | --- | --- | --- |
| speedtest1 `--size 100 --memdb` (median of 7) | 4.043 s | 6.353 s | **1.57×** | 60.0 G against 30.8 G: 1.9× (2026-12-20) |
| the application (median of 7) | 2.945 s | 4.473 s | **1.52×** | |

The application (`./oxlift bench` runs it after speedtest1:
libs/sqlite/tests/bench/rusqlite on a file in WAL mode, on ox-rusqlite and
on rusqlite over SQLite 3.55.0's C built with the crates' options) by
phase: insert 1.77×, index 1.40×, lookup 2.06×, aggregate 1.81×, json
2.00×, update 1.32×, fts 1.50×, integrity 1.49×. On 2026-12-20 the same
program gave 1.49× and 1.35×; why it is more now is not known yet.

On this machine a run's times move by a tenth and the instructions by
less than 1% (`perf stat -e instructions:u`), so a change is judged by
its instructions and by runs paired in turns. At `--size 10` C runs a
quarter of a second and its times spread by 40%: compare by the long run.

Where the rest goes (about 5.4 G checks run, four instructions each; the
interpreter): [safe.md](safe.md), "Speed".

## Huge pages

Some programs are faster if their memory is in pages of 2 MB. That is the
user's setting, on Linux with glibc 2.35 or newer:

```sh
GLIBC_TUNABLES=glibc.malloc.hugetlb=1 ./program
```

speedtest1 (`--size 100 --memdb`) then took 9.9% less time, and its C build
5.4% less; the application above, on a file, took the same time as without
(2026-12-22, runs in turns on this machine). So measure your own program. The
setting holds for all memory the program takes from `malloc`, and it can use
more of it. The kernel must allow it: with `always` in
`/sys/kernel/mm/transparent_hugepage/enabled` the setting changes nothing, as
large blocks have such pages already, and with `never` there are none.

## Method

- **The programs** are the gates' own builds: speedtest1 translated with
  SQLite and the crates' options (`libs/sqlite/options`) as one program
  (`safe_progs_build`), and its C build by the pinned clang at `-O2` from
  the same sources and options. Both give the same results (gate
  `safe_speed` checks that on every change).
- **Alone.** `bench` takes the gates' lock, waits for a quiet machine (at
  most one core of other work, `--max-busy`; it refuses after `--wait`
  seconds) and measures the other load during the runs.
- **Pinned and alternating.** Each run is pinned to one CPU (`--cpu`,
  default 2); C and the translation run in turns, `--runs` times each
  (default 11) at speedtest1's `--size` (default 10; 100 for a number to
  state); the report gives the medians, their spread and the ratio.
- **The machine:** a KVM virtual machine, 8 vCPUs of an AMD EPYC, 23 GB;
  Linux 6.8; rustc 1.100.0, clang from the pinned LLVM.

Results are in `build/benches/STAMP/` (`bench.txt`, `bench.json`). Run it
for any change that may affect speed.
