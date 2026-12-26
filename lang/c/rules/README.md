# Rules

The translator reads a C library's facts from its code wherever it can.
Some facts are not in the code: how long a buffer is when only the
documentation says so, who frees a returned pointer, whether a `void *` is
user data passed back to a callback. A rule file states those facts for
one library, and each fact names its evidence (usually a line of the
library's header or documentation).

Rule files are C++ and are compiled into clang and cir-rust (CMake option
`OXLIFT_RULES_DIR`: `libs` and `lang/c/rules`; after changing one,
`ninja -C $LLVM_BUILD clang cir-rust libclang`). The translator checks
them: a rule that names a parameter or field that does not exist, or two
rules that disagree, is an error.

```
lang/c/rules/
  core/registry.txt     the kinds of rule (`cir-rust --list-rules`)
  core/test/            lit tests of the rules engine, idioms and record views,
                        with their demo rule files (Inputs/)
  lit.cfg.py            the lit configuration
libs/<lib>/
  <lib>.rules.cpp       a library's rules (libs/sqlite/sqlite.rules.cpp)
  test/                 their lit tests
libs/lit.cfg.py         the libraries' tests, with the configuration above
```

Run them with `./oxlift run lit` (all), or `./oxlift run lit libs/sqlite`.

## SQLite's rules

`libs/sqlite/sqlite.rules.cpp` has about 360 facts. They fall into a few
groups:

| Rule | What it states | Example |
| --- | --- | --- |
| allocators | which functions allocate and free, and how | `sqlite3_malloc` and `sqlite3_free`, with a size header before each block |
| `api.length` | what bounds a buffer | `sqlite3_bind_blob`'s data is `nData` bytes long |
| `api.owner` | who frees a result or out-parameter | `sqlite3_get_table`'s result is freed by `sqlite3_free_table` |
| `api.kind` | what a pointer is when its type does not say | the last argument of `sqlite3_bind_text` is a destructor for the text |
| `api.kept` | whether the library keeps a pointer after the call, and what ends its copy | `sqlite3_bind_pointer` keeps its type name, which must be a static string |
| `api.reach` | records the API reaches outside its functions' types | `fts5_api`, which is obtained through SQL |
| `api.level2` | which C function plays which part in the rusqlite-shaped API | `sqlite3_prepare_v3` prepares a `Statement` |
| `api.result` | what an int result is: a result code (Level 1's `Result`), its codes of success, the message's source | `sqlite3_step`'s `SQLITE_ROW` and `SQLITE_DONE` are `Step::Row`, `Step::Done` |
| `api.nullable` | the handles and text whose NULL means something the header documents (the others are not `Option`) | `sqlite3_next_stmt(db, NULL)` gives the first statement |
| `api.constants` | a parameter or result that takes a group of the header's constants: a type of that group | `sqlite3_open_v2`'s flags are `OpenFlags` |
| `api.event` | a callback whose arguments a code selects: one enum, a variant per code | `sqlite3_trace_v2`'s `TraceEvent` |
| `api.shared` | the files that the libraries of one process share and other processes do not get | `sqlite3_open_v2`: the files of the `unix-excl` VFS |

A rule names a function, or a method table such as `sqlite3_module`, and
then its targets: a parameter by name, a callback's parameter as
`CALLBACK.N`, or a pattern such as `*` (every `char *` parameter).

## Using them

`./oxlift c --rules sqlite` applies SQLite's rules (its `lib.sh` names
them, `LIB_RULES`; the SQLite scripts pass it). A library needs no rule
file to be translated: `libs/tinyhash` has none.
`cir-rust --check-rules sqlite` prints them as the translator reads them.
`lang/c/classify.py FILE` shows what the classifier decided for a C file. `./oxlift report api-facts` prints every pointer fact
of the API, and where it came from.
