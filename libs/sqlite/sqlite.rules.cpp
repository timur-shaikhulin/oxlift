// SQLite's rules: data for the core rules (cir-rust --list-rules), at the
// core behaviour of coreVersion. Compiled into the translator (CMake
// OXLIFT_RULES_DIR); checked by `cir-rust --check-rules sqlite`; applied by
// `oxlift --rules sqlite` (Policy.h: decisions > allocator families and
// patterns > core rules). What the rules leave unsafe, and why:
// <out>/oxlift-report.json.
#include "clang/CIR/Oxlift/Library.h"

using namespace clang::oxlift;

OXLIFT_LIBRARY(sqlite) {
  L.version = "3.55.0";
  L.coreVersion = 1;
  L.apiHeader = "sqlite3.h";

  AllocFamily &heap = L.allocators({"sqlite3_malloc", "sqlite3_malloc64"}, "sqlite3_free",
                                   {"sqlite3_realloc", "sqlite3_realloc64"},
                                   "the allocator's own functions read the size header before a block "
                                   "(sqlite3MemSize: p[-1]), not its bytes");
  heap.readsHeader = true;

  L.force(Rule::AllocAllocator, {"sqlite3DbMallocRawNN"},
          "a lookaside slot is an allocation, which sqlite3DbFree frees",
          "sqlite3.c sqlite3DbMallocRawNN: returns a slot of db->lookaside (pSmallFree / pFree) or "
          "dbMallocRawFinish; sqlite3DbFree puts a lookaside slot back (isLookaside)");

  // ---- the API's pointer facts: what the header's
  // documentation says and the code does not show. A value is a list of
  // TARGET=FACT (TARGET: a parameter's name, `*` every char const *
  // parameter, `*void` every void * parameter, `return`); a function's own
  // decision replaces the pattern for it, so it lists all its targets.
  auto fact = [&](Rule r, std::vector<std::string> fns, std::string value, std::string reason, std::string evidence,
                  const char *file = __builtin_FILE(), unsigned line = __builtin_LINE()) {
    L.force(r, std::move(fns), std::move(reason), std::move(evidence), file, line).value = std::move(value);
  };

  // lengths: UTF-8 text is zero-terminated unless a length comes with it
  L.pattern(Rule::ApiLength, false, "utf8", "sqlite3*",
            "sqlite3.h: the API's text is UTF-8, zero-terminated unless a byte count is given (the "
            "\"interface conventions\" of every CAPI3REF block; the text a callback is given too)")
      .value = "*=nul; return=nul; cb*=nul";
  fact(Rule::ApiLength, {"sqlite3_bind_blob", "sqlite3_bind_blob64", "sqlite3_bind_text", "sqlite3_bind_text64"},
       "zData=param:nData", "the bound value's bytes", "sqlite3.h sqlite3_bind_blob: \"the number of bytes in the value\"");
  fact(Rule::ApiLength, {"sqlite3_bind_text16"}, "zData=param:n", "the bound value's bytes",
       "sqlite3.h sqlite3_bind_text16: the fourth parameter is the number of bytes");
  fact(Rule::ApiLength, {"sqlite3_blob_read", "sqlite3_blob_write"}, "z=param:n", "n bytes read or written",
       "sqlite3.h sqlite3_blob_read: \"reads N bytes of data\"");
  fact(Rule::ApiLength,
       {"sqlite3_result_blob", "sqlite3_result_blob64", "sqlite3_result_text", "sqlite3_result_text64",
        "sqlite3_result_text16", "sqlite3_result_text16be", "sqlite3_result_text16le", "sqlite3_result_error",
        "sqlite3_result_error16"},
       "z=param:n", "the result's bytes", "sqlite3.h sqlite3_result_blob: \"the third parameter ... the number of bytes\"");
  fact(Rule::ApiLength,
       {"sqlite3_prepare", "sqlite3_prepare_v2", "sqlite3_prepare_v3", "sqlite3_prepare16", "sqlite3_prepare16_v2",
        "sqlite3_prepare16_v3"},
       "zSql=param:nBytes", "the SQL's bytes", "sqlite3.h sqlite3_prepare: \"nByte ... the maximum length of zSql in bytes\"");
  fact(Rule::ApiLength, {"sqlite3_str_append"}, "z=param:N", "N bytes appended",
       "sqlite3.h sqlite3_str_append: \"appends the first N bytes from string S\"");
  fact(Rule::ApiLength, {"sqlite3_snprintf", "sqlite3_vsnprintf"}, "zBuf=param:n; zFormat=nul; return=nul",
       "the buffer's size", "sqlite3.h sqlite3_snprintf: \"the first parameter is the length of the buffer\"");
  fact(Rule::ApiLength, {"sqlite3_randomness"}, "pBuf=param:N", "N random bytes",
       "sqlite3.h sqlite3_randomness: \"N bytes of randomness ... into the buffer P\"");
  fact(Rule::ApiLength, {"sqlite3_deserialize"}, "zSchema=nul; pData=param:szBuf", "the buffer's size",
       "sqlite3.h sqlite3_deserialize: \"P ... the deserialized database, ... of M bytes\"");
  fact(Rule::ApiLength, {"sqlite3_serialize"}, "zSchema=nul; return=out:piSize", "the size it writes",
       "sqlite3.h sqlite3_serialize: \"the size of the database in bytes is written into *P\"");
  fact(Rule::ApiLength, {"sqlite3_aggregate_context"}, "return=param:nByte", "the context's size",
       "sqlite3.h sqlite3_aggregate_context: \"allocates N bytes of memory\"");
  fact(Rule::ApiLength, {"sqlite3_column_blob"}, "return=function:sqlite3_column_bytes", "its size, by its companion",
       "sqlite3.h sqlite3_column_blob: \"use sqlite3_column_bytes() to find the size\"");
  fact(Rule::ApiLength, {"sqlite3_value_blob"}, "return=function:sqlite3_value_bytes", "its size, by its companion",
       "sqlite3.h sqlite3_value_blob: the size from sqlite3_value_bytes()");
  fact(Rule::ApiLength,
       {"sqlite3_column_text16", "sqlite3_value_text16", "sqlite3_errmsg16", "sqlite3_column_name16",
        "sqlite3_column_decltype16"},
       "return=nul16", "UTF-16 text, zero-terminated", "sqlite3.h: the 16 forms return zero-terminated UTF-16");
  fact(Rule::ApiLength, {"sqlite3_value_text16be"}, "return=nul16be", "UTF-16BE text, zero-terminated",
       "sqlite3.h sqlite3_value_text16be: zero-terminated big-endian UTF-16");
  fact(Rule::ApiLength, {"sqlite3_value_text16le"}, "return=nul16le", "UTF-16LE text, zero-terminated",
       "sqlite3.h sqlite3_value_text16le: zero-terminated little-endian UTF-16");
  fact(Rule::ApiLength, {"sqlite3_open16"}, "zFilename=nul16", "UTF-16, zero-terminated",
       "sqlite3.h sqlite3_open16: the filename is UTF-16 in native byte order");
  fact(Rule::ApiLength, {"sqlite3_complete16"}, "zSql=nul16", "UTF-16, zero-terminated",
       "sqlite3.h sqlite3_complete16: a zero-terminated UTF-16 string");
  fact(Rule::ApiLength, {"sqlite3_create_function16"}, "zFunctionName=nul16; xSFunc.2=param:1; xStep.2=param:1",
       "UTF-16, zero-terminated; a function's arguments", "sqlite3.h sqlite3_create_function16: the name in UTF-16");
  fact(Rule::ApiLength, {"sqlite3_create_collation16"}, "zName=nul16; xCompare.2=param:1; xCompare.4=param:3",
       "UTF-16, zero-terminated; the two strings compared",
       "sqlite3.h sqlite3_create_collation16: the name in UTF-16");
  fact(Rule::ApiLength, {"sqlite3_drop_modules"}, "azNames=nul", "a NULL-terminated array",
       "sqlite3.h sqlite3_drop_modules: \"a NULL-terminated list of names\"");
  fact(Rule::ApiLength, {"sqlite3_create_filename"}, "*=nul; azParam=param:nParam; return=nul", "2*N key/values",
       "sqlite3.h sqlite3_create_filename: \"an array of 2*N pointers\"");

  // what a callback is given: the lengths C passes with it
  fact(Rule::ApiLength, {"sqlite3_create_function", "sqlite3_create_function_v2"},
       "*=nul; xSFunc.2=param:1; xStep.2=param:1", "a function's arguments: argc values",
       "sqlite3.h sqlite3_create_function: \"an array of pointers to sqlite3_value objects ... the number of arguments\"");
  fact(Rule::ApiLength, {"sqlite3_create_window_function"}, "*=nul; xStep.2=param:1; xInverse.2=param:1",
       "a function's arguments: argc values", "sqlite3.h sqlite3_create_window_function: xStep, xInverse as xStep");
  fact(Rule::ApiLength, {"sqlite3_create_collation", "sqlite3_create_collation_v2"},
       "*=nul; xCompare.2=param:1; xCompare.4=param:3", "the two strings compared, each with its length",
       "sqlite3.h sqlite3_create_collation: \"the length of the first string, a pointer to the first string ...\"");
  fact(Rule::ApiLength, {"sqlite3_exec"}, "*=nul; cb*=nul; xCallback.2=param:1; xCallback.3=param:1",
       "a row's values and its column names: argc each",
       "sqlite3.h sqlite3_exec: \"the number of columns ... an array of pointers to strings ... column names\"");
  fact(Rule::ApiLength, {"sqlite3_collation_needed16"}, "xCollNeeded16.3=nul16", "the name in UTF-16",
       "sqlite3.h sqlite3_collation_needed16: the name of the collation in UTF-16");
  fact(Rule::ApiLength, {"sqlite3_unlock_notify"}, "xNotify.0=param:1", "the array of user data: nArg",
       "sqlite3.h sqlite3_unlock_notify: \"an array of void* context pointers ... the number of entries\"");
  fact(Rule::ApiLength,
       {"sqlite3changeset_apply_strm", "sqlite3changeset_start_strm", "sqlite3changeset_start_v2_strm",
        "sqlite3changegroup_add_strm"},
       "cb*=nul; xInput.1=param:2", "the input buffer: *pnData bytes",
       "sqlite3.h \"Streaming Versions of API functions\": xInput \"... a buffer of *pnData bytes\"");
  fact(Rule::ApiLength, {"sqlite3changeset_invert_strm", "sqlite3rebaser_rebase_strm"},
       "xInput.1=param:2; xOutput.1=param:2", "the input buffer: *pnData bytes; the output: nData bytes",
       "sqlite3.h \"Streaming Versions of API functions\": xInput, xOutput");
  fact(Rule::ApiLength, {"sqlite3changeset_concat_strm"}, "xInputA.1=param:2; xInputB.1=param:2; xOutput.1=param:2",
       "the input buffers: *pnData bytes; the output: nData bytes",
       "sqlite3.h \"Streaming Versions of API functions\": xInput, xOutput");
  fact(Rule::ApiLength, {"sqlite3session_changeset_strm", "sqlite3session_patchset_strm", "sqlite3changegroup_output_strm"},
       "xOutput.1=param:2", "the output: nData bytes", "sqlite3.h \"Streaming Versions of API functions\": xOutput");

  // owners: what the library returns stays the library's, unless it says
  // the caller frees it
  L.pattern(Rule::ApiOwner, false, "library", "sqlite3*",
            "sqlite3.h: a pointer the API returns is the library's unless the function's block says "
            "the caller frees it").value = "return=library";
  fact(Rule::ApiOwner,
       {"sqlite3_mprintf", "sqlite3_vmprintf", "sqlite3_expanded_sql", "sqlite3_str_finish", "sqlite3_malloc",
        "sqlite3_malloc64", "sqlite3_realloc", "sqlite3_realloc64"},
       "return=caller:sqlite3_free", "the caller frees it with sqlite3_free",
       "sqlite3.h sqlite3_mprintf: \"... obtained from sqlite3_malloc64() ... released by sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3_create_filename"}, "return=caller:sqlite3_free_filename",
       "freed with sqlite3_free_filename", "sqlite3.h sqlite3_create_filename: \"freed by sqlite3_free_filename()\"");
  fact(Rule::ApiOwner, {"sqlite3_snprintf", "sqlite3_vsnprintf"}, "return=into:zBuf", "it returns its buffer",
       "sqlite3.h sqlite3_snprintf: \"returns a pointer to its buffer\"");
  fact(Rule::ApiOwner, {"sqlite3_exec", "sqlite3_load_extension"},
       "pzErrMsg=caller:sqlite3_free", "the error message is the caller's",
       "sqlite3.h sqlite3_exec: \"... free the error message string ... using sqlite3_free()\"");
  fact(Rule::ApiOwner,
       {"sqlite3_prepare", "sqlite3_prepare_v2", "sqlite3_prepare_v3", "sqlite3_prepare16", "sqlite3_prepare16_v2",
        "sqlite3_prepare16_v3"},
       "pzTail=into:zSql", "the unused rest of the SQL",
       "sqlite3.h sqlite3_prepare: \"*pzTail is made to point to the first byte past the end of the first SQL statement\"");
  fact(Rule::ApiOwner, {"sqlite3_table_column_metadata"}, "pzDataType=library; pzCollSeq=library",
       "the library's strings", "sqlite3.h sqlite3_table_column_metadata: \"memory ... managed internally\"");
  fact(Rule::ApiOwner, {"sqlite3_keyword_name"}, "pzName=library", "a static keyword",
       "sqlite3.h sqlite3_keyword_name: \"a pointer to the keyword ... not zero-terminated\"");
  fact(Rule::ApiLength, {"sqlite3_keyword_name"}, "pzName=out:pnName", "its length, written to *pnName",
       "sqlite3.h sqlite3_keyword_name: \"the length ... in *L\"");

  // kinds: a void * is user data handed back to a callback, unless it is a
  // buffer or the allocator's own block
  L.pattern(Rule::ApiKind, false, "userdata", "sqlite3*",
            "sqlite3.h: a void * the API takes is the application's data, given back to its "
            "callbacks, first among what a callback is given").value = "*void=userdata; cb*void=userdata";
  fact(Rule::ApiKind, {"sqlite3_create_collation", "sqlite3_create_collation16"},
       "*void=userdata; cb*void=userdata; xCompare.2=bytes_in; xCompare.4=bytes_in", "the two strings compared",
       "sqlite3.h sqlite3_create_collation: the strings are given as void pointers with their lengths");
  fact(Rule::ApiKind, {"sqlite3_create_collation_v2"},
       "*void=userdata; cb*void=userdata; xCompare.2=bytes_in; xCompare.4=bytes_in; xDel=destructor",
       "the two strings compared; the destructor of the user data",
       "sqlite3.h sqlite3_create_collation_v2: \"the xDestroy argument ... called when the collating function is deleted\"");
  // destructors: a void (*)(void *) that frees what the function was given
  // (a hook has the same type: the header's words decide)
  fact(Rule::ApiKind, {"sqlite3_create_function_v2", "sqlite3_create_window_function", "sqlite3_create_module_v2"},
       "*void=userdata; cb*void=userdata; xDestroy=destructor", "the destructor of the user data",
       "sqlite3.h sqlite3_create_function_v2: \"xDestroy ... the destructor for the application data pointer\"");
  fact(Rule::ApiKind, {"sqlite3_autovacuum_pages", "sqlite3_set_clientdata"},
       "*void=userdata; cb*void=userdata; xDestructor=destructor", "the destructor of the user data",
       "sqlite3.h sqlite3_autovacuum_pages: \"X ... the destructor for the P argument\"; sqlite3_set_clientdata likewise");
  fact(Rule::ApiKind,
       {"sqlite3_bind_blob", "sqlite3_bind_blob64", "sqlite3_bind_text", "sqlite3_bind_text16", "sqlite3_bind_text64",
        "sqlite3_result_blob", "sqlite3_result_blob64", "sqlite3_result_text", "sqlite3_result_text16",
        "sqlite3_result_text16be", "sqlite3_result_text16le", "sqlite3_result_text64"},
       "*void=userdata; xDel=destructor", "the destructor of the value's bytes",
       "sqlite3.h sqlite3_bind_blob: \"The fifth argument ... is a destructor used to dispose of the BLOB or string\"");
  fact(Rule::ApiKind, {"sqlite3_bind_pointer", "sqlite3_result_pointer"}, "*void=userdata; xDestructor=destructor",
       "the destructor of the pointer", "sqlite3.h sqlite3_bind_pointer: \"D is a destructor for P\"");
  fact(Rule::ApiKind, {"sqlite3_rtree_query_callback"}, "*void=userdata; cb*void=userdata; xDestructor=destructor",
       "the destructor of pContext", "sqlite3.h sqlite3_rtree_query_callback: \"xDestructor ... called with pContext\"");
  fact(Rule::ApiKind, {"sqlite3_set_auxdata"}, "*void=userdata; xDelete=destructor", "the destructor of the metadata",
       "sqlite3.h sqlite3_set_auxdata: \"a destructor function ... for the metadata\"");
  // method tables: what their functions are given, by the table's
  // name (targets FIELD.J)
  fact(Rule::ApiKind, {"sqlite3_module"},
       "*void=userdata; cb*void=userdata; xCreate.4=handle_out; xCreate.5=string_out; xConnect.4=handle_out; "
       "xConnect.5=string_out; xOpen.1=handle_out; xRowid.1=out; xUpdate.3=out; xIntegrity.4=string_out; "
       "xFindFunction.3=op; xFindFunction.4=op",
       "a virtual table's functions: the table and cursor they make, the error they give, the rowid they write; the "
       "places xFindFunction writes a function and its user data to (the library's pointers)",
       "sqlite3.h sqlite3_module: \"... *ppVTab ... *pzErr ... sqlite3_mprintf()\"; xRowid \"... into *pRowid\"");
  fact(Rule::ApiLength, {"sqlite3_module"},
       "cb*=nul; xCreate.3=param:2; xConnect.3=param:2; xFilter.4=param:3; xUpdate.2=param:1",
       "a virtual table's arguments: argc strings; xFilter's and xUpdate's argc values",
       "sqlite3.h sqlite3_module: xCreate's argv, xFilter's argv, xUpdate's argv with their argc");
  // the VFS: a file's bytes read and written, the places a
  // function writes, the pointers an op gives (file_control, shared memory)
  fact(Rule::ApiKind, {"sqlite3_io_methods"},
       "xRead.1=bytes_out; xWrite.1=bytes_in; xFileSize.1=out; xCheckReservedLock.1=out; xFileControl.2=op; "
       "xShmMap.4=op; xFetch.3=op; xUnfetch.2=op",
       "a file's functions: the buffer xRead fills and xWrite gives, the size and lock state they write",
       "sqlite3.h sqlite3_io_methods: xRead(sqlite3_file*, void*, int iAmt, sqlite3_int64 iOfst), ...");
  fact(Rule::ApiLength, {"sqlite3_io_methods"}, "xRead.1=param:2; xWrite.1=param:2", "iAmt bytes",
       "sqlite3.h sqlite3_io_methods: xRead and xWrite of iAmt bytes at iOfst");
  fact(Rule::ApiKind, {"sqlite3_vfs"},
       "xOpen.1=filename; xOpen.4=out; xAccess.3=out; xFullPathname.3=bytes_out; xDlError.2=bytes_out; xDlSym.1=op; xDlClose.1=op; "
       "xRandomness.2=bytes_out; xCurrentTime.1=out; xGetLastError.2=bytes_out; xCurrentTimeInt64.1=out; "
       "xSetSystemCall.2=op",
       "a VFS's functions: the flags, answers and times they write, the buffers they fill",
       "sqlite3.h sqlite3_vfs: xOpen(..., int *pOutFlags), xAccess(..., int *pResOut), xFullPathname(..., int nOut, "
       "char *zOut), xRandomness(..., int nByte, char *zOut), ...");
  fact(Rule::ApiLength, {"sqlite3_vfs"},
       "cb*=nul; xFullPathname.3=param:2; xDlError.2=param:1; xRandomness.2=param:1; xGetLastError.2=param:1",
       "names are strings; the buffers are as long as their sizes",
       "sqlite3.h sqlite3_vfs: zOut of nOut bytes, zErrMsg of nByte bytes");
  // FTS5 (fts5_api, reached through SQL: `SELECT fts5(?1)` with
  // sqlite3_bind_pointer's "fts5_api_ptr"), its tokenizers and the API of
  // its auxiliary functions; a page cache (sqlite3_pcache_methods2, given
  // through sqlite3_config's SQLITE_CONFIG_PCACHE2)
  const char *fts5h = "sqlite3.h (fts5.h): \"Extension API\", \"Custom Tokenizers\", fts5_api";
  fact(Rule::ApiReach, {"fts5_api", "sqlite3_pcache_methods2"}, "yes",
       "reached through SQL (fts5(?1)) or sqlite3_config(SQLITE_CONFIG_PCACHE2, ...)", fts5h);
  fact(Rule::ApiKind, {"fts5_api"},
       "xCreateTokenizer.2=userdata; xCreateTokenizer.4=destructor; xFindTokenizer.2=op; "
       "xCreateFunction.2=userdata; xCreateFunction.4=destructor; xCreateTokenizer_v2.2=userdata; "
       "xCreateTokenizer_v2.4=destructor; xFindTokenizer_v2.2=op; xFindTokenizer_v2.3=handle_out",
       "a tokenizer's or a function's user data (the closures capture it), its destructor; what xFindTokenizer writes", fts5h);
  fact(Rule::ApiLength, {"fts5_api"}, "cb*=nul; xCreateFunction.3.4=param:3",
       "names are strings; an auxiliary function's nVal values", fts5h);
  fact(Rule::ApiKind, {"fts5_tokenizer"},
       "xCreate.0=userdata; xCreate.3=handle_out; xTokenize.1=op; xTokenize.3=bytes_in; xTokenize.5.0=op; "
       "xTokenize.5.2=bytes_in",
       "xCreate's user data and the tokenizer it makes; the text xTokenize is given, its context passed to xToken", fts5h);
  fact(Rule::ApiLength, {"fts5_tokenizer"},
       "xCreate.1=param:2; xTokenize.3=param:4; xTokenize.5.2=param:3",
       "nArg arguments, nText bytes of text, nToken bytes of a token", fts5h);
  fact(Rule::ApiKind, {"fts5_tokenizer_v2"},
       "xCreate.0=userdata; xCreate.3=handle_out; xTokenize.1=op; xTokenize.3=bytes_in; "
       "xTokenize.5=bytes_in; xTokenize.7.0=op; xTokenize.7.2=bytes_in",
       "as fts5_tokenizer's, and the locale", fts5h);
  fact(Rule::ApiLength, {"fts5_tokenizer_v2"},
       "xCreate.1=param:2; xTokenize.3=param:4; xTokenize.5=param:6; xTokenize.7.2=param:3",
       "nArg arguments, nText bytes of text, nLocale of the locale, nToken of a token", fts5h);
  fact(Rule::ApiKind, {"Fts5ExtensionApi"},
       "xRowCount.1=out; xColumnTotalSize.2=out; xTokenize.1=bytes_in; xTokenize.3=userdata; "
       "xTokenize.4.0=userdata; xTokenize.4.2=bytes_in; xInstCount.1=out; xInst.2=out; xInst.3=out; "
       "xInst.4=out; xColumnText.2=op; xColumnText.3=out; xColumnSize.2=out; xQueryPhrase.2=userdata; "
       "xQueryPhrase.3.2=userdata; xSetAuxdata.1=userdata; xSetAuxdata.2=destructor; xPhraseFirst.3=out; "
       "xPhraseFirst.4=out; xPhraseNext.2=inout; xPhraseNext.3=inout; xPhraseFirstColumn.3=out; "
       "xPhraseNextColumn.2=inout; xQueryToken.3=op; xQueryToken.4=out; xInstToken.3=op; xInstToken.4=out; "
       "xColumnLocale.2=op; xColumnLocale.3=out; xTokenize_v2.1=bytes_in; xTokenize_v2.3=bytes_in; "
       "xTokenize_v2.5=userdata; xTokenize_v2.6.0=userdata; xTokenize_v2.6.2=bytes_in",
       "counts and positions it writes, text it is given, user data of the callbacks (the closures capture it)", fts5h);
  fact(Rule::ApiLength, {"Fts5ExtensionApi"},
       "xTokenize.1=param:2; xTokenize.4.2=param:3; xTokenize_v2.1=param:2; xTokenize_v2.3=param:4; "
       "xTokenize_v2.6.2=param:3",
       "nText bytes of text, nLocale of the locale, nToken of a token", fts5h);
  fact(Rule::ApiKind, {"sqlite3_pcache_methods2"}, "*void=userdata; cb*void=userdata",
       "pArg, given to xInit and xShutdown (the closures capture what they need)",
       "sqlite3.h sqlite3_pcache_methods2: \"The pArg element ... passed as the only parameter to xInit and xShutdown\"");
  fact(Rule::ApiKind, {"sqlite3_collation_needed16"}, "*void=userdata; cb*void=userdata; xCollNeeded16.3=bytes_in",
       "the name of the collation", "sqlite3.h sqlite3_collation_needed16: the name as UTF-16 text");
  fact(Rule::ApiKind, {"sqlite3_unlock_notify"}, "*void=userdata; xNotify.0=userdata", "the user data of each connection",
       "sqlite3.h sqlite3_unlock_notify: \"an array of void* context pointers\"");
  fact(Rule::ApiKind,
       {"sqlite3changeset_apply_strm", "sqlite3changeset_apply_v2_strm", "sqlite3changeset_apply_v3_strm",
        "sqlite3changeset_start_strm", "sqlite3changeset_start_v2_strm", "sqlite3changegroup_add_strm"},
       "*void=userdata; cb*void=userdata; xInput.1=bytes_out; xInput.2=inout", "the buffer xInput fills, its size",
       "sqlite3.h \"Streaming Versions of API functions\": xInput copies up to *pnData bytes into pData");
  fact(Rule::ApiKind, {"sqlite3changeset_invert_strm", "sqlite3rebaser_rebase_strm"},
       "*void=userdata; cb*void=userdata; xInput.1=bytes_out; xInput.2=inout; xOutput.1=bytes_in",
       "the buffers of xInput, xOutput",
       "sqlite3.h \"Streaming Versions of API functions\": xInput fills pData, xOutput is given pData");
  fact(Rule::ApiKind, {"sqlite3changeset_concat_strm"},
       "*void=userdata; cb*void=userdata; xInputA.1=bytes_out; xInputA.2=inout; xInputB.1=bytes_out; xInputB.2=inout; "
       "xOutput.1=bytes_in",
       "the buffers of xInput, xOutput", "sqlite3.h \"Streaming Versions of API functions\"");
  fact(Rule::ApiKind, {"sqlite3session_changeset_strm", "sqlite3session_patchset_strm", "sqlite3changegroup_output_strm"},
       "*void=userdata; cb*void=userdata; xOutput.1=bytes_in", "the buffer xOutput is given",
       "sqlite3.h \"Streaming Versions of API functions\": xOutput is given nData bytes at pData");
  fact(Rule::ApiKind, {"sqlite3_auto_extension", "sqlite3_cancel_auto_extension"},
       "xInit=cast:sqlite3AutoLoadExtensions; xInit.1=string_out; xInit.2=unused",
       "called as an extension's entry point (by sqlite3AutoLoadExtensions): the connection, its error message "
       "(the library frees it), the API table (for C's extensions)", "sqlite3.h sqlite3_auto_extension: \"... as if it were an extension's "
       "entry point\" (int (*)(sqlite3*, char**, const sqlite3_api_routines*))");
  fact(Rule::ApiKind, {"sqlite3_serialize"}, "return=alloc", "a copy the caller frees, or the database's own memory",
       "sqlite3.h sqlite3_serialize: \"... obtained from sqlite3_malloc64() ... unless SQLITE_SERIALIZE_NOCOPY\"");
  // kept: the classifier's promise is conservative (a pointer stored in a
  // parse context, or passed through a function pointer, may be kept); the
  // header says what is copied
  L.pattern(Rule::ApiKept, false, "copied", "sqlite3*",
            "sqlite3.h: the text the API is given is copied (the names of functions, collations, modules, "
            "the SQL of a statement); the exceptions are the pointer types of sqlite3_bind_pointer and "
            "sqlite3_result_pointer and SQLITE_DBCONFIG_MAINDBNAME (variadic)").value = "*=no";
  fact(Rule::ApiKept, {"sqlite3_bind_pointer"}, "zPTtype=static", "a static string it keeps",
       "sqlite3.h sqlite3_bind_pointer: \"The T parameter should be a static string\"");
  fact(Rule::ApiKept, {"sqlite3_result_pointer"}, "zPType=static", "a static string it keeps",
       "sqlite3.h sqlite3_bind_pointer: \"The T parameter should be a static string\"");
  fact(Rule::ApiKept, {"sqlite3_db_config"}, "...=static",
       "SQLITE_DBCONFIG_MAINDBNAME keeps the schema name pointer",
       "sqlite3.h sqlite3_db_config: SQLITE_DBCONFIG_MAINDBNAME keeps the pointer until the connection closes");
  fact(Rule::ApiKept, {"sqlite3_blob_read", "sqlite3_blob_write"}, "z=no", "copied during the call",
       "sqlite3.h sqlite3_blob_read: reads N bytes ... into buffer Z");
  fact(Rule::ApiKept, {"sqlite3_snprintf", "sqlite3_vsnprintf"}, "zBuf=no; zFormat=no", "written during the call",
       "sqlite3.h sqlite3_snprintf: writes into the buffer given");
  fact(Rule::ApiKept, {"sqlite3_complete16"}, "zSql=no", "only read", "sqlite3.h sqlite3_complete16");
  fact(Rule::ApiKept,
       {"sqlite3changeset_apply_strm", "sqlite3changeset_apply_v2_strm", "sqlite3changeset_apply_v3_strm",
        "sqlite3changegroup_add_strm", "sqlite3changeset_invert_strm", "sqlite3rebaser_rebase_strm"},
       "*=no; xInput=no; pIn=no", "read during the call",
       "sqlite3.h \"Streaming Versions of API functions\": the input is read before the function returns");
  fact(Rule::ApiKept, {"sqlite3changeset_concat_strm"}, "*=no; xInputA=no; pInA=no; xInputB=no; pInB=no",
       "read during the call", "sqlite3.h \"Streaming Versions of API functions\"");
  fact(Rule::ApiKept, {"sqlite3_open16"}, "zFilename=no", "copied", "sqlite3.h sqlite3_open16");
  fact(Rule::ApiKept, {"sqlite3_prepare16", "sqlite3_prepare16_v2", "sqlite3_prepare16_v3"}, "zSql=no",
       "the statement keeps its own copy", "sqlite3.h sqlite3_sql: the SQL text the statement was prepared with");
  fact(Rule::ApiKept, {"sqlite3_result_error16"}, "z=no", "copied", "sqlite3.h sqlite3_result_error16: makes a copy");
  fact(Rule::ApiKept, {"sqlite3_create_function16"}, "zFunctionName=no", "copied", "sqlite3.h sqlite3_create_function16");
  fact(Rule::ApiKept, {"sqlite3_create_collation16"}, "zName=no", "copied", "sqlite3.h sqlite3_create_collation16");
  fact(Rule::ApiKept, {"sqlite3changegroup_add"}, "pData=no", "its changes are copied into the group",
       "sqlite3session.h sqlite3changegroup_add");
  fact(Rule::ApiKept, {"sqlite3changeset_concat"}, "pLeft=no; pRight=no", "read during the call",
       "sqlite3session.h sqlite3changeset_concat");
  fact(Rule::ApiKept, {"sqlite3changeset_invert"}, "pChangeset=no", "read during the call",
       "sqlite3session.h sqlite3changeset_invert");
  fact(Rule::ApiKept, {"sqlite3changeset_apply", "sqlite3changeset_apply_v2", "sqlite3changeset_apply_v3"},
       "pChangeset=no", "read during the call", "sqlite3session.h sqlite3changeset_apply");
  fact(Rule::ApiKept, {"sqlite3rebaser_configure"}, "pRebase=no", "copied into the rebaser",
       "sqlite3session.h sqlite3rebaser_configure");
  fact(Rule::ApiKept, {"sqlite3rebaser_rebase"}, "pIn=no", "read during the call", "sqlite3session.h sqlite3rebaser_rebase");
  fact(Rule::ApiKept, {"sqlite3changeset_start", "sqlite3changeset_start_v2"}, "pChangeset=handle",
       "the iterator reads it until it is finalized",
       "sqlite3session.h sqlite3changeset_start: the changeset must remain valid while the iterator is used");
  fact(Rule::ApiKept, {"sqlite3_deserialize"}, "zSchema=no; pData=flag:mFlags=1",
       "the database's memory: a copy that is the library's own, so it always frees it (SQLITE_DESERIALIZE_FREEONCLOSE)",
       "sqlite3.h sqlite3_deserialize: \"... the database uses the buffer P\"; \"... SQLite should take ownership of this "
       "memory and automatically free it when it has finished using it\"");
  // the default VFS keeps a file to this process, whose libraries share it (D31, D40)
  fact(Rule::ApiShared, {"sqlite3_open", "sqlite3_open16", "sqlite3_open_v2", "sqlite3_vfs_find"},
       "table=sqlite3_vfs method=xOpen find=sqlite3_vfs_find kept=unix-excl by=unix",
       "unix-excl keeps a WAL index in one library's memory; its files are opened by the unix VFS, which "
       "shares it, and the runtime keeps them from other processes",
       "sqlite3.c unixOpen: UNIXFILE_EXCL where the VFS's name is unix-excl; unixShmMap: heap memory where bProcessLock");
  // ---- Level 2 (D30): the function that plays each role of
  // cir-rust's pattern "an SQL database API in rusqlite's shape", and the
  // constants, SQL and names the pattern needs. The names of the error
  // kinds and flags are rusqlite's (the familiar API, D30).
  const char *rusqlite = "rusqlite 0.44 (src/inner_connection.rs, src/lib.rs, src/types/assign.rs, libsqlite3-sys "
                         "src/error.rs): the C function its method calls";
  fact(Rule::ApiLevel2, {"sqlite3_open_v2"},
       "open; OK=SQLITE_OK; NOMEM=SQLITE_NOMEM; MEMORY_DB=c\":memory:\"; "
       "open.SQLITE_OPEN_READ_ONLY=SQLITE_OPEN_READONLY; open.SQLITE_OPEN_READ_WRITE=SQLITE_OPEN_READWRITE; "
       "open.SQLITE_OPEN_CREATE=SQLITE_OPEN_CREATE; open.SQLITE_OPEN_URI=SQLITE_OPEN_URI; "
       "open.SQLITE_OPEN_MEMORY=SQLITE_OPEN_MEMORY; open.SQLITE_OPEN_NO_MUTEX=SQLITE_OPEN_NOMUTEX; "
       "open.SQLITE_OPEN_FULL_MUTEX=SQLITE_OPEN_FULLMUTEX; open.SQLITE_OPEN_SHARED_CACHE=SQLITE_OPEN_SHAREDCACHE; "
       "open.SQLITE_OPEN_PRIVATE_CACHE=SQLITE_OPEN_PRIVATECACHE; open.SQLITE_OPEN_NOFOLLOW=SQLITE_OPEN_NOFOLLOW; "
       "open.SQLITE_OPEN_EXRESCODE=SQLITE_OPEN_EXRESCODE; "
       "open_default=SQLITE_OPEN_READWRITE|SQLITE_OPEN_CREATE|SQLITE_OPEN_URI|SQLITE_OPEN_NOMUTEX; "
       "SHARED_CACHE=\"shared\"; SHARED_MEMORY_VFS=\"memdb\"",
       "opens a connection; the flags and their default; what a name says of a memory database that connections share",
       "rusqlite src/lib.rs OpenFlags, InnerConnection::open_with_flags; https://sqlite.org/inmemorydb.html");
  fact(Rule::ApiLevel2, {"sqlite3_close"}, "close", "closes it", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_extended_result_codes"}, "extended_result_codes", "extended codes on open", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_db_filename"}, "db_filename; MAIN_DB=c\"main\"; TEMP_DB=c\"temp\"",
       "the path; the schemas' names", "sqlite3.h sqlite3_db_filename; rusqlite MAIN_DB, TEMP_DB");
  fact(Rule::ApiLevel2, {"sqlite3_prepare_v3"},
       "prepare; TOOBIG=SQLITE_TOOBIG; prep.SQLITE_PREPARE_PERSISTENT=SQLITE_PREPARE_PERSISTENT; "
       "prep.SQLITE_PREPARE_NO_VTAB=SQLITE_PREPARE_NO_VTAB; prep.SQLITE_PREPARE_DONT_LOG=SQLITE_PREPARE_DONT_LOG; "
       "prep.SQLITE_PREPARE_FROM_DDL=SQLITE_PREPARE_FROM_DDL; "
       "BEGIN_DEFERRED=\"BEGIN DEFERRED\"; BEGIN_IMMEDIATE=\"BEGIN IMMEDIATE\"; BEGIN_EXCLUSIVE=\"BEGIN EXCLUSIVE\"; "
       "COMMIT=\"COMMIT\"; ROLLBACK=\"ROLLBACK\"; SAVEPOINT=\"SAVEPOINT \"; RELEASE=\"RELEASE \"; "
       "ROLLBACK_TO=\"ROLLBACK TO \"; "
       // (what a write does, for the wait of its commit: the first words of
       // statements that change rows; in a program, what no transaction can
       // hold, and where a constraint's code, what it leaves and the message of
       // a RAISE are)
       "EXPLAIN=\"EXPLAIN \"; CHANGES_ROWS=\"INSERT UPDATE DELETE REPLACE WITH\"; "
       "NOT_IN_TRANSACTION=\"AutoCommit Savepoint Vacuum JournalMode Checkpoint\"; OPCODE=\"opcode\"; "
       "HALTS=\"Halt HaltIfNull\"; HALT_CODE=\"p1\"; HALT_ACTION=\"p2\"; "
       "HALT_FROM=\"p3\"; STRING=\"String8\"; STRING_TO=\"p2\"; STRING_TEXT=\"p4\"; "
       "VIRTUAL_UPDATE=\"VUpdate\"; VIRTUAL_UPDATE_ACTION=\"p5\"",
       "prepares; transactions and savepoints are SQL (the guard of D10); what a write's program says of it",
       "rusqlite src/transaction.rs; https://sqlite.org/lang_transaction.html, lang_savepoint.html, opcode.html");
  fact(Rule::ApiLevel2, {"sqlite3_step"}, "step; ROW=SQLITE_ROW; DONE=SQLITE_DONE", "steps", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_reset"}, "reset", "resets", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_finalize"}, "finalize", "finalizes", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_clear_bindings"}, "clear_bindings", "clears bindings", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_errcode"},
       "errcode; MISUSE=SQLITE_MISUSE; RANGE=SQLITE_RANGE; code.InternalMalfunction=SQLITE_INTERNAL; "
       "code.PermissionDenied=SQLITE_PERM; code.OperationAborted=SQLITE_ABORT; code.DatabaseBusy=SQLITE_BUSY; "
       "code.DatabaseLocked=SQLITE_LOCKED; code.OutOfMemory=SQLITE_NOMEM; code.ReadOnly=SQLITE_READONLY; "
       "code.OperationInterrupted=SQLITE_INTERRUPT; code.SystemIoFailure=SQLITE_IOERR; "
       "code.DatabaseCorrupt=SQLITE_CORRUPT; code.NotFound=SQLITE_NOTFOUND; code.DiskFull=SQLITE_FULL; "
       "code.CannotOpen=SQLITE_CANTOPEN; code.FileLockingProtocolFailed=SQLITE_PROTOCOL; "
       "code.SchemaChanged=SQLITE_SCHEMA; code.TooBig=SQLITE_TOOBIG; code.ConstraintViolation=SQLITE_CONSTRAINT; "
       "code.TypeMismatch=SQLITE_MISMATCH; code.ApiMisuse=SQLITE_MISUSE; code.NoLargeFileSupport=SQLITE_NOLFS; "
       "code.AuthorizationForStatementDenied=SQLITE_AUTH; code.ParameterOutOfRange=SQLITE_RANGE; "
       "code.NotADatabase=SQLITE_NOTADB",
       "the last error's code; the kinds of codes", "libsqlite3-sys src/error.rs ErrorCode, Error::new");
  fact(Rule::ApiLevel2, {"sqlite3_errmsg"}, "errmsg", "the last error's message", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_errstr"}, "errstr", "a code's description", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_error_offset"}, "error_offset", "where in the SQL", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_changes64"}, "changes", "rows changed", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_total_changes64"}, "total_changes", "rows changed in all", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_last_insert_rowid"}, "last_insert_rowid", "the last rowid", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_get_autocommit"}, "get_autocommit", "no transaction open", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_db_cacheflush"}, "db_cacheflush", "flushes the cache", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_db_readonly"}, "db_readonly", "read-only", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_db_name"}, "db_name", "a schema's name", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_is_interrupted"}, "is_interrupted", "being interrupted", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_interrupt"}, "interrupt; INTERRUPT=SQLITE_INTERRUPT", "interrupts; its result", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_busy_timeout"},
       "busy_timeout; BUSY_TIMEOUT_PRAGMA=\"busy_timeout\"; BUSY_TIMEOUT_GET=\"PRAGMA busy_timeout\"",
       "waits for locks; the pragma that reads and sets the same timeout",
       "rusqlite 0.44 (src/busy.rs); https://sqlite.org/pragma.html#pragma_busy_timeout");
  fact(Rule::ApiLevel2, {"sqlite3_next_stmt"}, "next_stmt", "the connection's statements", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_data_count"}, "data_count", "a statement at a row", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_stmt_busy"}, "stmt_busy", "a statement being stepped", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_stmt_readonly"}, "stmt_readonly", "read-only", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_stmt_isexplain"}, "stmt_isexplain", "an EXPLAIN", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_sql"}, "sql", "its SQL", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_expanded_sql"}, "expanded_sql", "its SQL with values", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_count"}, "column_count", "columns", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_name"}, "column_name", "a column's name", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_decltype"}, "column_decltype", "a column's declared type", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_type"},
       "column_type; INTEGER=SQLITE_INTEGER; FLOAT=SQLITE_FLOAT; TEXT=SQLITE_TEXT; BLOB=SQLITE_BLOB",
       "a value's type, and the types", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_int64"}, "column_int64", "an integer", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_double"}, "column_double", "a real", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_bytes"}, "column_bytes", "a text's or blob's length", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_text"}, "column_text", "text", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_column_blob"}, "column_blob", "a blob (and text's bytes)", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_parameter_count"}, "bind_parameter_count", "parameters", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_parameter_index"}, "bind_parameter_index", "a parameter by name", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_parameter_name"}, "bind_parameter_name", "a parameter's name", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_null"}, "bind_null", "binds NULL", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_int64"}, "bind_int64", "binds an integer", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_double"}, "bind_double", "binds a real", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_text"}, "bind_text", "binds text", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_blob"}, "bind_blob", "binds a blob", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_bind_zeroblob64"}, "bind_zeroblob64", "binds zeros", rusqlite);
  fact(Rule::ApiLevel2, {"sqlite3_libversion_number"},
       "libversion_number; VERSION=SQLITE_VERSION; VERSION_NUMBER=SQLITE_VERSION_NUMBER", "the version", rusqlite);
  // callbacks: rusqlite's functions, collation, hooks, trace, busy
  const char *rusqliteCb = "rusqlite 0.44 (src/functions.rs, src/types/assign.rs, src/collation.rs, src/hooks/mod.rs, "
                           "src/trace.rs, src/busy.rs, src/wal.rs): the C function its method calls";
  fact(Rule::ApiLevel2, {"sqlite3_create_function_v2"},
       "create_function; CONSTRAINT_FUNCTION=SQLITE_CONSTRAINT_FUNCTION; "
       "CONSTRAINT_FOREIGNKEY=SQLITE_CONSTRAINT_FOREIGNKEY; "
       "fn.SQLITE_UTF8=SQLITE_UTF8; fn.SQLITE_UTF16LE=SQLITE_UTF16LE; fn.SQLITE_UTF16BE=SQLITE_UTF16BE; "
       "fn.SQLITE_UTF16=SQLITE_UTF16; fn.SQLITE_DETERMINISTIC=SQLITE_DETERMINISTIC; "
       "fn.SQLITE_DIRECTONLY=SQLITE_DIRECTONLY; fn.SQLITE_SUBTYPE=SQLITE_SUBTYPE; fn.SQLITE_INNOCUOUS=SQLITE_INNOCUOUS; "
       "fn.SQLITE_RESULT_SUBTYPE=SQLITE_RESULT_SUBTYPE; fn.SQLITE_SELFORDER1=SQLITE_SELFORDER1; fn_default=SQLITE_UTF8",
       "adds a scalar or aggregate function; its flags (rusqlite's FunctionFlags) and their default; a function's "
       "error code",
       rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_create_window_function"}, "create_window_function", "adds a window function",
       rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_type"}, "value_type", "an argument's type", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_int64"}, "value_int64", "an argument as an integer", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_double"}, "value_double", "an argument as a real", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_text"}, "value_text", "text (UTF-8)", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_blob"}, "value_blob", "an argument's bytes (text's too)", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_subtype"}, "value_subtype", "an argument's subtype", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_value_pointer"}, "value_pointer", "an `array` parameter's values (rusqlite's vtab::array)", "rusqlite 0.44 (src/vtab/array.rs, src/types/raw_value.rs)");
  fact(Rule::ApiLevel2, {"sqlite3_bind_pointer"}, "bind_pointer", "binds an `array` parameter's values", "rusqlite 0.44 (src/types/assign.rs: assign_ptr)");
  fact(Rule::ApiLevel2, {"sqlite3_result_pointer"}, "result_pointer", "returns an `array` value", "rusqlite 0.44 (src/types/assign.rs: assign_ptr)");
  fact(Rule::ApiLevel2, {"sqlite3_unlock_notify"},
       "unlock_notify; notify.LOCKED_SHAREDCACHE=SQLITE_LOCKED_SHAREDCACHE",
       "waits for a shared cache's lock (rusqlite's unlock_notify feature)", "rusqlite 0.44 (src/unlock_notify.rs)");
  fact(Rule::ApiLevel2, {"sqlite3_value_numeric_type"}, "value_numeric_type",
       "an argument's type after numeric affinity (rusqlite's RawValue::numeric_type)", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_null"}, "result_null", "returns NULL", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_int64"}, "result_int64", "returns an integer", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_double"}, "result_double", "returns a real", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_text"}, "result_text", "returns text", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_blob"}, "result_blob", "returns a blob", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_zeroblob64"}, "result_zeroblob64", "returns zeros", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_error"}, "result_error; ERROR=SQLITE_ERROR", "returns an error",
       rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_error_code"}, "result_error_code", "returns an error code", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_subtype"}, "result_subtype", "the result's subtype", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_result_value"}, "result_value", "returns an argument", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_context_db_handle"}, "context_db_handle", "the connection of a call", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_aggregate_context"}, "aggregate_context", "an aggregate's memory", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_get_auxdata"}, "get_auxdata", "an argument's auxiliary data", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_set_auxdata"}, "set_auxdata", "sets it", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_create_collation_v2"}, "create_collation; UTF8=SQLITE_UTF8", "adds a collation",
       rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_collation_needed"}, "collation_needed", "asks for a missing collation", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_busy_handler"}, "busy_handler; BUSY=SQLITE_BUSY",
       "called while locked: it records that the library would wait, and the connection waits itself with its "
       "instance free (oxlift D46)", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_commit_hook"}, "commit_hook", "called before a commit", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_rollback_hook"}, "rollback_hook", "called at a rollback", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_update_hook"},
       "update_hook; action.SQLITE_DELETE=SQLITE_DELETE; action.SQLITE_INSERT=SQLITE_INSERT; "
       "action.SQLITE_UPDATE=SQLITE_UPDATE",
       "called for each row changed; rusqlite's Action", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_progress_handler"}, "progress_handler", "called every N steps", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_preupdate_hook"}, "preupdate_hook", "called before each row changes", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_preupdate_old"}, "preupdate_old", "a column's old value", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_preupdate_new"}, "preupdate_new", "a column's new value", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_preupdate_count"}, "preupdate_count", "the row's columns", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_preupdate_depth"}, "preupdate_depth", "the trigger depth", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_set_authorizer"},
       "set_authorizer; auth.DENY=SQLITE_DENY; auth.IGNORE=SQLITE_IGNORE; "
       "auth.CreateIndex=SQLITE_CREATE_INDEX; auth.CreateTable=SQLITE_CREATE_TABLE; "
       "auth.CreateTempIndex=SQLITE_CREATE_TEMP_INDEX; auth.CreateTempTable=SQLITE_CREATE_TEMP_TABLE; "
       "auth.CreateTempTrigger=SQLITE_CREATE_TEMP_TRIGGER; auth.CreateTempView=SQLITE_CREATE_TEMP_VIEW; "
       "auth.CreateTrigger=SQLITE_CREATE_TRIGGER; auth.CreateView=SQLITE_CREATE_VIEW; auth.Delete=SQLITE_DELETE; "
       "auth.DropIndex=SQLITE_DROP_INDEX; auth.DropTable=SQLITE_DROP_TABLE; auth.DropTempIndex=SQLITE_DROP_TEMP_INDEX; "
       "auth.DropTempTable=SQLITE_DROP_TEMP_TABLE; auth.DropTempTrigger=SQLITE_DROP_TEMP_TRIGGER; "
       "auth.DropTempView=SQLITE_DROP_TEMP_VIEW; auth.DropTrigger=SQLITE_DROP_TRIGGER; auth.DropView=SQLITE_DROP_VIEW; "
       "auth.Insert=SQLITE_INSERT; auth.Pragma=SQLITE_PRAGMA; auth.Read=SQLITE_READ; auth.Select=SQLITE_SELECT; "
       "auth.Transaction=SQLITE_TRANSACTION; auth.Update=SQLITE_UPDATE; auth.Attach=SQLITE_ATTACH; "
       "auth.Detach=SQLITE_DETACH; auth.AlterTable=SQLITE_ALTER_TABLE; auth.Reindex=SQLITE_REINDEX; "
       "auth.Analyze=SQLITE_ANALYZE; auth.CreateVtable=SQLITE_CREATE_VTABLE; auth.DropVtable=SQLITE_DROP_VTABLE; "
       "auth.Function=SQLITE_FUNCTION; auth.Savepoint=SQLITE_SAVEPOINT; auth.Recursive=SQLITE_RECURSIVE",
       "asks about each access; its answers and the action codes (rusqlite's AuthAction)", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_wal_hook"}, "wal_hook", "called after a commit to the log", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_wal_checkpoint_v2"},
       "wal_checkpoint_v2; ckpt.PASSIVE=SQLITE_CHECKPOINT_PASSIVE; ckpt.FULL=SQLITE_CHECKPOINT_FULL; "
       "ckpt.RESTART=SQLITE_CHECKPOINT_RESTART; ckpt.TRUNCATE=SQLITE_CHECKPOINT_TRUNCATE; ckpt.NOOP=SQLITE_CHECKPOINT_NOOP; "
       "CHECKPOINT_PRAGMA=\"wal_checkpoint\"",
       "checkpoints; rusqlite's CheckpointMode; the pragma, whose row says that it was busy", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_trace_v2"},
       "trace_v2; trace.SQLITE_TRACE_STMT=SQLITE_TRACE_STMT; trace.SQLITE_TRACE_PROFILE=SQLITE_TRACE_PROFILE; "
       "trace.SQLITE_TRACE_ROW=SQLITE_TRACE_ROW; trace.SQLITE_TRACE_CLOSE=SQLITE_TRACE_CLOSE",
       "traces; rusqlite's TraceEventCodes", rusqliteCb);
  // variadic: rusqlite's config and limits
  fact(Rule::ApiLevel2, {"sqlite3_db_config"},
       "db_config"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_FKEY=SQLITE_DBCONFIG_ENABLE_FKEY"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_TRIGGER=SQLITE_DBCONFIG_ENABLE_TRIGGER"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_FTS3_TOKENIZER=SQLITE_DBCONFIG_ENABLE_FTS3_TOKENIZER"
       "; dbconfig.SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE=SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_QPSG=SQLITE_DBCONFIG_ENABLE_QPSG"
       "; dbconfig.SQLITE_DBCONFIG_TRIGGER_EQP=SQLITE_DBCONFIG_TRIGGER_EQP"
       "; dbconfig.SQLITE_DBCONFIG_RESET_DATABASE=SQLITE_DBCONFIG_RESET_DATABASE"
       "; dbconfig.SQLITE_DBCONFIG_DEFENSIVE=SQLITE_DBCONFIG_DEFENSIVE"
       "; dbconfig.SQLITE_DBCONFIG_WRITABLE_SCHEMA=SQLITE_DBCONFIG_WRITABLE_SCHEMA"
       "; dbconfig.SQLITE_DBCONFIG_LEGACY_ALTER_TABLE=SQLITE_DBCONFIG_LEGACY_ALTER_TABLE"
       "; dbconfig.SQLITE_DBCONFIG_DQS_DML=SQLITE_DBCONFIG_DQS_DML"
       "; dbconfig.SQLITE_DBCONFIG_DQS_DDL=SQLITE_DBCONFIG_DQS_DDL"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_VIEW=SQLITE_DBCONFIG_ENABLE_VIEW"
       "; dbconfig.SQLITE_DBCONFIG_LEGACY_FILE_FORMAT=SQLITE_DBCONFIG_LEGACY_FILE_FORMAT"
       "; dbconfig.SQLITE_DBCONFIG_TRUSTED_SCHEMA=SQLITE_DBCONFIG_TRUSTED_SCHEMA"
       "; dbconfig.SQLITE_DBCONFIG_STMT_SCANSTATUS=SQLITE_DBCONFIG_STMT_SCANSTATUS"
       "; dbconfig.SQLITE_DBCONFIG_REVERSE_SCANORDER=SQLITE_DBCONFIG_REVERSE_SCANORDER"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_ATTACH_CREATE=SQLITE_DBCONFIG_ENABLE_ATTACH_CREATE"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_ATTACH_WRITE=SQLITE_DBCONFIG_ENABLE_ATTACH_WRITE"
       "; dbconfig.SQLITE_DBCONFIG_ENABLE_COMMENTS=SQLITE_DBCONFIG_ENABLE_COMMENTS"
       "; dbconfig.SQLITE_DBCONFIG_VDBE_TRACE=SQLITE_DBCONFIG_VDBE_TRACE",
       "a connection's on/off options (rusqlite's DbConfig: int on/off, int *result)",
       "rusqlite 0.44 src/config.rs: Connection::db_config, set_db_config");
  fact(Rule::ApiLevel2, {"sqlite3_limit"},
       "limit"
       "; limit.SQLITE_LIMIT_LENGTH=SQLITE_LIMIT_LENGTH"
       "; limit.SQLITE_LIMIT_SQL_LENGTH=SQLITE_LIMIT_SQL_LENGTH"
       "; limit.SQLITE_LIMIT_COLUMN=SQLITE_LIMIT_COLUMN"
       "; limit.SQLITE_LIMIT_EXPR_DEPTH=SQLITE_LIMIT_EXPR_DEPTH"
       "; limit.SQLITE_LIMIT_COMPOUND_SELECT=SQLITE_LIMIT_COMPOUND_SELECT"
       "; limit.SQLITE_LIMIT_VDBE_OP=SQLITE_LIMIT_VDBE_OP"
       "; limit.SQLITE_LIMIT_FUNCTION_ARG=SQLITE_LIMIT_FUNCTION_ARG"
       "; limit.SQLITE_LIMIT_ATTACHED=SQLITE_LIMIT_ATTACHED"
       "; limit.SQLITE_LIMIT_LIKE_PATTERN_LENGTH=SQLITE_LIMIT_LIKE_PATTERN_LENGTH"
       "; limit.SQLITE_LIMIT_VARIABLE_NUMBER=SQLITE_LIMIT_VARIABLE_NUMBER"
       "; limit.SQLITE_LIMIT_TRIGGER_DEPTH=SQLITE_LIMIT_TRIGGER_DEPTH"
       "; limit.SQLITE_LIMIT_WORKER_THREADS=SQLITE_LIMIT_WORKER_THREADS"
       "; limit.SQLITE_LIMIT_PARSER_DEPTH=SQLITE_LIMIT_PARSER_DEPTH"
       "; limit.SQLITE_LIMIT_SCHEMA=SQLITE_LIMIT_SCHEMA"
       "; limit.SQLITE_LIMIT_TRIGGER_STEPS=SQLITE_LIMIT_TRIGGER_STEPS"
       "; limit.SQLITE_LIMIT_CTES=SQLITE_LIMIT_CTES",
       "a connection's limits (rusqlite's Limit)", "rusqlite 0.44 src/limits.rs: Connection::limit, set_limit");
  // control: rusqlite's file_control and its ops
  fact(Rule::ApiLevel2, {"sqlite3_file_control"},
       "file_control; fcntl.SizeHint=SQLITE_FCNTL_SIZE_HINT; fcntl.SizeLimit=SQLITE_FCNTL_SIZE_LIMIT; "
       "fcntl.ChunkSize=SQLITE_FCNTL_CHUNK_SIZE; fcntl.PersistWal=SQLITE_FCNTL_PERSIST_WAL; "
       "fcntl.PowerSafeOverwrite=SQLITE_FCNTL_POWERSAFE_OVERWRITE; fcntl.MMapSize=SQLITE_FCNTL_MMAP_SIZE; "
       "fcntl.HasMoved=SQLITE_FCNTL_HAS_MOVED; fcntl.LockTimeout=SQLITE_FCNTL_LOCK_TIMEOUT; "
       "fcntl.BlockOnConnect=SQLITE_FCNTL_BLOCK_ON_CONNECT; fcntl.DataVersion=SQLITE_FCNTL_DATA_VERSION; "
       "fcntl.ReserveBytes=SQLITE_FCNTL_RESERVE_BYTES; fcntl.LockState=SQLITE_FCNTL_LOCKSTATE",
       "a file's control; rusqlite's FileControl; the lock that a connection holds",
       "rusqlite 0.44 (src/lib.rs): Connection::file_control; https://sqlite.org/c3ref/c_fcntl_begin_atomic_write.html");
  // virtual tables: rusqlite's vtab over Level 1's sqlite3_module
  const char *rusqliteVtab = "rusqlite 0.44 (src/vtab/mod.rs): the C function its module's code calls";
  fact(Rule::ApiLevel2, {"sqlite3_create_module_v2"}, "create_module; CONSTRAINT=SQLITE_CONSTRAINT",
       "registers a module; a plan not usable", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_declare_vtab"},
       "declare_vtab; idx.SQLITE_INDEX_SCAN_UNIQUE=SQLITE_INDEX_SCAN_UNIQUE; idx.SQLITE_INDEX_SCAN_HEX=SQLITE_INDEX_SCAN_HEX",
       "a table's declaration; the plan's flags (sqlite3_index_info.idxFlags, rusqlite's vtab::IndexFlags)", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_config"},
       "vtab_config; vtabconfig.ConstraintSupport=SQLITE_VTAB_CONSTRAINT_SUPPORT; vtabconfig.Innocuous=SQLITE_VTAB_INNOCUOUS; "
       "vtabconfig.DirectOnly=SQLITE_VTAB_DIRECTONLY; vtabconfig.UsesAllSchemas=SQLITE_VTAB_USES_ALL_SCHEMAS",
       "a table's options; rusqlite's VTabConfig", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_nochange"},
       "vtab_nochange; indexop.EQ=SQLITE_INDEX_CONSTRAINT_EQ; indexop.GT=SQLITE_INDEX_CONSTRAINT_GT; "
       "indexop.LE=SQLITE_INDEX_CONSTRAINT_LE; indexop.LT=SQLITE_INDEX_CONSTRAINT_LT; "
       "indexop.GE=SQLITE_INDEX_CONSTRAINT_GE; indexop.MATCH=SQLITE_INDEX_CONSTRAINT_MATCH; "
       "indexop.LIKE=SQLITE_INDEX_CONSTRAINT_LIKE; indexop.GLOB=SQLITE_INDEX_CONSTRAINT_GLOB; "
       "indexop.REGEXP=SQLITE_INDEX_CONSTRAINT_REGEXP; indexop.NE=SQLITE_INDEX_CONSTRAINT_NE; "
       "indexop.ISNOT=SQLITE_INDEX_CONSTRAINT_ISNOT; indexop.ISNOTNULL=SQLITE_INDEX_CONSTRAINT_ISNOTNULL; "
       "indexop.ISNULL=SQLITE_INDEX_CONSTRAINT_ISNULL; indexop.IS=SQLITE_INDEX_CONSTRAINT_IS; "
       "indexop.LIMIT=SQLITE_INDEX_CONSTRAINT_LIMIT; indexop.OFFSET=SQLITE_INDEX_CONSTRAINT_OFFSET",
       "a column read for an UPDATE; rusqlite's IndexConstraintOp", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_malloc64"}, "malloc64", "the library's memory (a table's message)", rusqliteVtab);
  // the plan's questions, IN constraints, writable tables
  fact(Rule::ApiLevel2, {"sqlite3_vtab_collation"}, "vtab_collation", "a constraint's collation (IndexInfo::collation)", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_distinct"}, "vtab_distinct", "whether the query is DISTINCT (IndexInfo::distinct)", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_rhs_value"}, "vtab_rhs_value; rhs.NOTFOUND=SQLITE_NOTFOUND",
       "a constraint's right side (IndexInfo::rhs_value); none known", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_in"}, "vtab_in", "an IN constraint taken whole (IndexInfo::set_in_constraint)", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_in_first"}, "vtab_in_first", "an IN constraint's first value (vtab::InValues)", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_in_next"}, "vtab_in_next", "its next value", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_vtab_on_conflict"},
       "vtab_on_conflict; conflict.ROLLBACK=SQLITE_ROLLBACK; conflict.IGNORE=SQLITE_IGNORE; conflict.FAIL=SQLITE_FAIL; "
       "conflict.ABORT=SQLITE_ABORT; conflict.REPLACE=SQLITE_REPLACE",
       "a change's conflict resolution (Inserts::on_conflict); rusqlite's ConflictMode", rusqliteVtab);
  fact(Rule::ApiLevel2, {"sqlite3_value_nochange"}, "value_nochange", "a column an UPDATE leaves (Updates::no_change)", rusqliteVtab);
  // objects: rusqlite's blob, serialize, backup, session
  const char *rusqliteObj = "rusqlite 0.44 (src/blob/mod.rs, src/serialize.rs, src/backup.rs, src/session.rs): the C "
                            "function its method calls";
  fact(Rule::ApiLevel2, {"sqlite3_blob_open"}, "blob_open", "opens a blob", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_blob_reopen"}, "blob_reopen", "moves to another row", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_blob_bytes"}, "blob_bytes", "its size", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_blob_read"}, "blob_read", "reads", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_blob_write"}, "blob_write", "writes", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_blob_close"}, "blob_close", "closes it", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_serialize"}, "serialize; ser.NOCOPY=SQLITE_SERIALIZE_NOCOPY",
       "a database's bytes; the library's own memory (serialize::Data::Shared)", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_set_errmsg"}, "set_errmsg", "sets the connection's error (Connection::set_errmsg)",
       "rusqlite 0.44 (src/lib.rs, src/error.rs): the C function its method calls");
  fact(Rule::ApiLevel2, {"sqlite3_free"}, "free", "frees the allocator's block", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_backup_init"},
       "backup_init; backup.BUSY=SQLITE_BUSY; backup.LOCKED=SQLITE_LOCKED; DATA_VERSION_PRAGMA=\"data_version\"; "
       "LOCK_EXCLUSIVE=\"PRAGMA locking_mode=EXCLUSIVE\"",
       "starts a backup; its results; what tells that its source has changed, and the source's size; how a copy with a "
       "write-ahead log is read without shared memory", "rusqlite 0.44 (src/backup.rs); "
       "https://sqlite.org/pragma.html#pragma_data_version; https://sqlite.org/wal.html#use_of_wal_without_shared_memory");
  fact(Rule::ApiLevel2, {"sqlite3_vfs_find"},
       "vfs_find; vfs.NOTFOUND=SQLITE_NOTFOUND; vfs.CANTOPEN=SQLITE_CANTOPEN; vfs.READ_ERROR=SQLITE_IOERR_READ; "
       "vfs.SHORT_READ=SQLITE_IOERR_SHORT_READ",
       "whether the file system of a backup's pieces is there; the results of its methods", "https://sqlite.org/c3ref/io_methods.html");
  fact(Rule::ApiLevel2, {"sqlite3_vfs_register"},
       "vfs_register; ANY_SCHEMA_PRAGMA=\"PRAGMA writable_schema=ON\"; PAGE_SIZE_PRAGMA=\"PRAGMA page_size\"",
       "the pages between a backup's two connections, as a file; how a database whose schema is damaged is read; the "
       "page size of a database without pages",
       "https://sqlite.org/c3ref/vfs_find.html; https://sqlite.org/pragma.html#pragma_writable_schema; "
       "https://sqlite.org/pragma.html#pragma_page_size");
  fact(Rule::ApiLevel2, {"sqlite3_backup_step"}, "backup_step", "copies pages", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_backup_finish"}, "backup_finish", "ends it", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_backup_remaining"}, "backup_remaining", "pages left", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_backup_pagecount"}, "backup_pagecount", "pages in all", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_create"}, "session_create", "a session", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_delete"}, "session_delete", "ends it", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_attach"}, "session_attach", "records a table", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_changeset"}, "session_changeset", "its changeset", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_patchset"}, "session_patchset", "its patchset", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_diff"}, "session_diff", "a table's differences", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_isempty"}, "session_isempty", "nothing recorded", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_enable"}, "session_enable", "recording", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_indirect"}, "session_indirect", "indirect changes", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3session_table_filter"}, "session_table_filter", "the tables recorded", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_invert"}, "changeset_invert", "the changes undone", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_concat"}, "changeset_concat", "two changesets", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_start"}, "changeset_start", "iterates", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_next"}, "changeset_next", "the next change", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_op"}, "changeset_op", "a change's operation", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_old"}, "changeset_old", "an old value", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_new"}, "changeset_new", "a new value", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_conflict"}, "changeset_conflict", "a conflicting value", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_fk_conflicts"}, "changeset_fk_conflicts", "foreign key violations", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_pk"}, "changeset_pk", "the primary key", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_finalize"}, "changeset_finalize", "ends iterating", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changegroup_new"}, "changegroup_new", "a group", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changegroup_add"}, "changegroup_add", "adds a changeset", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changegroup_output"}, "changegroup_output", "the group's changes", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changegroup_delete"}, "changegroup_delete", "ends it", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3_deserialize"},
       "deserialize; deser.FREEONCLOSE=SQLITE_DESERIALIZE_FREEONCLOSE; deser.RESIZEABLE=SQLITE_DESERIALIZE_RESIZEABLE; "
       "deser.READONLY=SQLITE_DESERIALIZE_READONLY; deser.IOERR=SQLITE_IOERR",
       "replaces a database with bytes; the flags", rusqliteObj);
  fact(Rule::ApiLevel2, {"sqlite3changeset_apply"},
       "changeset_apply; cs.SQLITE_CHANGESET_DATA=SQLITE_CHANGESET_DATA; cs.SQLITE_CHANGESET_NOTFOUND=SQLITE_CHANGESET_NOTFOUND; "
       "cs.SQLITE_CHANGESET_CONFLICT=SQLITE_CHANGESET_CONFLICT; cs.SQLITE_CHANGESET_CONSTRAINT=SQLITE_CHANGESET_CONSTRAINT; "
       "cs.SQLITE_CHANGESET_FOREIGN_KEY=SQLITE_CHANGESET_FOREIGN_KEY; cs.SQLITE_CHANGESET_OMIT=SQLITE_CHANGESET_OMIT; "
       "cs.SQLITE_CHANGESET_REPLACE=SQLITE_CHANGESET_REPLACE; cs.SQLITE_CHANGESET_ABORT=SQLITE_CHANGESET_ABORT; "
       "cs.IOERR_READ=SQLITE_IOERR_READ; cs.IOERR_WRITE=SQLITE_IOERR_WRITE",
       "applies a changeset; rusqlite's ConflictType, ConflictAction", rusqliteObj);
  // the core, completed
  fact(Rule::ApiLevel2, {"sqlite3_keyword_check"}, "keyword_check", "a keyword (pragmas' SQL)", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_txn_state"}, "txn_state; TXN_READ=SQLITE_TXN_READ; TXN_WRITE=SQLITE_TXN_WRITE", "a schema's transaction state", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_db_release_memory"}, "db_release_memory", "frees memory", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_column_database_name"}, "column_database_name", "a column's database", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_column_table_name"}, "column_table_name", "a column's table", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_column_origin_name"}, "column_origin_name", "a column's origin", rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_table_column_metadata"}, "table_column_metadata", "a column's declaration",
       rusqliteCb);
  fact(Rule::ApiLevel2, {"sqlite3_stmt_status"},
       "stmt_status; stmtstatus.FullscanStep=SQLITE_STMTSTATUS_FULLSCAN_STEP; stmtstatus.Sort=SQLITE_STMTSTATUS_SORT; "
       "stmtstatus.AutoIndex=SQLITE_STMTSTATUS_AUTOINDEX; stmtstatus.VmStep=SQLITE_STMTSTATUS_VM_STEP; "
       "stmtstatus.RePrepare=SQLITE_STMTSTATUS_REPREPARE; stmtstatus.Run=SQLITE_STMTSTATUS_RUN; "
       "stmtstatus.FilterMiss=SQLITE_STMTSTATUS_FILTER_MISS; stmtstatus.FilterHit=SQLITE_STMTSTATUS_FILTER_HIT; "
       "stmtstatus.MemUsed=SQLITE_STMTSTATUS_MEMUSED",
       "a statement's counters; rusqlite's StatementStatus", rusqliteCb);

  fact(Rule::ApiKind, {"sqlite3_free", "sqlite3_msize"}, "p=alloc", "the allocator's block",
       "sqlite3.h sqlite3_free: a pointer obtained from sqlite3_malloc()");
  fact(Rule::ApiKind, {"sqlite3_realloc", "sqlite3_realloc64"}, "pOld=alloc; return=alloc", "the allocator's block",
       "sqlite3.h sqlite3_realloc: a pointer obtained from sqlite3_malloc()");
  fact(Rule::ApiKind, {"sqlite3_malloc", "sqlite3_malloc64"}, "return=alloc", "the allocator's block",
       "sqlite3.h sqlite3_malloc: returns a block of memory");
  fact(Rule::ApiKind, {"sqlite3_blob_read"}, "z=bytes", "a buffer it fills",
       "sqlite3.h sqlite3_blob_read: \"reads N bytes of data ... into buffer Z\"");
  fact(Rule::ApiKind, {"sqlite3_randomness"}, "pBuf=bytes", "a buffer it fills",
       "sqlite3.h sqlite3_randomness: \"into the buffer P\"");
  fact(Rule::ApiKind, {"sqlite3_file_control"}, "pArg=bytes", "the op's argument (its size depends on op)",
       "sqlite3.h sqlite3_file_control: \"the 4th parameter ... interpreted by the VFS\"");
  fact(Rule::ApiKind,
       {"sqlite3_commit_hook", "sqlite3_rollback_hook", "sqlite3_update_hook", "sqlite3_wal_hook", "sqlite3_trace",
        "sqlite3_profile"},
       "pArg=userdata; cb*void=userdata; return=userdata", "the previous hook's user data",
       "sqlite3.h sqlite3_commit_hook: \"returns the P argument from the previous call\"");
  fact(Rule::ApiKind, {"sqlite3_user_data", "sqlite3_get_auxdata", "sqlite3_get_clientdata", "sqlite3_value_pointer"},
       "return=userdata", "the application's data", "sqlite3.h sqlite3_user_data: \"returns a copy of the pointer\"");
  fact(Rule::ApiKind, {"sqlite3_aggregate_context"}, "return=bytes", "the context's bytes",
       "sqlite3.h sqlite3_aggregate_context: \"allocates N bytes\"");
  fact(Rule::ApiKind,
       {"sqlite3_filename_database", "sqlite3_filename_journal", "sqlite3_filename_wal", "sqlite3_uri_boolean",
        "sqlite3_uri_int64", "sqlite3_uri_key", "sqlite3_uri_parameter"},
       "zFilename=filename", "a database filename (sqlite3_filename)",
       "sqlite3.h: these take a filename SQLite gave (sqlite3_filename), not any string");
  fact(Rule::ApiKind, {"sqlite3_database_file_object"}, "zName=filename",
       "a filename the library gave a VFS's xOpen: the file object is found before it",
       "sqlite3.h sqlite3_database_file_object: \"If X is the name of a rollback or WAL-mode journal file that is "
       "passed into the xOpen method of [sqlite3_vfs] ...\"");
  fact(Rule::ApiKind, {"sqlite3_free_filename"}, "p=filename", "a filename sqlite3_create_filename made",
       "sqlite3.h sqlite3_free_filename");
  fact(Rule::ApiKind, {"sqlite3_db_filename"}, "return=filename", "a filename", "sqlite3.h: returns sqlite3_filename");
  fact(Rule::ApiKind, {"sqlite3_create_filename"}, "azParam=strings; return=filename", "key/value strings; a filename",
       "sqlite3.h sqlite3_create_filename: returns sqlite3_filename");
  fact(Rule::ApiKind, {"sqlite3_drop_modules"}, "azNames=strings", "an array of names",
       "sqlite3.h sqlite3_drop_modules");
  // Level 1 complete: an op's argument is the caller's bytes (its
  // layout the op's); get_table's result is (rows + 1) x columns strings;
  // R-Tree's coordinates
  fact(Rule::ApiLength, {"sqlite3_file_control"}, "*=nul; pArg=slice", "the op's argument: as long as it is",
       "sqlite3.h sqlite3_file_control: \"the 4th parameter ... interpreted by the VFS\" (a type per op)");
  fact(Rule::ApiLength, {"sqlite3session_config", "sqlite3session_object_config", "sqlite3changegroup_config"},
       "*=nul; pArg=slice", "the option's argument: as long as it is", "sqlite3session.h sqlite3session_config");
  fact(Rule::ApiLength, {"sqlite3_carray_bind", "sqlite3_carray_bind_v2"}, "*=nul; aData=slice",
       "the array: nData elements of the type mFlags gives, as bytes", "sqlite3.h sqlite3_carray_bind");
  fact(Rule::ApiKept, {"sqlite3_carray_bind_v2"}, "*=no; aData=destructor", "used until the destructor is called",
       "sqlite3.h sqlite3_carray_bind_v2: \"SQLite will invoke the function X with argument D when it is finished using "
       "the data in P\"");
  fact(Rule::ApiKept, {"sqlite3_carray_bind"}, "*=no; aData=no", "copied: its destructor is SQLITE_TRANSIENT",
       "sqlite3.h sqlite3_carray_bind: \"If xDel is SQLITE_TRANSIENT, carray makes a copy\"");
  fact(Rule::ApiKind, {"sqlite3_get_table"}, "*void=userdata; pazResult=strings_out", "the result table: strings",
       "sqlite3.h sqlite3_get_table: \"... an array of pointers to strings\"");
  fact(Rule::ApiLength, {"sqlite3_get_table"}, "*=nul; pazResult=out:(pnRow+1)*pnColumn",
       "the header row and each row: columns strings each",
       "sqlite3.h sqlite3_get_table: \"(N+1)*M elements where N is the number of rows ... M the number of columns\"");
  fact(Rule::ApiKind, {"sqlite3_rtree_geometry_callback"},
       "*void=userdata; cb*void=userdata; xGeom.2=array_in; xGeom.3=out", "the coordinates; the result",
       "sqlite3rtree.h: xGeom(sqlite3_rtree_geometry*, int nCoord, sqlite3_rtree_dbl *aCoord, int *pRes)");
  fact(Rule::ApiLength, {"sqlite3_rtree_geometry_callback"}, "*=nul; cb*=nul; xGeom.2=param:1", "nCoord coordinates",
       "sqlite3rtree.h: xGeom's aCoord has nCoord elements");
  fact(Rule::ApiKind, {"sqlite3_trace_v2"}, "*void=userdata; cb*void=userdata; xTrace.2=op; xTrace.3=op",
       "P and X: their types depend on the event (T): the library's pointers, read with Library's accessors",
       "sqlite3.h SQLITE_TRACE_STMT: \"The P argument is a pointer to the prepared statement. The X argument is a "
       "pointer to a string ...\" (and so on for each event)");
  fact(Rule::ApiKind, {"sqlite3_free_table"}, "azResult=alloc", "the table sqlite3_get_table made",
       "sqlite3.h sqlite3_free_table: \"the result table ... released by sqlite3_free_table()\"");
  fact(Rule::ApiOwner, {"sqlite3_get_table"}, "pzErrMsg=caller:sqlite3_free; pazResult=caller:sqlite3_free_table",
       "the table and the error message are the caller's",
       "sqlite3.h sqlite3_get_table: \"... must be released using sqlite3_free_table()\"");
  fact(Rule::ApiKind, {"sqlite3_wal_checkpoint_v2"}, "pnLog=out; pnCkpt=out", "counts it writes (may be NULL)",
       "sqlite3.h sqlite3_wal_checkpoint_v2: \"If pnLog is not NULL, then *pnLog is set to ...\"");
  fact(Rule::ApiKind, {"sqlite3_preupdate_hook"}, "pArg=userdata; cb*void=userdata; return=userdata", "the previous hook's user data",
       "sqlite3.h sqlite3_preupdate_hook: returns the P argument of the previous call");
  fact(Rule::ApiLength, {"sqlite3_column_database_name16", "sqlite3_column_origin_name16", "sqlite3_column_table_name16"},
       "return=nul16", "UTF-16 text, zero-terminated", "sqlite3.h sqlite3_column_database_name16: zero-terminated UTF-16");
  fact(Rule::ApiKind, {"sqlite3_carray_bind"}, "aData=bytes; xDestroy=destructor",
       "an array whose element type mFlags gives; its destructor",
       "sqlite3.h sqlite3_carray_bind: \"aData ... an array of nData elements of the type mFlags selects\"");
  fact(Rule::ApiKind, {"sqlite3_carray_bind_v2"}, "aData=bytes; pDestroy=userdata; xDestroy=destructor",
       "an array; the destructor's argument, the destructor",
       "sqlite3.h sqlite3_carray_bind_v2");
  fact(Rule::ApiKind, {"sqlite3session_config", "sqlite3session_object_config", "sqlite3changegroup_config"},
       "pArg=bytes", "the option's argument (its type depends on op)", "sqlite3session.h sqlite3session_config");

  // the session extension (sqlite3session.h): changesets are byte buffers
  // with their size beside them; what it gives back the caller frees with
  // sqlite3_free
  fact(Rule::ApiKind, {"sqlite3changegroup_add"}, "pData=bytes", "a changeset's bytes",
       "sqlite3session.h sqlite3changegroup_add: \"the changeset ... nData bytes\"");
  fact(Rule::ApiLength, {"sqlite3changegroup_add"}, "pData=param:nData", "a changeset's size",
       "sqlite3session.h sqlite3changegroup_add");
  fact(Rule::ApiKind, {"sqlite3changeset_start", "sqlite3changeset_start_v2"}, "pChangeset=bytes", "a changeset's bytes",
       "sqlite3session.h sqlite3changeset_start: \"a pointer to a changeset blob\"");
  fact(Rule::ApiLength,
       {"sqlite3changeset_start", "sqlite3changeset_start_v2", "sqlite3changeset_apply"},
       "pChangeset=param:nChangeset; cb*=nul", "a changeset's size", "sqlite3session.h sqlite3changeset_start: nChangeset bytes");
  fact(Rule::ApiKind, {"sqlite3changeset_apply"}, "pChangeset=bytes; pCtx=userdata; cb*void=userdata", "a changeset; the callbacks' data",
       "sqlite3session.h sqlite3changeset_apply");
  fact(Rule::ApiKind, {"sqlite3changeset_apply_v2", "sqlite3changeset_apply_v3"},
       "pChangeset=bytes; pCtx=userdata; cb*void=userdata",
       "a changeset; the callbacks' data", "sqlite3session.h sqlite3changeset_apply_v2");
  fact(Rule::ApiLength, {"sqlite3changeset_apply_v2", "sqlite3changeset_apply_v3"},
       "pChangeset=param:nChangeset; ppRebase=out:pnRebase; cb*=nul", "a changeset's size; the rebase buffer's",
       "sqlite3session.h sqlite3changeset_apply_v2");
  fact(Rule::ApiLength, {"sqlite3changeset_apply_v2_strm", "sqlite3changeset_apply_v3_strm"},
       "ppRebase=out:pnRebase; cb*=nul; xInput.1=param:2", "the rebase buffer's size; the input buffer: *pnData bytes",
       "sqlite3session.h sqlite3changeset_apply_v2_strm");
  fact(Rule::ApiOwner,
       {"sqlite3changeset_apply_v2", "sqlite3changeset_apply_v3", "sqlite3changeset_apply_v2_strm",
        "sqlite3changeset_apply_v3_strm"},
       "ppRebase=caller:sqlite3_free", "the rebase buffer is the caller's",
       "sqlite3session.h sqlite3changeset_apply_v2: \"... free it using sqlite3_free()\"");
  fact(Rule::ApiKind, {"sqlite3changeset_concat"}, "pLeft=bytes; pRight=bytes", "two changesets",
       "sqlite3session.h sqlite3changeset_concat");
  fact(Rule::ApiLength, {"sqlite3changeset_concat"}, "pLeft=param:nLeft; pRight=param:nRight; ppOut=out:pnOut",
       "their sizes; the result's", "sqlite3session.h sqlite3changeset_concat");
  fact(Rule::ApiLength, {"sqlite3changeset_invert"}, "pChangeset=param:nChangeset; ppInverted=out:pnInverted",
       "its size; the result's", "sqlite3session.h sqlite3changeset_invert");
  fact(Rule::ApiLength, {"sqlite3changegroup_change_blob", "sqlite3changegroup_change_text"}, "pVal=param:nVal",
       "the value's size", "sqlite3session.h sqlite3changegroup_change_blob");
  fact(Rule::ApiLength, {"sqlite3rebaser_configure"}, "pRebase=param:nRebase", "the rebase buffer's size",
       "sqlite3session.h sqlite3rebaser_configure");
  fact(Rule::ApiLength, {"sqlite3rebaser_rebase"}, "pIn=param:nIn; ppOut=out:pnOut", "its size; the result's",
       "sqlite3session.h sqlite3rebaser_rebase");
  fact(Rule::ApiLength, {"sqlite3changegroup_output"}, "ppData=out:pnData", "the result's size",
       "sqlite3session.h sqlite3changegroup_output");
  fact(Rule::ApiLength, {"sqlite3session_changeset"}, "ppChangeset=out:pnChangeset", "the result's size",
       "sqlite3session.h sqlite3session_changeset");
  fact(Rule::ApiLength, {"sqlite3session_patchset"}, "ppPatchset=out:pnPatchset", "the result's size",
       "sqlite3session.h sqlite3session_patchset");
  fact(Rule::ApiOwner, {"sqlite3changegroup_output"}, "ppData=caller:sqlite3_free", "the caller's",
       "sqlite3session.h sqlite3changegroup_output: \"... sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3changeset_concat", "sqlite3rebaser_rebase"}, "ppOut=caller:sqlite3_free", "the caller's",
       "sqlite3session.h sqlite3changeset_concat: \"... sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3changeset_invert"}, "ppInverted=caller:sqlite3_free", "the caller's",
       "sqlite3session.h sqlite3changeset_invert: \"... sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3session_changeset"}, "ppChangeset=caller:sqlite3_free", "the caller's",
       "sqlite3session.h sqlite3session_changeset: \"... sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3session_patchset"}, "ppPatchset=caller:sqlite3_free", "the caller's",
       "sqlite3session.h sqlite3session_patchset: \"... sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3session_diff"}, "pzErrMsg=caller:sqlite3_free", "the caller's",
       "sqlite3session.h sqlite3session_diff: \"... sqlite3_free()\"");
  fact(Rule::ApiOwner, {"sqlite3changegroup_change_begin", "sqlite3changegroup_change_finish"},
       "pzErr=caller:sqlite3_free", "the caller's", "sqlite3session.h sqlite3changegroup_change_begin");
  fact(Rule::ApiOwner, {"sqlite3changeset_op"}, "pzTab=library", "the iterator's table name",
       "sqlite3session.h sqlite3changeset_op: \"... valid until the next call\"");
  fact(Rule::ApiOwner, {"sqlite3changeset_pk"}, "pabPK=library", "the iterator's array",
       "sqlite3session.h sqlite3changeset_pk");
  fact(Rule::ApiLength, {"sqlite3changeset_pk"}, "pabPK=out:pnCol", "pnCol entries",
       "sqlite3session.h sqlite3changeset_pk: \"*pnCol ... the number of entries\"");
  // ---- what an int result is (D56): a result code becomes
  // Level 1's `Result`, its error read at the failing call; the codes of
  // success other than SQLITE_OK typed; an int not named here is a value
  const char *resultEv = "sqlite3.h: each function's block (\"returns SQLITE_OK\", \"result code\", \"an error code\")";
  fact(Rule::ApiResult, {"sqlite3_auto_extension", "sqlite3_autovacuum_pages", "sqlite3_backup_finish", "sqlite3_bind_blob",
       "sqlite3_bind_blob64", "sqlite3_bind_double", "sqlite3_bind_int", "sqlite3_bind_int64", "sqlite3_bind_null",
       "sqlite3_bind_pointer", "sqlite3_bind_text", "sqlite3_bind_text16", "sqlite3_bind_text64",
       "sqlite3_bind_value", "sqlite3_bind_zeroblob", "sqlite3_bind_zeroblob64", "sqlite3_carray_bind",
       "sqlite3_carray_bind_v2", "sqlite3_blob_close", "sqlite3_blob_reopen",
       "sqlite3_busy_handler", "sqlite3_busy_timeout", "sqlite3_clear_bindings",
       "sqlite3_close", "sqlite3_close_v2", "sqlite3_collation_needed", "sqlite3_collation_needed16",
       "sqlite3_config", "sqlite3_create_collation", "sqlite3_create_collation16", "sqlite3_create_collation_v2",
       "sqlite3_create_function", "sqlite3_create_function16", "sqlite3_create_function_v2", "sqlite3_create_module",
       "sqlite3_create_module_v2", "sqlite3_create_window_function", "sqlite3_db_cacheflush", "sqlite3_db_config",
       "sqlite3_db_release_memory", "sqlite3_db_status", "sqlite3_db_status64", "sqlite3_declare_vtab",
       "sqlite3_deserialize", "sqlite3_drop_modules", "sqlite3_enable_load_extension", "sqlite3_enable_shared_cache",
       "sqlite3_extended_result_codes", "sqlite3_file_control", "sqlite3_initialize",
       "sqlite3_mutex_try", "sqlite3_os_end", "sqlite3_os_init", "sqlite3_overload_function",
       "sqlite3_prepare16", "sqlite3_prepare16_v2", "sqlite3_prepare16_v3",
       "sqlite3_preupdate_new", "sqlite3_preupdate_old",
       "sqlite3_reset", "sqlite3_result_zeroblob64", "sqlite3_set_authorizer", "sqlite3_set_clientdata",
       "sqlite3_setlk_timeout", "sqlite3_shutdown", "sqlite3_snapshot_open",
       "sqlite3_snapshot_recover", "sqlite3_status", "sqlite3_status64", "sqlite3_stmt_explain",
       "sqlite3_table_column_metadata", "sqlite3_trace_v2", "sqlite3_unlock_notify", "sqlite3_vfs_register",
       "sqlite3_vfs_unregister", "sqlite3_vtab_config", "sqlite3_wal_autocheckpoint", "sqlite3_wal_checkpoint",
       "sqlite3_wal_checkpoint_v2", "sqlite3_keyword_name", "sqlite3_rtree_geometry_callback",
       "sqlite3_rtree_query_callback", "sqlite3_transfer_bindings", "sqlite3_global_recover", "sqlite3_memory_alarm"},
       "code", "returns a result code", resultEv);
  fact(Rule::ApiResult, {"sqlite3_prepare", "sqlite3_prepare_v2", "sqlite3_prepare_v3"},
       "code longest=SQLITE_LIMIT_SQL_LENGTH", "a result code; the limit of the SQL's length",
       "sqlite3.h SQLITE_LIMIT_SQL_LENGTH: \"The maximum length of an SQL statement, in bytes\"");
  // a buffer that does not fit in the library's memory
  fact(Rule::ApiResult, {"sqlite3_blob_read", "sqlite3_blob_write"}, "code parts=iOffset,sqlite3_blob_bytes",
       "a result code; two calls for the halves of the buffer do what one for all of it does",
       "sqlite3.h sqlite3_blob_read: \"N bytes of data are copied into buffer Z from the open BLOB, starting at offset iOffset\"");
  fact(Rule::ApiResult, {"sqlite3_str_append"}, "parts", "two calls for the halves of the text do what one for all of it does",
       "sqlite3.h sqlite3_str_append: \"appends exactly N bytes from string S onto the end of the sqlite3_str object\"");
  fact(Rule::ApiResult, {"sqlite3_snprintf"}, "cut=sqlite3_mprintf", "the text sqlite3_mprintf makes, cut to the buffer",
       "sqlite3.h sqlite3_mprintf: \"work-alikes of the printf() family\"");
  fact(Rule::ApiResult, {"sqlite3_vsnprintf"}, "cut=sqlite3_vmprintf", "the text sqlite3_vmprintf makes, cut to the buffer",
       "sqlite3.h sqlite3_vsnprintf: \"a varargs version of sqlite3_snprintf()\"");
  // what refuses a value there is no memory for, as the engine does
  fact(Rule::ApiResult, {"sqlite3_set_errmsg"}, "code sets", "sets the connection's error", "sqlite3.h sqlite3_set_errmsg");
  fact(Rule::ApiResult, {"sqlite3_limit"}, "limit longest=SQLITE_LIMIT_LENGTH", "a connection's limits, a value's length",
       "sqlite3.h SQLITE_LIMIT_LENGTH: \"The maximum size of any string or BLOB or table row, in bytes\"");
  fact(Rule::ApiResult, {"sqlite3_result_error_code"}, "fails db_of=sqlite3_context_db_handle", "fails a function's call",
       "sqlite3.h sqlite3_result_error_code: \"changes the error code returned by SQLite as a result of an error in a function\"");
  fact(Rule::ApiResult, {"sqlite3changegroup_add", "sqlite3changegroup_add_change", "sqlite3changegroup_add_strm",
       "sqlite3changegroup_change_blob", "sqlite3changegroup_change_double", "sqlite3changegroup_change_int64",
       "sqlite3changegroup_change_null", "sqlite3changegroup_change_text", "sqlite3changegroup_config",
       "sqlite3changegroup_output", "sqlite3changegroup_output_strm", "sqlite3changegroup_schema",
       "sqlite3changeset_apply", "sqlite3changeset_apply_strm", "sqlite3changeset_apply_v2",
       "sqlite3changeset_apply_v2_strm", "sqlite3changeset_apply_v3", "sqlite3changeset_apply_v3_strm",
       "sqlite3changeset_concat", "sqlite3changeset_concat_strm", "sqlite3changeset_conflict",
       "sqlite3changeset_finalize", "sqlite3changeset_fk_conflicts", "sqlite3changeset_invert",
       "sqlite3changeset_invert_strm", "sqlite3changeset_new", "sqlite3changeset_old", "sqlite3changeset_op",
       "sqlite3changeset_pk", "sqlite3rebaser_configure", "sqlite3rebaser_rebase", "sqlite3rebaser_rebase_strm",
       "sqlite3session_attach", "sqlite3session_changeset", "sqlite3session_changeset_strm", "sqlite3session_config",
       "sqlite3session_object_config", "sqlite3session_patchset", "sqlite3session_patchset_strm"},
       "code", "returns a result code", "sqlite3session.h: each function's block (\"SQLITE_OK is returned\", \"an SQLite error code\")");
  fact(Rule::ApiResult, {"sqlite3_finalize"}, "code early", "a result code; the statement freed by the call",
       "sqlite3.h sqlite3_finalize: \"destroy a prepared statement object ... returns the error code of the most recent evaluation\"");
  fact(Rule::ApiResult, {"sqlite3_exec", "sqlite3_get_table", "sqlite3_load_extension", "sqlite3session_diff"},
       "code errmsg=pzErrMsg", "a result code; the message written to *pzErrMsg is the error's",
       "sqlite3.h sqlite3_exec: \"error messages are written into memory obtained from sqlite3_malloc() ... *errmsg\"");
  fact(Rule::ApiResult, {"sqlite3changegroup_change_begin", "sqlite3changegroup_change_finish"}, "code errmsg=pzErr",
       "a result code; *pzErr is the error's message", "sqlite3session.h sqlite3changegroup_change_begin");
  fact(Rule::ApiResult, {"sqlite3_open", "sqlite3_open16", "sqlite3_open_v2"}, "code db=ppDb close=sqlite3_close some=ppDb",
       "a result code; on failure the handle given has the message, then is closed",
       "sqlite3.h sqlite3_open: \"a database connection handle is usually returned in *ppDb, even if an error occurs ... "
       "sqlite3_errmsg() ... used to obtain an English language description of the error ... sqlite3_close()\"");
  fact(Rule::ApiResult, {"sqlite3_blob_open"}, "code some=ppBlob", "a result code; the blob on success",
       "sqlite3.h sqlite3_blob_open: \"On success, SQLITE_OK is returned and the new BLOB handle is stored in *ppBlob\"");
  fact(Rule::ApiResult, {"sqlite3session_create"}, "code some=ppSession", "a result code; the session on success",
       "sqlite3session.h sqlite3session_create");
  fact(Rule::ApiResult, {"sqlite3changegroup_new", "sqlite3changeset_start", "sqlite3changeset_start_strm",
                         "sqlite3changeset_start_v2", "sqlite3changeset_start_v2_strm"},
       "code some=pp", "a result code; the object on success", "sqlite3session.h sqlite3changeset_start, sqlite3changegroup_new");
  fact(Rule::ApiResult, {"sqlite3rebaser_create"}, "code some=ppNew", "a result code; the rebaser on success",
       "sqlite3session.h sqlite3rebaser_create");
  fact(Rule::ApiResult, {"sqlite3_snapshot_get"}, "code some=ppSnapshot", "a result code; the snapshot on success",
       "sqlite3.h sqlite3_snapshot_get");
  fact(Rule::ApiResult, {"sqlite3_step", "sqlite3changeset_next"}, "code ok=SQLITE_ROW:Row,SQLITE_DONE:Done enum=Step",
       "SQLITE_ROW and SQLITE_DONE are not errors: the step's outcome",
       "sqlite3.h sqlite3_step: \"SQLITE_DONE means that the statement has finished ... SQLITE_ROW ... a new row\"");
  fact(Rule::ApiResult, {"sqlite3_backup_step"}, "code ok=SQLITE_OK:More,SQLITE_DONE:Done enum=BackupStep",
       "SQLITE_OK: pages remain; SQLITE_DONE: the copy is complete",
       "sqlite3.h sqlite3_backup_step: \"If sqlite3_backup_step() successfully finishes copying all pages ... SQLITE_DONE\"");
  fact(Rule::ApiResult, {"sqlite3_vtab_in_first", "sqlite3_vtab_in_next"}, "code ok=SQLITE_DONE",
       "SQLITE_DONE: no more values (no value is returned)", "sqlite3.h sqlite3_vtab_in_first");
  fact(Rule::ApiResult, {"sqlite3_vtab_rhs_value"}, "code ok=SQLITE_NOTFOUND",
       "SQLITE_NOTFOUND: the right side is not known (no value is returned)", "sqlite3.h sqlite3_vtab_rhs_value");
  fact(Rule::ApiResult, {"sqlite3_errmsg"}, "message", "an error's message", "sqlite3.h sqlite3_errmsg");
  fact(Rule::ApiResult, {"sqlite3_extended_errcode"}, "extended", "an error's extended code", "sqlite3.h sqlite3_extended_errcode");
  fact(Rule::ApiResult, {"sqlite3_errstr"}, "text nomem=SQLITE_NOMEM toobig=SQLITE_TOOBIG stopped=SQLITE_INTERNAL",
       "a code's text, and the codes of no memory, of a value too big and of a library that stopped", "sqlite3.h sqlite3_errstr");
  fact(Rule::ApiResult, {"sqlite3_db_handle"}, "db_of", "a statement's connection", "sqlite3.h sqlite3_db_handle");
  // the handles NULL means something for; the others are not Option
  fact(Rule::ApiNullable, {"sqlite3_next_stmt"}, "pStmt", "NULL: the first statement",
       "sqlite3.h sqlite3_next_stmt: \"If pStmt is NULL then this interface returns a pointer to the first prepared statement\"");
  fact(Rule::ApiNullable, {"sqlite3_realloc", "sqlite3_realloc64"}, "pOld", "NULL: a new block",
       "sqlite3.h sqlite3_realloc: \"If the first argument is a NULL pointer, then ... the same as sqlite3_malloc\"");
  fact(Rule::ApiNullable, {"sqlite3_create_module"}, "pModule", "NULL: the module is dropped",
       "sqlite3.h sqlite3_create_module: \"If the third parameter (the pointer to the sqlite3_module object) is NULL then no new "
       "module is created and any existing modules with the same name are dropped\"");
  fact(Rule::ApiNullable, {"sqlite3_free_table"}, "azResult",
       "Level 1's sqlite3_get_table copies its result out and frees it: NULL, a no-op, is what is left to pass",
       "sqlite3.c sqlite3_free_table: \"if( azResult ){ ... }\"");
  fact(Rule::ApiNullable, {"sqlite3_str_new"}, "db", "NULL: no connection's limits",
       "sqlite3.h sqlite3_str_new: \"The D parameter to sqlite3_str_new(D) may be NULL. If the D parameter ... is not NULL, "
       "then the maximum length of the string ... will be the value set for sqlite3_limit(D,SQLITE_LIMIT_LENGTH)\"");
  fact(Rule::ApiNullable, {"sqlite3_mutex_enter", "sqlite3_mutex_leave", "sqlite3_mutex_try", "sqlite3_mutex_free"}, "p",
       "NULL: no mutex (the library runs without them), a no-op",
       "sqlite3.h sqlite3_mutex_enter: \"If the argument to sqlite3_mutex_enter(), sqlite3_mutex_try(), or sqlite3_mutex_leave() "
       "is a NULL pointer, then all three routines behave as no-ops\"");

  // ---- typed constants, text, events (D56): what a parameter of
  // a group of the header's constants takes is a type of that group (its
  // constants keep C's names and values); text is any `AsText`; the
  // closure of sqlite3_trace_v2 is given its event typed
  auto group = [&](std::vector<std::string> fns, std::string value, std::string reason, std::string evidence,
                   const char *file = __builtin_FILE(), unsigned line = __builtin_LINE()) {
    fact(Rule::ApiConstants, std::move(fns), std::move(value), std::move(reason), std::move(evidence), file, line);
  };
  group({"sqlite3_open_v2"}, "flags=OpenFlags(SQLITE_OPEN_) flags", "the open flags", "sqlite3.h sqlite3_open_v2: \"the flags parameter ... SQLITE_OPEN_\"");
  group({"sqlite3_prepare_v3", "sqlite3_prepare16_v3"}, "prepFlags=PrepareFlags(SQLITE_PREPARE_) flags", "the prepare flags",
        "sqlite3.h sqlite3_prepare_v3: \"the prepFlags parameter ... SQLITE_PREPARE_\"");
  group({"sqlite3_db_config"}, "op=DbConfig(SQLITE_DBCONFIG_)", "a connection's option", "sqlite3.h: Database Connection Configuration Options");
  group({"sqlite3_config"}, "op=Config(SQLITE_CONFIG_)", "a library option", "sqlite3.h: Configuration Options");
  group({"sqlite3_limit"}, "limitId=Limit(SQLITE_LIMIT_)", "a limit", "sqlite3.h: Run-Time Limit Categories");
  group({"sqlite3_db_status", "sqlite3_db_status64"}, "op=DbStatus(SQLITE_DBSTATUS_)", "a connection's counter",
        "sqlite3.h: Status Parameters for database connections");
  group({"sqlite3_status", "sqlite3_status64"}, "op=Status(SQLITE_STATUS_)", "a library counter", "sqlite3.h: Status Parameters");
  group({"sqlite3_stmt_status"}, "op=StmtStatus(SQLITE_STMTSTATUS_)", "a statement's counter", "sqlite3.h: Status Parameters for prepared statements");
  group({"sqlite3_file_control"}, "op=FileControl(SQLITE_FCNTL_)", "a file control", "sqlite3.h: Standard File Control Opcodes");
  group({"sqlite3_trace_v2"}, "mTrace=TraceFlags(SQLITE_TRACE_) flags", "the events traced", "sqlite3.h: SQL Trace Event Codes");
  group({"sqlite3_wal_checkpoint_v2"}, "eMode=CheckpointMode(SQLITE_CHECKPOINT_)", "a checkpoint's mode", "sqlite3.h: Checkpoint Mode Values");
  group({"sqlite3_vtab_config"}, "op=VtabConfig(SQLITE_VTAB_)", "a virtual table's option", "sqlite3.h: Virtual Table Configuration Options");
  group({"sqlite3_test_control"}, "op=TestControl(SQLITE_TESTCTRL_)", "a test control", "sqlite3.h: Testing Interface Operation Codes");
  group({"sqlite3_serialize"}, "mFlags=SerializeFlags(SQLITE_SERIALIZE_) flags", "how a database is serialized",
        "sqlite3.h: Flags for sqlite3_serialize");
  group({"sqlite3_deserialize"}, "mFlags=DeserializeFlags(SQLITE_DESERIALIZE_) flags", "how a database is deserialized",
        "sqlite3.h: Flags for sqlite3_deserialize()");
  const char *fnFlags = "FunctionFlags(SQLITE_UTF8,SQLITE_UTF16LE,SQLITE_UTF16BE,SQLITE_UTF16,SQLITE_ANY,SQLITE_DETERMINISTIC,"
                        "SQLITE_DIRECTONLY,SQLITE_SUBTYPE,SQLITE_INNOCUOUS,SQLITE_RESULT_SUBTYPE,SQLITE_SELFORDER1) flags";
  group({"sqlite3_create_function", "sqlite3_create_function_v2", "sqlite3_create_window_function"}, std::string("enc=") + fnFlags,
        "a function's text encoding and flags", "sqlite3.h: Text Encodings, Function Flags");
  group({"sqlite3_create_function16"}, std::string("eTextRep=") + fnFlags, "a function's text encoding and flags",
        "sqlite3.h: Text Encodings, Function Flags");
  group({"sqlite3_create_collation", "sqlite3_create_collation_v2", "sqlite3_create_collation16"},
        "enc=TextEncoding(SQLITE_UTF8,SQLITE_UTF8_ZT,SQLITE_UTF16LE,SQLITE_UTF16BE,SQLITE_UTF16,SQLITE_UTF16_ALIGNED)", "a collation's text encoding",
        "sqlite3.h: Text Encodings");
  group({"sqlite3_bind_text64", "sqlite3_result_text64"},
        "enc=TextEncoding(SQLITE_UTF8,SQLITE_UTF8_ZT,SQLITE_UTF16LE,SQLITE_UTF16BE,SQLITE_UTF16,SQLITE_UTF16_ALIGNED)", "a text's encoding",
        "sqlite3.h sqlite3_bind_text64: \"The sixth argument (the E argument) ... must be one of SQLITE_UTF8, SQLITE_UTF8_ZT, "
        "SQLITE_UTF16, SQLITE_UTF16BE, or SQLITE_UTF16LE\"");
  group({"sqlite3_result_str"}, "eOwn=StrResult(SQLITE_COPY,SQLITE_XFER,SQLITE_FINISH)", "what becomes of the dynamic string",
        "sqlite3.h: Control Flags For sqlite3_result_str()");
  group({"sqlite3_value_encoding"}, "return=TextEncoding(SQLITE_UTF8,SQLITE_UTF8_ZT,SQLITE_UTF16LE,SQLITE_UTF16BE,SQLITE_UTF16,SQLITE_UTF16_ALIGNED)",
        "a value's text encoding", "sqlite3.h sqlite3_value_encoding");
  group({"sqlite3_txn_state"}, "return=TxnState(SQLITE_TXN_)", "a transaction's state", "sqlite3.h: Allowed return values from sqlite3_txn_state()");
  group({"sqlite3_column_type", "sqlite3_value_type", "sqlite3_value_numeric_type"},
        "return=Datatype(SQLITE_INTEGER,SQLITE_FLOAT,SQLITE_TEXT,SQLITE_BLOB,SQLITE_NULL)", "a value's type",
        "sqlite3.h: Fundamental Datatypes");
  group({"sqlite3_vtab_on_conflict"}, "return=ConflictMode(SQLITE_ROLLBACK,SQLITE_IGNORE,SQLITE_FAIL,SQLITE_ABORT,SQLITE_REPLACE)",
        "a conflict's resolution", "sqlite3.h: Conflict resolution modes");
  group({"sqlite3_mutex_alloc"}, "id=MutexType(SQLITE_MUTEX_)", "a mutex's kind", "sqlite3.h: Mutex Types");
  group({"sqlite3changeset_start_v2", "sqlite3changeset_start_v2_strm"}, "flags=ChangesetStartFlags(SQLITE_CHANGESETSTART_) flags",
        "how a changeset is iterated", "sqlite3session.h: Flags for sqlite3changeset_start_v2");
  group({"sqlite3changeset_apply_v2", "sqlite3changeset_apply_v2_strm", "sqlite3changeset_apply_v3", "sqlite3changeset_apply_v3_strm"},
        "flags=ChangesetApplyFlags(SQLITE_CHANGESETAPPLY_) flags", "how a changeset is applied",
        "sqlite3session.h: Flags for sqlite3changeset_apply_v2");
  group({"sqlite3session_config"}, "op=SessionConfig(SQLITE_SESSION_CONFIG_)", "a sessions option", "sqlite3session.h: Values for sqlite3session_config()");
  group({"sqlite3session_object_config"}, "op=SessionObjectConfig(SQLITE_SESSION_OBJCONFIG_)", "a session's option",
        "sqlite3session.h: Options for sqlite3session_object_config");
  group({"sqlite3changegroup_config"}, "op=ChangegroupConfig(SQLITE_CHANGEGROUP_)", "a change group's option",
        "sqlite3session.h: Options for sqlite3changegroup_config");
  group({"sqlite3changegroup_change_begin"}, "eOp=ChangeOp(SQLITE_INSERT,SQLITE_UPDATE,SQLITE_DELETE)", "a change's operation",
        "sqlite3session.h sqlite3changegroup_change_begin");
  group({"sqlite3_carray_bind", "sqlite3_carray_bind_v2"}, "mFlags=CarrayType(SQLITE_CARRAY_)", "an array's element type",
        "sqlite3.h: Datatypes for the CARRAY table-valued function");
  group({"sqlite3_setlk_timeout"}, "flags=SetlkFlags(SQLITE_SETLK_) flags", "a lock timeout's flags", "sqlite3.h: Flags for sqlite3_setlk_timeout()");
  fact(Rule::ApiEvent, {"sqlite3_trace_v2"},
       "TraceEvent@0; SQLITE_TRACE_STMT=Stmt(stmt:handle sqlite3_stmt@2, sql:text@3); "
       "SQLITE_TRACE_PROFILE=Profile(stmt:handle sqlite3_stmt@2, nanoseconds:i64@3); SQLITE_TRACE_ROW=Row(stmt:handle sqlite3_stmt@2); "
       "SQLITE_TRACE_CLOSE=Close(db:handle sqlite3@2)",
       "the trace callback's P and X, typed by its event",
       "sqlite3.h: SQL Trace Event Codes (\"the P argument is a pointer to the prepared statement and the X argument ...\")");
  // the text whose NULL means something the header documents (the other
  // text is any AsText, never NULL)
  fact(Rule::ApiNullable, {"sqlite3_open_v2"}, "zVfs", "NULL: the default VFS",
       "sqlite3.h sqlite3_open_v2: \"If the fourth parameter is a NULL pointer then the default sqlite3_vfs object is used\"");
  fact(Rule::ApiNullable, {"sqlite3_vfs_find"}, "zVfs", "NULL: the default VFS", "sqlite3.h sqlite3_vfs_find: \"If zVfsName is NULL then the default VFS is returned\"");
  fact(Rule::ApiNullable, {"sqlite3session_attach"}, "zName", "NULL: every table",
       "sqlite3session.h sqlite3session_attach: \"if argument zTab is NULL, then changes are recorded for all tables\"");
  fact(Rule::ApiNullable, {"sqlite3_load_extension"}, "zProc", "NULL: the entry point derived from the file's name",
       "sqlite3.h sqlite3_load_extension: \"zProc may be 0, in which case SQLite will try to come up with an entry point name\"");
  fact(Rule::ApiNullable, {"sqlite3_table_column_metadata"}, "zDbName,zColumnName", "NULL: every database; only the table's existence",
       "sqlite3.h sqlite3_table_column_metadata: \"If it is NULL, then all attached databases are searched\", \"If the column-name parameter ... is NULL\"");
  fact(Rule::ApiNullable, {"sqlite3_wal_checkpoint", "sqlite3_wal_checkpoint_v2"}, "zDb", "NULL: every attached database",
       "sqlite3.h sqlite3_wal_checkpoint_v2: \"If parameter zDb is NULL or points to a zero length string, then ... all attached databases\"");
  fact(Rule::ApiNullable, {"sqlite3_file_control"}, "zDbName", "NULL: the main database",
       "sqlite3.h sqlite3_file_control: \"A NULL pointer can be used in place of \\\"main\\\" to refer to the main database file\"");
  fact(Rule::ApiNullable, {"sqlite3_txn_state"}, "zSchema", "NULL: the highest state of any schema",
       "sqlite3.h sqlite3_txn_state: \"If S is NULL, then the highest transaction state of any schema on database connection D "
       "is returned\"");
  fact(Rule::ApiNullable, {"sqlite3_serialize", "sqlite3_deserialize"}, "zSchema", "NULL: the main database",
       "sqlite3.h sqlite3_serialize: \"If S is a NULL pointer, the main database is used\"");

  // ---- errors that read well: the result codes as a group (an
  // error shows its name), the SQL's offset of an error
  const char *codesEv = "sqlite3.h: Result Codes, Extended Result Codes";
  group({"sqlite3_errstr"}, "rc=ResultCode(SQLITE_OK,SQLITE_ERROR,SQLITE_INTERNAL,SQLITE_PERM,SQLITE_ABORT,SQLITE_BUSY,SQLITE_LOCKED,SQLITE_NOMEM,SQLITE_READONLY,SQLITE_INTERRUPT,SQLITE_IOERR,SQLITE_CORRUPT,SQLITE_NOTFOUND,SQLITE_FULL,SQLITE_CANTOPEN,SQLITE_PROTOCOL,SQLITE_EMPTY,SQLITE_SCHEMA,SQLITE_TOOBIG,SQLITE_CONSTRAINT,SQLITE_MISMATCH,SQLITE_MISUSE,SQLITE_NOLFS,SQLITE_AUTH,SQLITE_FORMAT,SQLITE_RANGE,SQLITE_NOTADB,SQLITE_NOTICE,SQLITE_WARNING,SQLITE_ROW,SQLITE_DONE,SQLITE_ERROR_,SQLITE_IOERR_,SQLITE_LOCKED_,SQLITE_BUSY_,SQLITE_CANTOPEN_,SQLITE_CORRUPT_,SQLITE_READONLY_,SQLITE_ABORT_,SQLITE_CONSTRAINT_,SQLITE_NOTICE_,SQLITE_WARNING_,SQLITE_AUTH_,SQLITE_OK_)", "a result code", codesEv);
  group({"sqlite3_errcode", "sqlite3_extended_errcode"}, "return=ResultCode(SQLITE_OK,SQLITE_ERROR,SQLITE_INTERNAL,SQLITE_PERM,SQLITE_ABORT,SQLITE_BUSY,SQLITE_LOCKED,SQLITE_NOMEM,SQLITE_READONLY,SQLITE_INTERRUPT,SQLITE_IOERR,SQLITE_CORRUPT,SQLITE_NOTFOUND,SQLITE_FULL,SQLITE_CANTOPEN,SQLITE_PROTOCOL,SQLITE_EMPTY,SQLITE_SCHEMA,SQLITE_TOOBIG,SQLITE_CONSTRAINT,SQLITE_MISMATCH,SQLITE_MISUSE,SQLITE_NOLFS,SQLITE_AUTH,SQLITE_FORMAT,SQLITE_RANGE,SQLITE_NOTADB,SQLITE_NOTICE,SQLITE_WARNING,SQLITE_ROW,SQLITE_DONE,SQLITE_ERROR_,SQLITE_IOERR_,SQLITE_LOCKED_,SQLITE_BUSY_,SQLITE_CANTOPEN_,SQLITE_CORRUPT_,SQLITE_READONLY_,SQLITE_ABORT_,SQLITE_CONSTRAINT_,SQLITE_NOTICE_,SQLITE_WARNING_,SQLITE_AUTH_,SQLITE_OK_)", "the connection's last code", codesEv);
  fact(Rule::ApiResult, {"sqlite3_error_offset"}, "offset", "where in the SQL an error is",
       "sqlite3.h sqlite3_errmsg: \"the sqlite3_error_offset() interface returns the byte offset of the start of that token ... "
       "then the sqlite3_error_offset() function returns -1\"");

}
