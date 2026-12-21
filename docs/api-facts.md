# The API's pointer facts

The measure of the API's pointer facts (D30, D32): for every pointer parameter
and pointer result of SQLite's API, what a safe Level 1 signature needs
to know, each fact with where it comes from.

* **kind**: what the pointer is (a handle, a buffer in or out, an
  out-parameter, a result the library keeps or the caller frees, a
  callback, a destructor, user data, a struct, the allocator's own block,
  a filename). A callback's own pointer parameters have facts too, named
  `CALLBACK.J`: what its closure is given (a handle, text, a slice
  with its length in another parameter, an array of handles or strings,
  the user data).
* **length**: what bounds a buffer: a parameter (`param:nByte`), a
  terminator (`nul`, `nul16`), a companion function
  (`function:sqlite3_column_bytes`), an out-parameter (`out:piSize`).
* **owner**: `library` (a borrowed result: valid until the next call, D32),
  `caller:FREE` (the caller frees it with FREE), `into:NAME` (it points
  into that parameter).
* **access**, **null**, **kept**: read or written; may NULL be passed; does
  the library keep it after the call.

Sources: `header` (declared types: handles, function pointers, pointers to
pointers), `body` (the place analysis of the translation: only loaded and
stored, never kept, compared with NULL; the classifier's promises), `llvm`
(LLVM's `nonnull`, `writeonly`), `rule` (libs/sqlite:
`api.length`, `api.owner`, `api.kind`, `api.kept`, each with the header's
words as its evidence). Never a guess: a pointer missing a fact its kind
needs stays `Ptr` in the API and is listed below.

**kept** matters for Level 1, which copies inputs into the
library's memory: a copy the library does not keep is freed after the
call, one it keeps lives in the library's own allocator. The classifier's
promise is conservative (a pointer stored in a parse context, or passed
through a function pointer, may be kept), so the rules say what the header
says: the text the API is given is copied (`api.kept` `*=no`), and the
exceptions by name. An out-parameter's access includes what the functions
it is passed on to do with it (`sqlite3changegroup_output`'s `pnData`).

`./oxlift report api-facts` (core/reports/api_facts.sh) makes the report from the safe crate's `api.json`
(cir-rust `--api-facts`); `libs/sqlite/tests/crate/sqlite3/api-facts.txt` is the
lock, checked by gate `api`; `./oxlift report api-facts --write` commits a change
that is meant.

## Summary

| The API's pointers | |
| --- | ---: |
| pointer parameters and results | 1148 |
| **with every fact their kind needs** | **1148 (100.0%)** |

| Kind | Pointers | What it becomes |
| --- | ---: | --- |
| handle | 446 | a checked handle |
| bytes_in | 169 | `&[u8]` / `&CStr` |
| userdata | 156 | what the closure captures, or a Rust value |
| callback | 70 | a closure |
| out | 58 | `&mut T` |
| borrowed | 38 | a slice borrowed from the library (D32) |
| bytes_out | 34 | `&mut [u8]` |
| handle_out | 32 | `&mut Option<Handle>` |
| destructor | 28 | not a parameter: the library drops the closures or the value |
| string_out | 22 | an owned string the caller frees |
| op | 21 | `Ptr` by design: its type depends on an op or event (read with `Library`'s accessors) |
| filename | 12 | a filename handle |
| handles | 11 | `&[Handle]` (a callback's argument) |
| alloc | 10 | the allocator's block (`Ptr`) |
| inout | 10 | `&mut T` |
| tail_out | 10 | an offset into the input |
| strings | 8 | a slice of strings |
| owned | 4 | copied out, freed by its function |
| va_list | 3 |  |
| cast | 2 | a callback the library calls as another type (not in the API) |
| unused | 2 | not a parameter: what only C needs (an extension's API table) |
| array_in | 1 | `&[T]` (a callback's array, its length another argument) |
| strings_out | 1 | `&mut Option<Vec<Option<CString>>>` (copied out, freed) |

Where the facts come from: header 951, rule 932, body 727, llvm 92.
