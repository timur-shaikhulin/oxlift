# SQLite's C API in the safe crate: coverage

The measure of the API's coverage (D20): every item `sqlite3.h`
declares is in ox-sqlite's Level 1 (the crate's root) with Rust types, or is listed as not
applicable. Made by `./oxlift report api-coverage` (libs/sqlite/suites/api_coverage.sh) from the header (clang, the
crates' options) and the generated safe crate. Gate `api` holds it: the
status of every item (924: functions, constants, method tables, structs,
callback types, globals) is committed in
libs/sqlite/tests/crate/sqlite3/api-coverage.txt, and the gate fails when the
generated crate differs; an item that changes it commits the new lock and
this report with `./oxlift report api-coverage --write`.

## Reading it

* **typed**: in `capi` (Level 1), every parameter and the result a Rust type.
* **raw pointer**: in `capi`, but a parameter or the result is a bare `Ptr`,
  an address in the library's checked memory. The call is memory-safe, but
  nothing says what the address holds (an argument whose type its op
  code selects; a struct).
* **missing**: not in `capi`; the generator says why.
* **not built**: declared by the header, not compiled with these options.

The functions' pointers are rendered from their
facts (docs/api-facts.md): text and blobs are bound and read, scalar
out-parameters, buffers, filenames and the allocator's blocks are typed.
A callback is a Rust closure (`Box<dyn FnMut(&mut
Library, ...) + Send>`) given what C passes, typed by the facts of its
own parameters; user data is what the closure captures, or a Rust value
the library keeps (`sqlite3_bind_pointer`, auxdata, client data).
C's `...` and `va_list` are `&mut [Arg]`
(integers, doubles, text copied in, pointers, `int *` / `sqlite3_int64 *`
places written back), laid out as the library's `va_arg` reads them.
The API's data structs are handles read and
written through their views (D29), and `sqlite3_module` is a struct of
closures (D35): a virtual table in safe Rust.
An op's argument is the caller's bytes, as
long as its slice (`sqlite3_file_control`, the session and changegroup
options, `carray_bind`'s array); `sqlite3_get_table`'s result is copied
out (`(rows + 1) * columns` strings, a rule's length) and freed; an
extension's entry point is a Rust `fn` (the library calls it as the
type `sqlite3AutoLoadExtensions` gives; the same `fn` is the same C
function pointer, so `cancel_auto_extension` finds it); a closure the
library neither keeps nor calls (`sqlite3_memory_alarm`, deprecated) is
dropped after the call; `trace_v2`'s P and X stay `Ptr` by design (their
type depends on the event: kind `op`, read with `Library`'s accessors).
Every method table of the API is a struct of
closures `Library::table` builds into the library's memory (a handle
with views; by value only to a function with a destructor): a VFS and its
files' methods in safe Rust. Every function of the header is typed (the
not built aside). Rust calls the
library's own function pointers: each function of a method table
(`Library::TABLE_FIELD`, C's `tbl->FIELD(...)`) and each function pointer
a callback is given (`Library::TABLE_FIELD_N`); a callback may return a
handle; FTS5 (its API reached through SQL, tokenizers, auxiliary
functions) and a page cache in safe Rust. `sqlite3_mem_methods`,
`sqlite3_mutex_methods` and `sqlite3_pcache_methods` are not applicable
(D36).

## What a caller must know

A function can have Rust types and still be wrong; only a test shows it,
so every function is called by a test and its result checked
(libs/sqlite/tests/crate/sqlite3/apitest.rs). Behaviours the tests pin
down:

* `sqlite3_trace` and `sqlite3_profile` replace each other (each rewrites
  the connection's trace flags); a session keeps its changeset's size only
  when asked before a table is attached; a snapshot needs frames in the
  WAL; in shared cache a table lock shows when the statement runs.

## Summary

| Functions of sqlite3.h | 366 |
| --- | ---: |
| typed | 358 |
| raw pointer | 0 |
| missing | 0 |
| not built | 8 |
| not applicable (other platform, debug only, off by choice; among the not built) | 8 |
| **goal: typed** | **358** |
| called by a test of the crate | 358 |

| Needs | Functions |
| --- | ---: |
| not applicable | 8 |

| Other items of the header | Declared | In the safe API |
| --- | ---: | ---: |
| Constants | 537 | 0 as API (313 exist at the crate's root, where the translation uses them) |
| Method tables (structs of function pointers: Fts5ExtensionApi, fts5_api, fts5_tokenizer, fts5_tokenizer_v2, sqlite3_io_methods, sqlite3_mem_methods, sqlite3_module, sqlite3_mutex_methods, sqlite3_pcache_methods, sqlite3_pcache_methods2, sqlite3_vfs) | 11, 129 methods | 8 (a struct of closures); not applicable: sqlite3_mem_methods (the memory is crt's), sqlite3_mutex_methods (one thread at a time uses an instance), sqlite3_pcache_methods (ignored by the library (SQLITE_CONFIG_PCACHE)) |
| Data structs (Fts5PhraseIter, sqlite3_file, sqlite3_index_info, sqlite3_pcache_page, sqlite3_rtree_geometry, sqlite3_rtree_query_info, sqlite3_snapshot, sqlite3_vtab, sqlite3_vtab_cursor) | 9 | 9 (fields through views) |
| Callback types (fts5_extension_function, sqlite3_callback, sqlite3_destructor_type, sqlite3_syscall_ptr) | 4 | 0 |
| Global variables (sqlite3_version, sqlite3_temp_directory, sqlite3_data_directory) | 3 | 0 |

| Function | Status | Why not typed | Needs | Tested |
| --- | --- | --- | --- | --- |
| sqlite3_aggregate_context | typed |  |  | yes |
| sqlite3_aggregate_count | typed |  |  | yes |
| sqlite3_auto_extension | typed |  |  | yes |
| sqlite3_autovacuum_pages | typed |  |  | yes |
| sqlite3_backup_finish | typed |  |  | yes |
| sqlite3_backup_init | typed |  |  | yes |
| sqlite3_backup_pagecount | typed |  |  | yes |
| sqlite3_backup_remaining | typed |  |  | yes |
| sqlite3_backup_step | typed |  |  | yes |
| sqlite3_bind_blob | typed |  |  | yes |
| sqlite3_bind_blob64 | typed |  |  | yes |
| sqlite3_bind_double | typed |  |  | yes |
| sqlite3_bind_int | typed |  |  | yes |
| sqlite3_bind_int64 | typed |  |  | yes |
| sqlite3_bind_null | typed |  |  | yes |
| sqlite3_bind_parameter_count | typed |  |  | yes |
| sqlite3_bind_parameter_index | typed |  |  | yes |
| sqlite3_bind_parameter_name | typed |  |  | yes |
| sqlite3_bind_pointer | typed |  |  | yes |
| sqlite3_bind_text | typed |  |  | yes |
| sqlite3_bind_text16 | typed |  |  | yes |
| sqlite3_bind_text64 | typed |  |  | yes |
| sqlite3_bind_value | typed |  |  | yes |
| sqlite3_bind_zeroblob | typed |  |  | yes |
| sqlite3_bind_zeroblob64 | typed |  |  | yes |
| sqlite3_blob_bytes | typed |  |  | yes |
| sqlite3_blob_close | typed |  |  | yes |
| sqlite3_blob_open | typed |  |  | yes |
| sqlite3_blob_read | typed |  |  | yes |
| sqlite3_blob_reopen | typed |  |  | yes |
| sqlite3_blob_write | typed |  |  | yes |
| sqlite3_busy_handler | typed |  |  | yes |
| sqlite3_busy_timeout | typed |  |  | yes |
| sqlite3_cancel_auto_extension | typed |  |  | yes |
| sqlite3_carray_bind | typed |  |  | yes |
| sqlite3_carray_bind_v2 | typed |  |  | yes |
| sqlite3_changes | typed |  |  | yes |
| sqlite3_changes64 | typed |  |  | yes |
| sqlite3_clear_bindings | typed |  |  | yes |
| sqlite3_close | typed |  |  | yes |
| sqlite3_close_v2 | typed |  |  | yes |
| sqlite3_collation_needed | typed |  |  | yes |
| sqlite3_collation_needed16 | typed |  |  | yes |
| sqlite3_column_blob | typed |  |  | yes |
| sqlite3_column_bytes | typed |  |  | yes |
| sqlite3_column_bytes16 | typed |  |  | yes |
| sqlite3_column_count | typed |  |  | yes |
| sqlite3_column_database_name | typed |  |  | yes |
| sqlite3_column_database_name16 | typed |  |  | yes |
| sqlite3_column_decltype | typed |  |  | yes |
| sqlite3_column_decltype16 | typed |  |  | yes |
| sqlite3_column_double | typed |  |  | yes |
| sqlite3_column_int | typed |  |  | yes |
| sqlite3_column_int64 | typed |  |  | yes |
| sqlite3_column_name | typed |  |  | yes |
| sqlite3_column_name16 | typed |  |  | yes |
| sqlite3_column_origin_name | typed |  |  | yes |
| sqlite3_column_origin_name16 | typed |  |  | yes |
| sqlite3_column_table_name | typed |  |  | yes |
| sqlite3_column_table_name16 | typed |  |  | yes |
| sqlite3_column_text | typed |  |  | yes |
| sqlite3_column_text16 | typed |  |  | yes |
| sqlite3_column_type | typed |  |  | yes |
| sqlite3_column_value | typed |  |  | yes |
| sqlite3_commit_hook | typed |  |  | yes |
| sqlite3_compileoption_get | typed |  |  | yes |
| sqlite3_compileoption_used | typed |  |  | yes |
| sqlite3_complete | typed |  |  | yes |
| sqlite3_complete16 | typed |  |  | yes |
| sqlite3_config | typed |  |  | yes |
| sqlite3_context_db_handle | typed |  |  | yes |
| sqlite3_create_collation | typed |  |  | yes |
| sqlite3_create_collation16 | typed |  |  | yes |
| sqlite3_create_collation_v2 | typed |  |  | yes |
| sqlite3_create_filename | typed |  |  | yes |
| sqlite3_create_function | typed |  |  | yes |
| sqlite3_create_function16 | typed |  |  | yes |
| sqlite3_create_function_v2 | typed |  |  | yes |
| sqlite3_create_module | typed |  |  | yes |
| sqlite3_create_module_v2 | typed |  |  | yes |
| sqlite3_create_window_function | typed |  |  | yes |
| sqlite3_data_count | typed |  |  | yes |
| sqlite3_database_file_object | typed |  |  | yes |
| sqlite3_db_cacheflush | typed |  |  | yes |
| sqlite3_db_config | typed |  |  | yes |
| sqlite3_db_filename | typed |  |  | yes |
| sqlite3_db_handle | typed |  |  | yes |
| sqlite3_db_mutex | typed |  |  | yes |
| sqlite3_db_name | typed |  |  | yes |
| sqlite3_db_readonly | typed |  |  | yes |
| sqlite3_db_release_memory | typed |  |  | yes |
| sqlite3_db_status | typed |  |  | yes |
| sqlite3_db_status64 | typed |  |  | yes |
| sqlite3_declare_vtab | typed |  |  | yes |
| sqlite3_deserialize | typed |  |  | yes |
| sqlite3_drop_modules | typed |  |  | yes |
| sqlite3_enable_load_extension | typed |  |  | yes |
| sqlite3_enable_shared_cache | typed |  |  | yes |
| sqlite3_errcode | typed |  |  | yes |
| sqlite3_errmsg | typed |  |  | yes |
| sqlite3_errmsg16 | typed |  |  | yes |
| sqlite3_error_offset | typed |  |  | yes |
| sqlite3_errstr | typed |  |  | yes |
| sqlite3_exec | typed |  |  | yes |
| sqlite3_expanded_sql | typed |  |  | yes |
| sqlite3_expired | typed |  |  | yes |
| sqlite3_extended_errcode | typed |  |  | yes |
| sqlite3_extended_result_codes | typed |  |  | yes |
| sqlite3_file_control | typed |  |  | yes |
| sqlite3_filename_database | typed |  |  | yes |
| sqlite3_filename_journal | typed |  |  | yes |
| sqlite3_filename_wal | typed |  |  | yes |
| sqlite3_finalize | typed |  |  | yes |
| sqlite3_free | typed |  |  | yes |
| sqlite3_free_filename | typed |  |  | yes |
| sqlite3_free_table | typed |  |  | yes |
| sqlite3_get_autocommit | typed |  |  | yes |
| sqlite3_get_auxdata | typed |  |  | yes |
| sqlite3_get_clientdata | typed |  |  | yes |
| sqlite3_get_table | typed |  |  | yes |
| sqlite3_global_recover | typed |  |  | yes |
| sqlite3_hard_heap_limit64 | typed |  |  | yes |
| sqlite3_incomplete | typed |  |  | yes |
| sqlite3_initialize | typed |  |  | yes |
| sqlite3_interrupt | typed |  |  | yes |
| sqlite3_is_interrupted | typed |  |  | yes |
| sqlite3_keyword_check | typed |  |  | yes |
| sqlite3_keyword_count | typed |  |  | yes |
| sqlite3_keyword_name | typed |  |  | yes |
| sqlite3_last_insert_rowid | typed |  |  | yes |
| sqlite3_libversion | typed |  |  | yes |
| sqlite3_libversion_number | typed |  |  | yes |
| sqlite3_limit | typed |  |  | yes |
| sqlite3_load_extension | typed |  |  | yes |
| sqlite3_log | typed |  |  | yes |
| sqlite3_malloc | typed |  |  | yes |
| sqlite3_malloc64 | typed |  |  | yes |
| sqlite3_memory_alarm | typed |  |  | yes |
| sqlite3_memory_highwater | typed |  |  | yes |
| sqlite3_memory_used | typed |  |  | yes |
| sqlite3_mprintf | typed |  |  | yes |
| sqlite3_msize | typed |  |  | yes |
| sqlite3_mutex_alloc | typed |  |  | yes |
| sqlite3_mutex_enter | typed |  |  | yes |
| sqlite3_mutex_free | typed |  |  | yes |
| sqlite3_mutex_held | not built | debug builds only | not applicable |  |
| sqlite3_mutex_leave | typed |  |  | yes |
| sqlite3_mutex_notheld | not built | debug builds only | not applicable |  |
| sqlite3_mutex_try | typed |  |  | yes |
| sqlite3_next_stmt | typed |  |  | yes |
| sqlite3_normalized_sql | typed |  |  | yes |
| sqlite3_open | typed |  |  | yes |
| sqlite3_open16 | typed |  |  | yes |
| sqlite3_open_v2 | typed |  |  | yes |
| sqlite3_os_end | typed |  |  | yes |
| sqlite3_os_init | typed |  |  | yes |
| sqlite3_overload_function | typed |  |  | yes |
| sqlite3_prepare | typed |  |  | yes |
| sqlite3_prepare16 | typed |  |  | yes |
| sqlite3_prepare16_v2 | typed |  |  | yes |
| sqlite3_prepare16_v3 | typed |  |  | yes |
| sqlite3_prepare_v2 | typed |  |  | yes |
| sqlite3_prepare_v3 | typed |  |  | yes |
| sqlite3_preupdate_blobwrite | typed |  |  | yes |
| sqlite3_preupdate_count | typed |  |  | yes |
| sqlite3_preupdate_depth | typed |  |  | yes |
| sqlite3_preupdate_hook | typed |  |  | yes |
| sqlite3_preupdate_new | typed |  |  | yes |
| sqlite3_preupdate_old | typed |  |  | yes |
| sqlite3_profile | typed |  |  | yes |
| sqlite3_progress_handler | typed |  |  | yes |
| sqlite3_randomness | typed |  |  | yes |
| sqlite3_realloc | typed |  |  | yes |
| sqlite3_realloc64 | typed |  |  | yes |
| sqlite3_release_memory | typed |  |  | yes |
| sqlite3_reset | typed |  |  | yes |
| sqlite3_reset_auto_extension | typed |  |  | yes |
| sqlite3_result_blob | typed |  |  | yes |
| sqlite3_result_blob64 | typed |  |  | yes |
| sqlite3_result_double | typed |  |  | yes |
| sqlite3_result_error | typed |  |  | yes |
| sqlite3_result_error16 | typed |  |  | yes |
| sqlite3_result_error_code | typed |  |  | yes |
| sqlite3_result_error_nomem | typed |  |  | yes |
| sqlite3_result_error_toobig | typed |  |  | yes |
| sqlite3_result_int | typed |  |  | yes |
| sqlite3_result_int64 | typed |  |  | yes |
| sqlite3_result_null | typed |  |  | yes |
| sqlite3_result_pointer | typed |  |  | yes |
| sqlite3_result_str | typed |  |  | yes |
| sqlite3_result_subtype | typed |  |  | yes |
| sqlite3_result_text | typed |  |  | yes |
| sqlite3_result_text16 | typed |  |  | yes |
| sqlite3_result_text16be | typed |  |  | yes |
| sqlite3_result_text16le | typed |  |  | yes |
| sqlite3_result_text64 | typed |  |  | yes |
| sqlite3_result_value | typed |  |  | yes |
| sqlite3_result_zeroblob | typed |  |  | yes |
| sqlite3_result_zeroblob64 | typed |  |  | yes |
| sqlite3_rollback_hook | typed |  |  | yes |
| sqlite3_rtree_geometry_callback | typed |  |  | yes |
| sqlite3_rtree_query_callback | typed |  |  | yes |
| sqlite3_serialize | typed |  |  | yes |
| sqlite3_set_authorizer | typed |  |  | yes |
| sqlite3_set_auxdata | typed |  |  | yes |
| sqlite3_set_clientdata | typed |  |  | yes |
| sqlite3_set_errmsg | typed |  |  | yes |
| sqlite3_set_last_insert_rowid | typed |  |  | yes |
| sqlite3_setlk_timeout | typed |  |  | yes |
| sqlite3_shutdown | typed |  |  | yes |
| sqlite3_sleep | typed |  |  | yes |
| sqlite3_snapshot_cmp | typed |  |  | yes |
| sqlite3_snapshot_free | typed |  |  | yes |
| sqlite3_snapshot_get | typed |  |  | yes |
| sqlite3_snapshot_open | typed |  |  | yes |
| sqlite3_snapshot_recover | typed |  |  | yes |
| sqlite3_snprintf | typed |  |  | yes |
| sqlite3_soft_heap_limit | typed |  |  | yes |
| sqlite3_soft_heap_limit64 | typed |  |  | yes |
| sqlite3_sourceid | typed |  |  | yes |
| sqlite3_sql | typed |  |  | yes |
| sqlite3_status | typed |  |  | yes |
| sqlite3_status64 | typed |  |  | yes |
| sqlite3_step | typed |  |  | yes |
| sqlite3_stmt_busy | typed |  |  | yes |
| sqlite3_stmt_explain | typed |  |  | yes |
| sqlite3_stmt_isexplain | typed |  |  | yes |
| sqlite3_stmt_readonly | typed |  |  | yes |
| sqlite3_stmt_scanstatus | not built | its option makes SQLite 70% slower (D21) | not applicable |  |
| sqlite3_stmt_scanstatus_reset | not built | its option makes SQLite 70% slower (D21) | not applicable |  |
| sqlite3_stmt_scanstatus_v2 | not built | its option makes SQLite 70% slower (D21) | not applicable |  |
| sqlite3_stmt_status | typed |  |  | yes |
| sqlite3_str_append | typed |  |  | yes |
| sqlite3_str_appendall | typed |  |  | yes |
| sqlite3_str_appendchar | typed |  |  | yes |
| sqlite3_str_appendf | typed |  |  | yes |
| sqlite3_str_errcode | typed |  |  | yes |
| sqlite3_str_finish | typed |  |  | yes |
| sqlite3_str_free | typed |  |  | yes |
| sqlite3_str_length | typed |  |  | yes |
| sqlite3_str_new | typed |  |  | yes |
| sqlite3_str_reset | typed |  |  | yes |
| sqlite3_str_truncate | typed |  |  | yes |
| sqlite3_str_value | typed |  |  | yes |
| sqlite3_str_vappendf | typed |  |  | yes |
| sqlite3_strglob | typed |  |  | yes |
| sqlite3_stricmp | typed |  |  | yes |
| sqlite3_strlike | typed |  |  | yes |
| sqlite3_strnicmp | typed |  |  | yes |
| sqlite3_system_errno | typed |  |  | yes |
| sqlite3_table_column_metadata | typed |  |  | yes |
| sqlite3_test_control | typed |  |  | yes |
| sqlite3_thread_cleanup | typed |  |  | yes |
| sqlite3_threadsafe | typed |  |  | yes |
| sqlite3_total_changes | typed |  |  | yes |
| sqlite3_total_changes64 | typed |  |  | yes |
| sqlite3_trace | typed |  |  | yes |
| sqlite3_trace_v2 | typed |  |  | yes |
| sqlite3_transfer_bindings | typed |  |  | yes |
| sqlite3_txn_state | typed |  |  | yes |
| sqlite3_unlock_notify | typed |  |  | yes |
| sqlite3_update_hook | typed |  |  | yes |
| sqlite3_uri_boolean | typed |  |  | yes |
| sqlite3_uri_int64 | typed |  |  | yes |
| sqlite3_uri_key | typed |  |  | yes |
| sqlite3_uri_parameter | typed |  |  | yes |
| sqlite3_user_data | typed |  |  | yes |
| sqlite3_value_blob | typed |  |  | yes |
| sqlite3_value_bytes | typed |  |  | yes |
| sqlite3_value_bytes16 | typed |  |  | yes |
| sqlite3_value_double | typed |  |  | yes |
| sqlite3_value_dup | typed |  |  | yes |
| sqlite3_value_encoding | typed |  |  | yes |
| sqlite3_value_free | typed |  |  | yes |
| sqlite3_value_frombind | typed |  |  | yes |
| sqlite3_value_int | typed |  |  | yes |
| sqlite3_value_int64 | typed |  |  | yes |
| sqlite3_value_nochange | typed |  |  | yes |
| sqlite3_value_numeric_type | typed |  |  | yes |
| sqlite3_value_pointer | typed |  |  | yes |
| sqlite3_value_subtype | typed |  |  | yes |
| sqlite3_value_text | typed |  |  | yes |
| sqlite3_value_text16 | typed |  |  | yes |
| sqlite3_value_text16be | typed |  |  | yes |
| sqlite3_value_text16le | typed |  |  | yes |
| sqlite3_value_type | typed |  |  | yes |
| sqlite3_vfs_find | typed |  |  | yes |
| sqlite3_vfs_register | typed |  |  | yes |
| sqlite3_vfs_unregister | typed |  |  | yes |
| sqlite3_vmprintf | typed |  |  | yes |
| sqlite3_vsnprintf | typed |  |  | yes |
| sqlite3_vtab_collation | typed |  |  | yes |
| sqlite3_vtab_config | typed |  |  | yes |
| sqlite3_vtab_distinct | typed |  |  | yes |
| sqlite3_vtab_in | typed |  |  | yes |
| sqlite3_vtab_in_first | typed |  |  | yes |
| sqlite3_vtab_in_next | typed |  |  | yes |
| sqlite3_vtab_nochange | typed |  |  | yes |
| sqlite3_vtab_on_conflict | typed |  |  | yes |
| sqlite3_vtab_rhs_value | typed |  |  | yes |
| sqlite3_wal_autocheckpoint | typed |  |  | yes |
| sqlite3_wal_checkpoint | typed |  |  | yes |
| sqlite3_wal_checkpoint_v2 | typed |  |  | yes |
| sqlite3_wal_hook | typed |  |  | yes |
| sqlite3_win32_set_directory | not built | Windows only | not applicable |  |
| sqlite3_win32_set_directory16 | not built | Windows only | not applicable |  |
| sqlite3_win32_set_directory8 | not built | Windows only | not applicable |  |
| sqlite3changegroup_add | typed |  |  | yes |
| sqlite3changegroup_add_change | typed |  |  | yes |
| sqlite3changegroup_add_strm | typed |  |  | yes |
| sqlite3changegroup_change_begin | typed |  |  | yes |
| sqlite3changegroup_change_blob | typed |  |  | yes |
| sqlite3changegroup_change_double | typed |  |  | yes |
| sqlite3changegroup_change_finish | typed |  |  | yes |
| sqlite3changegroup_change_int64 | typed |  |  | yes |
| sqlite3changegroup_change_null | typed |  |  | yes |
| sqlite3changegroup_change_text | typed |  |  | yes |
| sqlite3changegroup_config | typed |  |  | yes |
| sqlite3changegroup_delete | typed |  |  | yes |
| sqlite3changegroup_new | typed |  |  | yes |
| sqlite3changegroup_output | typed |  |  | yes |
| sqlite3changegroup_output_strm | typed |  |  | yes |
| sqlite3changegroup_schema | typed |  |  | yes |
| sqlite3changeset_apply | typed |  |  | yes |
| sqlite3changeset_apply_strm | typed |  |  | yes |
| sqlite3changeset_apply_v2 | typed |  |  | yes |
| sqlite3changeset_apply_v2_strm | typed |  |  | yes |
| sqlite3changeset_apply_v3 | typed |  |  | yes |
| sqlite3changeset_apply_v3_strm | typed |  |  | yes |
| sqlite3changeset_concat | typed |  |  | yes |
| sqlite3changeset_concat_strm | typed |  |  | yes |
| sqlite3changeset_conflict | typed |  |  | yes |
| sqlite3changeset_finalize | typed |  |  | yes |
| sqlite3changeset_fk_conflicts | typed |  |  | yes |
| sqlite3changeset_invert | typed |  |  | yes |
| sqlite3changeset_invert_strm | typed |  |  | yes |
| sqlite3changeset_new | typed |  |  | yes |
| sqlite3changeset_next | typed |  |  | yes |
| sqlite3changeset_old | typed |  |  | yes |
| sqlite3changeset_op | typed |  |  | yes |
| sqlite3changeset_pk | typed |  |  | yes |
| sqlite3changeset_start | typed |  |  | yes |
| sqlite3changeset_start_strm | typed |  |  | yes |
| sqlite3changeset_start_v2 | typed |  |  | yes |
| sqlite3changeset_start_v2_strm | typed |  |  | yes |
| sqlite3rebaser_configure | typed |  |  | yes |
| sqlite3rebaser_create | typed |  |  | yes |
| sqlite3rebaser_delete | typed |  |  | yes |
| sqlite3rebaser_rebase | typed |  |  | yes |
| sqlite3rebaser_rebase_strm | typed |  |  | yes |
| sqlite3session_attach | typed |  |  | yes |
| sqlite3session_changeset | typed |  |  | yes |
| sqlite3session_changeset_size | typed |  |  | yes |
| sqlite3session_changeset_strm | typed |  |  | yes |
| sqlite3session_config | typed |  |  | yes |
| sqlite3session_create | typed |  |  | yes |
| sqlite3session_delete | typed |  |  | yes |
| sqlite3session_diff | typed |  |  | yes |
| sqlite3session_enable | typed |  |  | yes |
| sqlite3session_indirect | typed |  |  | yes |
| sqlite3session_isempty | typed |  |  | yes |
| sqlite3session_memory_used | typed |  |  | yes |
| sqlite3session_object_config | typed |  |  | yes |
| sqlite3session_patchset | typed |  |  | yes |
| sqlite3session_patchset_strm | typed |  |  | yes |
| sqlite3session_table_filter | typed |  |  | yes |
