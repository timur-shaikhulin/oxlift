# The friendliness report

The measure of D56 ("the APIs' goal is to be user friendly"): what a user of `ox-sqlite` and `ox-rusqlite` meets that is not yet
friendly, each entry named. Made by `./oxlift report api-ux` (libs/sqlite/suites/api_ux.sh; the work is in
libs/sqlite/suites/api_ux.py) from rustdoc's JSON of the two generated crates and of
rusqlite 0.43.0, from sqlite3.h and from the safe crate's pointer facts.
Gate `api_ux` holds it: every entry is committed in
libs/sqlite/tests/crate/sqlite3/api-ux.txt, and the gate fails when the generated
crates give another list; an item that changes it commits the new lock and
this report with `./oxlift report api-ux --write`. An entry that cannot be made friendly stays, as not applicable, only
with its reason in libs/sqlite/tests/crate/sqlite3/api-ux-reasons.txt (a rusqlite
item that is `unsafe` there is not applicable by itself).

What each category counts:

| Crate | Category | An entry is |
| --- | --- | --- |
| ox-sqlite | docs | a public item without documentation |
| ox-sqlite | docs-source | a function documented by a line number of `sqlite3.c`, not by SQLite's header |
| ox-sqlite | internal | a public item or signature that names the engine's or the runtime's types (`Ptr`, `Runtime`, `Record`) |
| ox-sqlite | root | Level 1 under the module `capi`, or no `Library` at the root |
| ox-sqlite | code | a function returning `i32` whose block in sqlite3.h speaks of result codes (`SQLITE_OK`, "result code", "error code"; the header's text, where no rule settles it) |
| ox-sqlite | out | an out-parameter (pointer facts `handle_out`, `out`, `string_out`): a value to return |
| ox-sqlite | option | a handle parameter that is `Option` |
| ox-rusqlite | docs, internal | as above |
| ox-rusqlite | missing | rusqlite's public item (a path, a method, a variant, a field, a trait implementation) that ox-rusqlite lacks |
| ox-rusqlite | extra | a public item rusqlite does not have (trait implementations aside) |
| ox-rusqlite | feature | rusqlite's feature name that ox-rusqlite does not accept, so a program naming it does not build after the rename |

rusqlite's features that cannot apply to a safe translation are left out of
the comparison: SQLCipher (`sqlcipher`, `bundled-sqlcipher*`, `codec`),
loading C extensions (`load_extension`, `loadable_extension`), WebAssembly
and Gecko builds, and the build's switches (`buildtime_bindgen`,
`bundled-windows`, `with-asan`).

## Summary

| Crate | Category | To do | Not applicable |
| --- | --- | ---: | ---: |
| ox-sqlite | docs | 0 | 0 |
| ox-sqlite | docs-source | 0 | 0 |
| ox-sqlite | internal | 0 | 0 |
| ox-sqlite | root | 0 | 0 |
| ox-sqlite | code | 0 | 10 |
| ox-sqlite | out | 0 | 3 |
| ox-sqlite | option | 0 | 28 |
| ox-sqlite | consts | 0 | 1 |
| ox-sqlite | text | 0 | 0 |
| ox-rusqlite | docs | 0 | 0 |
| ox-rusqlite | internal | 0 | 0 |
| ox-rusqlite | missing | 0 | 32 |
| ox-rusqlite | extra | 0 | 3 |
| ox-rusqlite | feature | 0 | 1 |

**To do: 0.** The entries, by crate and category (n/a: with the reason):

### ox-sqlite: code (10)

- `sqlite3_backup_pagecount`: a number of pages, not a result code
- `sqlite3_backup_remaining`: a number of pages, not a result code
- `sqlite3_complete`: 1 or 0, whether the text is complete SQL (a value; the header names SQLITE_NOMEM for a failed allocation)
- `sqlite3_complete16`: 1 or 0, whether the text is complete SQL (a value; the header names SQLITE_NOMEM for a failed allocation)
- `sqlite3_error_offset`: an offset into the SQL of the last error (-1: none), a value
- `sqlite3_keyword_check`: 1 or 0, whether the word is a keyword
- `sqlite3_keyword_count`: the number of keywords
- `sqlite3_str_errcode`: the string's code (SQLITE_NOMEM, SQLITE_TOOBIG), as its value: not the outcome of this call
- `sqlite3_str_length`: a length in bytes
- `sqlite3_system_errno`: the operating system's last error number, as its value

### ox-sqlite: out (3)

- `sqlite3_module.xConnect.5`: a table's function called by position: its message place (char **) is the library's to pass, as C passes it
- `sqlite3_module.xCreate.5`: a table's function called by position: its message place (char **) is the library's to pass, as C passes it
- `sqlite3_module.xIntegrity.4`: a table's function called by position: its message place (char **) is the library's to pass, as C passes it

### ox-sqlite: option (28)

- `sqlite3_create_module.pModule`: NULL means something the header documents (rule api.nullable): the module is dropped
- `sqlite3_free_table.azResult`: NULL means something the header documents (rule api.nullable): Level 1's sqlite3_get_table frees its own result: NULL, a no-op, is what is left
- `sqlite3_io_methods_xFetch.p3`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_io_methods_xFileControl.p2`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_io_methods_xShmMap.p4`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_io_methods_xUnfetch.p2`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xConnect.p1`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xConnect.p5`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xCreate.p1`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xCreate.p5`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xFilter.p4`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xFindFunction.p3`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xFindFunction.p4`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xIntegrity.p4`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_module_xUpdate.p2`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_mutex_enter.p`: NULL means something the header documents (rule api.nullable): no mutex (the library runs without them), a no-op
- `sqlite3_mutex_free.p`: NULL means something the header documents (rule api.nullable): no mutex (the library runs without them), a no-op
- `sqlite3_mutex_leave.p`: NULL means something the header documents (rule api.nullable): no mutex (the library runs without them), a no-op
- `sqlite3_mutex_try.p`: NULL means something the header documents (rule api.nullable): no mutex (the library runs without them), a no-op
- `sqlite3_next_stmt.pStmt`: NULL means something the header documents (rule api.nullable): the first statement
- `sqlite3_pcache_methods2_xInit.p0`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_pcache_methods2_xShutdown.p0`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_realloc.pOld`: NULL means something the header documents (rule api.nullable): a new block
- `sqlite3_realloc64.pOld`: NULL means something the header documents (rule api.nullable): a new block
- `sqlite3_str_new.db`: NULL means something the header documents (rule api.nullable): no connection's limits
- `sqlite3_vfs_xDlClose.p1`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_vfs_xDlSym.p1`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes
- `sqlite3_vfs_xSetSystemCall.p2`: a table's function called by position: a pointer no fact types (void *, a pointer to pointers), where NULL is a value C passes

### ox-sqlite: consts (1)

- `sqlite3_stmt_explain.eMode`: 0, 1 or 2 (EXPLAIN, EXPLAIN QUERY PLAN): the header names no constants for the mode

### ox-rusqlite: missing (32)

- `Connection::from_handle`: `unsafe` in rusqlite
- `Connection::from_handle_owned`: `unsafe` in rusqlite
- `Connection::get_clientdata`: `unsafe` in rusqlite
- `Connection::handle`: `unsafe` in rusqlite
- `Connection::load_extension`: `unsafe` in rusqlite
- `Connection::load_extension_disable`: loading C extensions: the safe engine runs no C, and enabling it is `unsafe` in rusqlite, so there is nothing to disable
- `Connection::load_extension_enable`: `unsafe` in rusqlite
- `Connection::set_clientdata`: `unsafe` in rusqlite
- `LoadExtensionGuard`: made only by `LoadExtensionGuard::new`, `unsafe` in rusqlite: C extensions (above)
- `LoadExtensionGuard::new`: `unsafe` in rusqlite
- `Row::get_pointer`: `unsafe` in rusqlite
- `auto_extension::RawAutoExtension`: a C function over a raw handle; here `register_auto_extension` takes the `AutoExtension` itself
- `auto_extension::init_auto_extension`: `unsafe` in rusqlite
- `functions::ConnectionRef`: made only by `functions::Context::get_connection`, `unsafe` in rusqlite: a second connection over the handle a callback holds
- `functions::Context::get_connection`: `unsafe` in rusqlite
- `functions::Context::get_pointer`: `unsafe` in rusqlite
- `impl Deref for ConnectionRef`: what `ConnectionRef` is (above): made only by an `unsafe` function in rusqlite
- `serialize::OwnedData::from_raw_nonnull`: `unsafe` in rusqlite
- `to_sqlite_error`: `unsafe` in rusqlite
- `trace::config_log`: `unsafe` in rusqlite
- `trace::log`: writes to the log `trace::config_log` sets, `unsafe` in rusqlite and not here: nothing would read it
- `types::RawValue::get_pointer`: `unsafe` in rusqlite
- `types::ToSqlOutput::Pointer`: the `pointer` feature's: a raw pointer, read back only by `unsafe` functions in rusqlite
- `types::ToSqlOutput::from_rc`: the `pointer` feature's: a raw pointer, read back only by `unsafe` functions in rusqlite
- `types::ToSqlOutput::new_boxed`: the `pointer` feature's: a raw pointer, read back only by `unsafe` functions in rusqlite
- `types::Values::get_pointer`: `unsafe` in rusqlite
- `vtab::ConnectionRef`: made only by `vtab::Context::get_connection`, `unsafe` in rusqlite: a second connection over the handle a callback holds
- `vtab::Context::get_connection`: `unsafe` in rusqlite
- `vtab::VTabConnection::handle`: `unsafe` in rusqlite
- `vtab::Values::get_pointer`: `unsafe` in rusqlite
- `vtab::sqlite3_vtab`: C's struct, which rusqlite's tables embed (`#[repr(C)]`, its `unsafe` traits); here the module keeps its tables itself
- `vtab::sqlite3_vtab_cursor`: C's struct, which rusqlite's cursors embed (`#[repr(C)]`, its `unsafe` traits); here the module keeps its cursors itself

### ox-rusqlite: extra (3)

- `Connection::capi`: Level 1 for what rusqlite's API does not offer (D30): the connection's instance and handle
- `LibraryGuard`: what `Connection::capi` gives: the instance, held for the guard's life (D46)
- `serialize::OwnedData::from_vec`: the safe way to make an `OwnedData` of bytes: rusqlite's `from_raw_nonnull` takes a raw pointer (`unsafe`)

### ox-rusqlite: feature (1)

- `pointer`: passes a raw pointer through SQL values; reading it back (`get_pointer`) is `unsafe` in rusqlite
