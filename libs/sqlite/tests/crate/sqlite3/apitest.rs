//! Every Level 1 function called by a test (D22): the
//! functions the other tests do not call, each with its result checked,
//! grouped by what they work on. Safe code only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use std::ffi::{CStr, CString};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const OK: i32 = SQLITE_OK;
const ROW: i32 = SQLITE_ROW;
const DONE: i32 = SQLITE_DONE;

fn open(l: &mut Library) -> Handle<sqlite3> {
    l.sqlite3_open(c":memory:").expect("a connection")
}

fn open_file(l: &mut Library, path: &std::path::Path) -> Handle<sqlite3> {
    let p = CString::new(path.to_str().unwrap()).unwrap();
    let db = l.sqlite3_open(&p).unwrap();
    db
}

fn prepare(l: &mut Library, db: Handle<sqlite3>, sql: &str) -> Handle<sqlite3_stmt> {
    l.sqlite3_prepare_v2(db, Some(sql.as_bytes())).expect(sql).0.expect("a statement")
}

fn exec(l: &mut Library, db: Handle<sqlite3>, sql: &str) {
    let mut rest: &[u8] = sql.as_bytes();
    while !rest.is_empty() {
        let (stmt, tail) = l.sqlite3_prepare_v2(db, Some(rest)).expect(sql);
        if let Some(s) = stmt {
            while l.sqlite3_step(s) == Ok(Step::Row) {}
            assert_eq!(l.sqlite3_finalize(s), Ok(()), "{sql}");
        }
        rest = tail;
    }
}

/// The first column of the first row, as text.
fn one(l: &mut Library, db: Handle<sqlite3>, sql: &str) -> Option<String> {
    let s = prepare(l, db, sql);
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row), "{sql}");
    let v = l.sqlite3_column_text(s, 0).map(|t| t.to_str().unwrap().to_owned());
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    v
}

/// UTF-16 in the machine's order, as bytes.
fn u16ne(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|c| c.to_ne_bytes()).collect()
}
fn u16be(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|c| c.to_be_bytes()).collect()
}
fn u16le(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect()
}
fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-apitest-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ---- the library itself

#[test]
fn library_wide() {
    let mut l = Library::new();
    assert_eq!(l.sqlite3_initialize(), Ok(()));
    assert_eq!(l.sqlite3_os_init(), Ok(()));
    assert_eq!(l.sqlite3_threadsafe(), 1);
    let db = open(&mut l);
    assert!(l.sqlite3_memory_used() > 0);
    assert!(l.sqlite3_memory_highwater(0) >= l.sqlite3_memory_used());
    // the allocator
    let p = l.sqlite3_malloc64(100).unwrap();
    l.alloc_bytes(p, 100)[99] = 7;
    let q = l.sqlite3_realloc64(Some(p), 300).unwrap();
    assert!(l.sqlite3_msize(q) >= 300);
    assert_eq!(l.alloc_bytes(q, 300)[99], 7);
    l.sqlite3_free(q);
    // (sqlite3_get_table's result is copied out and freed: nothing to free)
    l.sqlite3_free_table(None);
    // SQLITE_ENABLE_MEMORY_MANAGEMENT is not set in libs/sqlite/options (R-34391-24921: returns 0)
    assert_eq!(l.sqlite3_release_memory(1 << 20), 0);
    // heap limits: a negative argument reads
    assert_eq!(l.sqlite3_soft_heap_limit64(-1), 0);
    assert_eq!(l.sqlite3_soft_heap_limit64(1 << 30), 0);
    assert_eq!(l.sqlite3_soft_heap_limit64(-1), 1 << 30);
    l.sqlite3_soft_heap_limit(0);
    assert_eq!(l.sqlite3_soft_heap_limit64(-1), 0);
    assert_eq!(l.sqlite3_hard_heap_limit64(-1), 0);
    assert_eq!(l.sqlite3_hard_heap_limit64(1 << 31), 0);
    assert_eq!(l.sqlite3_hard_heap_limit64(0), 1 << 31);
    assert_eq!(l.sqlite3_enable_shared_cache(0), Ok(()));
    assert_eq!(l.sqlite3_sleep(1), 1);
    assert_eq!(l.sqlite3_global_recover(), Ok(()));
    l.sqlite3_thread_cleanup();
    // text: comparisons, patterns, keywords, completeness
    assert_eq!(l.sqlite3_stricmp(c"abc", c"ABC"), 0);
    assert!(l.sqlite3_stricmp(c"abc", c"abd") < 0);
    assert_eq!(l.sqlite3_strnicmp(c"abcd", c"ABCx", 3), 0);
    assert_ne!(l.sqlite3_strnicmp(c"abcd", c"ABCx", 4), 0);
    assert_eq!(l.sqlite3_strglob(c"a*c", c"abbc"), 0);
    assert_ne!(l.sqlite3_strglob(c"a*c", c"ABBC"), 0);
    assert_eq!(l.sqlite3_strlike(c"A%C", c"abbc", 0), 0);
    assert_eq!(l.sqlite3_strlike(c"a!%", c"a%", b'!' as u32), 0);
    assert_ne!(l.sqlite3_keyword_check(c"SELECT", 6), 0);
    assert_eq!(l.sqlite3_keyword_check(c"hello", 5), 0);
    assert_eq!(l.sqlite3_incomplete(c"SELECT 1;"), OK as i64);
    assert_eq!(l.sqlite3_incomplete(c"  -- a comment\n"), SQLITE_EMPTY as i64);
    assert_ne!(l.sqlite3_incomplete(c"SELECT 'unterminated"), OK as i64);
    // mutexes (a fast one, and the connection's)
    let m = l.sqlite3_mutex_alloc(MutexType::SQLITE_MUTEX_FAST);
    l.sqlite3_mutex_enter(m);
    l.sqlite3_mutex_leave(m);
    assert_eq!(l.sqlite3_mutex_try(m), Ok(()));
    l.sqlite3_mutex_leave(m);
    l.sqlite3_mutex_free(m);
    let dm = l.sqlite3_db_mutex(db);
    assert_eq!(dm.is_some(), l.sqlite3_threadsafe() != 0);
    l.sqlite3_mutex_enter(dm);
    l.sqlite3_mutex_leave(dm);
    assert_eq!(l.sqlite3_close(db), Ok(()));
    assert_eq!(l.sqlite3_shutdown(), Ok(()));
    assert_eq!(l.sqlite3_os_end(), Ok(()));
}

// ---- a connection's state

#[test]
fn connection_state() {
    let mut l = Library::new();
    let db = open(&mut l);
    assert_eq!(l.sqlite3_extended_result_codes(db, 1), Ok(()));
    assert_eq!(l.sqlite3_busy_timeout(db, 100), Ok(()));
    let len = l.sqlite3_limit(db, Limit::SQLITE_LIMIT_LENGTH, -1);
    assert!(len > 1000);
    assert_eq!(l.sqlite3_limit(db, Limit::SQLITE_LIMIT_LENGTH, 1000), len);
    assert_eq!(l.sqlite3_limit(db, Limit::SQLITE_LIMIT_LENGTH, -1), 1000);
    exec(&mut l, db, "CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)");
    assert_eq!(l.sqlite3_txn_state(db, None), TxnState::SQLITE_TXN_NONE);
    exec(&mut l, db, "BEGIN; INSERT INTO t VALUES (1, 'x'), (2, 'y')");
    assert_eq!(l.sqlite3_txn_state(db, Some("main")), TxnState::SQLITE_TXN_WRITE);
    assert_eq!(l.sqlite3_changes64(db), 2);
    assert_eq!(l.sqlite3_total_changes(db), 2);
    exec(&mut l, db, "COMMIT");
    l.sqlite3_set_last_insert_rowid(db, 99);
    assert_eq!(l.sqlite3_last_insert_rowid(db), 99);
    assert_eq!(l.sqlite3_db_cacheflush(db), Ok(()));
    assert_eq!(l.sqlite3_db_release_memory(db), Ok(()));
    let (cur, _hi) = l.sqlite3_db_status64(db, DbStatus::SQLITE_DBSTATUS_CACHE_USED, 0).unwrap();
    assert!(cur > 0);
    // purgeable pages on a disk DB shrink after sqlite3_db_release_memory
    let dir = temp_dir("conn");
    let fdb = open_file(&mut l, &dir.join("cache.db"));
    exec(&mut l, fdb, "CREATE TABLE p(a INTEGER PRIMARY KEY, b TEXT); WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM c WHERE i<200) INSERT INTO p(b) SELECT printf('%0200d', i) FROM c; SELECT count(*) FROM p");
    let (before, _) = l.sqlite3_db_status64(fdb, DbStatus::SQLITE_DBSTATUS_CACHE_USED, 0).unwrap();
    assert_eq!(l.sqlite3_db_release_memory(fdb), Ok(()));
    let (after, _) = l.sqlite3_db_status64(fdb, DbStatus::SQLITE_DBSTATUS_CACHE_USED, 0).unwrap();
    assert!(before > 0 && after < before, "before={before} after={after}");
    assert_eq!(l.sqlite3_close(fdb), Ok(()));
    // an error: its offset, then one set by the caller, plus real OS errno (ENOENT)
    assert_eq!(l.sqlite3_prepare_v2(db, Some(b"SELECT nosuch FROM t")).map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(l.sqlite3_error_offset(db), 7);
    assert_eq!(l.sqlite3_set_errmsg(db, SQLITE_ERROR, c"mine"), Ok(()));
    assert_eq!(l.sqlite3_errmsg(db), Some(c"mine"));
    let missing = CString::new(dir.join("does-not-exist.db").to_str().unwrap()).unwrap();
    let e = l.sqlite3_open_v2(&missing, OpenFlags::SQLITE_OPEN_READWRITE, None).unwrap_err();
    assert_eq!(e.code, SQLITE_CANTOPEN);
    assert!(e.message.unwrap().contains("unable to open"));
    // (the failed open's handle is closed: the OS error read from an ATTACH)
    let attach = format!("ATTACH '{}' AS nowhere", dir.join("no-dir").join("x.db").to_str().unwrap());
    let a = prepare(&mut l, db, &attach);
    assert_eq!(l.sqlite3_step(a).map_err(|e| e.code), Err(SQLITE_CANTOPEN));
    assert!(l.sqlite3_system_errno(db) > 0);
    let _ = l.sqlite3_finalize(a);
    // an interrupt pending
    l.sqlite3_interrupt(db);
    assert_eq!(l.sqlite3_is_interrupted(db), 1);
    assert_eq!(l.sqlite3_setlk_timeout(db, 10, SetlkFlags(0)), Ok(()));
    // the statement's connection, the connection's statements
    let s = prepare(&mut l, db, "SELECT 1");
    assert_eq!(l.sqlite3_db_handle(s), Some(db));
    assert_eq!(l.sqlite3_next_stmt(db, None), Some(s));
    assert_eq!(l.sqlite3_next_stmt(db, Some(s)), None);
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    // a function overloaded: it exists, but only a virtual table gives it
    assert_eq!(l.sqlite3_overload_function(db, c"ov", 1), Ok(()));
    let (stmt, _) = l.sqlite3_prepare_v2(db, Some(b"SELECT ov(1)")).unwrap();
    assert_eq!(l.sqlite3_step(stmt.unwrap()).map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(l.sqlite3_finalize(stmt.unwrap()).map_err(|e| e.code), Err(SQLITE_ERROR));
    // extensions: blocked when disabled ("not authorized"), missing file error, existing path hits safe-mode unsupported message
    assert_eq!(l.sqlite3_enable_load_extension(db, 0), Ok(()));
    let e = l.sqlite3_load_extension(db, c"no-such-extension", None).unwrap_err();
    assert_eq!(e.code, SQLITE_ERROR);
    assert!(e.message.as_deref().unwrap().contains("not authorized"), "{e:?}");
    assert_eq!(l.sqlite3_enable_load_extension(db, 1), Ok(()));
    let e = l.sqlite3_load_extension(db, c"no-such-extension", None).unwrap_err();
    assert_eq!(e.code, SQLITE_ERROR);
    assert!(e.message.as_deref().unwrap().contains("No such file or directory"), "{e:?}");
    let dummy_so = dir.join("dummy");
    std::fs::write(&dummy_so, b"").unwrap();
    std::fs::write(dir.join("dummy.so"), b"").unwrap();
    let dummy_c = CString::new(dummy_so.to_str().unwrap()).unwrap();
    let e = l.sqlite3_load_extension(db, &dummy_c, None).unwrap_err();
    assert_eq!(e.code, SQLITE_ERROR);
    assert!(e.message.as_deref().unwrap().contains("not supported"), "{e:?}");
    std::fs::remove_dir_all(&dir).unwrap();
    // modules: R-Tree's, then none
    exec(&mut l, db, "CREATE VIRTUAL TABLE r USING rtree(id, x0, x1)");
    assert_eq!(l.sqlite3_drop_modules(db, Some(&[c"rtree"])), Ok(()));
    exec(&mut l, db, "SELECT * FROM r");
    assert_eq!(l.sqlite3_drop_modules(db, None), Ok(()));
    // (the module is looked up when the statement runs)
    let s = prepare(&mut l, db, "CREATE VIRTUAL TABLE r2 USING rtree(id, x0, x1)");
    assert_eq!(l.sqlite3_step(s).map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(l.sqlite3_errmsg(db), Some(c"no such module: rtree"));
    assert_eq!(l.sqlite3_finalize(s).map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(l.sqlite3_close_v2(db), Ok(()));
}

#[test]
fn tracing_and_hooks() {
    let mut l = Library::new();
    let db = open(&mut l);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (s1, s1b, s2, s3) = (seen.clone(), seen.clone(), seen.clone(), seen.clone());
    l.sqlite3_trace(db, Some(Box::new(move |_l: &mut Library, sql: Option<&CStr>| {
        s1.lock().unwrap().push(format!("trace {}", sql.unwrap().to_str().unwrap()));
    })));
    l.sqlite3_profile(db, Some(Box::new(move |_l: &mut Library, sql: Option<&CStr>, _ns: u64| {
        s2.lock().unwrap().push(format!("profile {}", sql.unwrap().to_str().unwrap()));
    })));
    // (each replaces the other: sqlite3_profile clears the legacy trace's
    // flag, sqlite3_trace the profile's)
    exec(&mut l, db, "SELECT 1");
    l.sqlite3_trace(db, Some(Box::new(move |_l: &mut Library, sql: Option<&CStr>| {
        s1b.lock().unwrap().push(format!("trace {}", sql.unwrap().to_str().unwrap()));
    })));
    exec(&mut l, db, "SELECT 2");
    assert_eq!(*seen.lock().unwrap(), vec!["profile SELECT 1".to_owned(), "trace SELECT 2".to_owned()]);
    l.sqlite3_trace(db, None);
    l.sqlite3_profile(db, None);
    exec(&mut l, db, "SELECT 3");
    assert_eq!(seen.lock().unwrap().len(), 2);
    // the pages a vacuum frees
    assert_eq!(
        l.sqlite3_autovacuum_pages(
            db,
            Some(Box::new(move |_l: &mut Library, schema: Option<&CStr>, _n: u32, free: u32, _page: u32| {
                s3.lock().unwrap().push(format!("autovacuum {}", schema.unwrap().to_str().unwrap()));
                free
            }))
        ),
        Ok(())
    );
    exec(&mut l, db, "PRAGMA auto_vacuum = FULL; VACUUM; CREATE TABLE t(x); INSERT INTO t VALUES (zeroblob(50000)); DELETE FROM t");
    assert!(seen.lock().unwrap().iter().any(|s| s == "autovacuum main"));
    // a collation found when needed (UTF-16 name)
    let made = Arc::new(Mutex::new(0));
    let m = made.clone();
    assert_eq!(
        l.sqlite3_collation_needed16(
            db,
            Some(Box::new(move |l: &mut Library, db: Option<Handle<sqlite3>>, _enc: i32, name: Option<&[u16]>| {
                assert_eq!(name.unwrap(), u16s("rev").as_slice());
                *m.lock().unwrap() += 1;
                let mut zname = u16s("rev");
                zname.push(0);
                let rc = l.sqlite3_create_collation16(
                    db.unwrap(),
                    Some(&zname),
                    TextEncoding::SQLITE_UTF8,
                    Some(Box::new(|_l: &mut Library, a: &[u8], b: &[u8]| b.cmp(a) as i32)),
                );
                assert_eq!(rc, Ok(()));
            }))
        ),
        Ok(())
    );
    assert_eq!(one(&mut l, db, "SELECT group_concat(x, '') FROM (SELECT x FROM (SELECT 'a' x UNION SELECT 'c' UNION SELECT 'b') ORDER BY x COLLATE rev)").as_deref(), Some("cba"));
    assert_eq!(*made.lock().unwrap(), 1);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

// ---- statements

#[test]
fn statements_and_bindings() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a INTEGER, b TEXT, c BLOB)");
    let ins = l.sqlite3_prepare(db, Some(b"INSERT INTO t VALUES (?1, ?2, ?3)")).unwrap().0.unwrap();
    assert_eq!(l.sqlite3_expired(ins), 0);
    assert_eq!(l.sqlite3_stmt_busy(ins), 0);
    assert_eq!(l.sqlite3_bind_int(ins, 1, 1), Ok(()));
    assert_eq!(l.sqlite3_bind_text16(ins, 2, Some(&u16ne("sixteen"))), Ok(()));
    assert_eq!(l.sqlite3_bind_blob64(ins, 3, Some(b"\x01\x02")), Ok(()));
    assert_eq!(l.sqlite3_step(ins), Ok(Step::Done));
    assert_eq!(l.sqlite3_reset(ins), Ok(()));
    assert_eq!(l.sqlite3_clear_bindings(ins), Ok(()));
    assert_eq!(l.sqlite3_bind_int(ins, 1, 2), Ok(()));
    assert_eq!(l.sqlite3_bind_text64(ins, 2, Some(b"t64"), TextEncoding::SQLITE_UTF8), Ok(()));
    assert_eq!(l.sqlite3_bind_zeroblob(ins, 3, 4), Ok(()));
    assert_eq!(l.sqlite3_step(ins), Ok(Step::Done));
    assert_eq!(l.sqlite3_reset(ins), Ok(()));
    assert_eq!(l.sqlite3_bind_int(ins, 1, 3), Ok(()));
    assert_eq!(l.sqlite3_bind_zeroblob64(ins, 3, 2), Ok(()));
    assert_eq!(l.sqlite3_step(ins), Ok(Step::Done));
    assert_eq!(l.sqlite3_stmt_status(ins, StmtStatus::SQLITE_STMTSTATUS_RUN, 0), 3);
    // a value bound from another statement's column, and bindings moved
    let src = prepare(&mut l, db, "SELECT 'moved'");
    assert_eq!(l.sqlite3_step(src), Ok(Step::Row));
    let v = l.sqlite3_column_value(src, 0).unwrap();
    assert_eq!(l.sqlite3_reset(ins), Ok(()));
    assert_eq!(l.sqlite3_clear_bindings(ins), Ok(()));
    assert_eq!(l.sqlite3_bind_int(ins, 1, 4), Ok(()));
    assert_eq!(l.sqlite3_bind_value(ins, 2, v), Ok(()));
    let ins2 = prepare(&mut l, db, "INSERT INTO t VALUES (?1, ?2, ?3)");
    assert_eq!(l.sqlite3_transfer_bindings(ins, ins2), Ok(()));
    assert_eq!(l.sqlite3_step(ins2), Ok(Step::Done));
    assert_eq!(l.sqlite3_finalize(src), Ok(()));
    assert_eq!(l.sqlite3_finalize(ins), Ok(()));
    assert_eq!(l.sqlite3_finalize(ins2), Ok(()));
    // UTF-16 SQL, its tail
    let sql16 = u16ne("SELECT a, b, c FROM t ORDER BY a; SELECT 2");
    let (s, tail) = l.sqlite3_prepare16(db, Some(&sql16)).unwrap();
    assert_eq!(tail, &u16ne(" SELECT 2")[..]);
    let q = s.unwrap();
    assert_eq!(l.sqlite3_step(q), Ok(Step::Row));
    assert_eq!(l.sqlite3_stmt_busy(q), 1);
    assert_eq!(l.sqlite3_data_count(q), 3);
    assert_eq!(l.sqlite3_column_text(q, 1), Some(c"sixteen"));
    assert_eq!(l.sqlite3_column_bytes16(q, 1), 14);
    assert_eq!(l.sqlite3_column_database_name(q, 0), Some(c"main"));
    assert_eq!(l.sqlite3_column_table_name(q, 1), Some(c"t"));
    assert_eq!(l.sqlite3_column_origin_name(q, 2), Some(c"c"));
    assert_eq!(l.sqlite3_column_decltype(q, 0), Some(c"INTEGER"));
    assert_eq!(l.sqlite3_column_database_name16(q, 0), Some(u16s("main")));
    assert_eq!(l.sqlite3_column_table_name16(q, 1), Some(u16s("t")));
    assert_eq!(l.sqlite3_column_origin_name16(q, 2), Some(u16s("c")));
    assert_eq!(l.sqlite3_column_decltype16(q, 1), Some(u16s("TEXT")));
    assert_eq!(l.sqlite3_column_name16(q, 2), Some(u16s("c")));
    let v = l.sqlite3_column_value(q, 2).unwrap();
    assert_eq!(l.sqlite3_value_type(v), Datatype::SQLITE_BLOB);
    let rows: Vec<(i64, Option<String>, usize)> = std::iter::once((1, Some("sixteen".to_owned()), 2))
        .chain(std::iter::from_fn(|| {
            (l.sqlite3_step(q) == Ok(Step::Row)).then(|| {
                (l.sqlite3_column_int64(q, 0), l.sqlite3_column_text(q, 1).map(|t| t.to_str().unwrap().to_owned()), l.sqlite3_column_bytes(q, 2) as usize)
            })
        }))
        .collect();
    // (a reset keeps the bindings: row 3's b is row 2's)
    assert_eq!(rows, vec![(1, Some("sixteen".into()), 2), (2, Some("t64".into()), 4), (3, Some("t64".into()), 2), (4, Some("moved".into()), 0)]);
    assert_eq!(l.sqlite3_finalize(q), Ok(()));
    let s = l.sqlite3_prepare16_v3(db, Some(&u16ne("SELECT count(*) FROM t")), PrepareFlags::SQLITE_PREPARE_PERSISTENT).unwrap().0;
    assert_eq!(l.sqlite3_step(s.unwrap()), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int(s.unwrap(), 0), 4);
    // EXPLAIN, set and read
    assert_eq!(l.sqlite3_stmt_isexplain(s.unwrap()), 0);
    assert_eq!(l.sqlite3_reset(s.unwrap()), Ok(()));
    assert_eq!(l.sqlite3_stmt_explain(s.unwrap(), 2), Ok(()));
    assert_eq!(l.sqlite3_stmt_isexplain(s.unwrap()), 2);
    assert_eq!(l.sqlite3_stmt_explain(s.unwrap(), 0), Ok(()));
    // the normalized SQL: with SQLITE_ENABLE_NORMALIZE only
    let normalize = l.sqlite3_compileoption_used(c"ENABLE_NORMALIZE") != 0;
    assert_eq!(l.sqlite3_normalized_sql(s.unwrap()).is_some(), normalize);
    assert_eq!(l.sqlite3_finalize(s.unwrap()), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

// ---- functions: their results, their arguments

#[test]
fn function_results() {
    let mut l = Library::new();
    let db = open(&mut l);
    let flags = SQLITE_UTF8 | SQLITE_RESULT_SUBTYPE;
    let rc = l.sqlite3_create_function(
        db,
        c"r",
        -1,
        FunctionFlags(flags),
        Some(Box::new(move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            assert!(l.sqlite3_user_data(ctx.unwrap()).is_none());
            assert_eq!(l.sqlite3_context_db_handle(ctx.unwrap()), Some(db));
            match l.sqlite3_value_int(args[0]) {
                0 => l.sqlite3_result_null(ctx.unwrap()),
                1 => l.sqlite3_result_blob(ctx.unwrap(), Some(b"ab")),
                2 => l.sqlite3_result_blob64(ctx.unwrap(), Some(b"abc")),
                3 => l.sqlite3_result_error(ctx.unwrap(), Some(b"bad")),
                4 => l.sqlite3_result_error16(ctx.unwrap(), Some(&u16ne("bad16"))),
                5 => l.sqlite3_result_error_code(ctx.unwrap(), SQLITE_CONSTRAINT_CHECK),
                6 => l.sqlite3_result_error_nomem(ctx.unwrap()),
                7 => l.sqlite3_result_error_toobig(ctx.unwrap()),
                8 => l.sqlite3_result_text16(ctx.unwrap(), Some(&u16ne("t16"))),
                9 => l.sqlite3_result_text16be(ctx.unwrap(), Some(&u16be("be"))),
                10 => l.sqlite3_result_text16le(ctx.unwrap(), Some(&u16le("le"))),
                11 => l.sqlite3_result_text64(ctx.unwrap(), Some(b"t64"), TextEncoding::SQLITE_UTF8),
                12 => l.sqlite3_result_value(ctx.unwrap(), args[1]),
                13 => l.sqlite3_result_zeroblob(ctx.unwrap(), 3),
                14 => assert_eq!(l.sqlite3_result_zeroblob64(ctx.unwrap(), 4), Ok(())),
                15 => {
                    l.sqlite3_result_int64(ctx.unwrap(), 7);
                    l.sqlite3_result_subtype(ctx.unwrap(), 74);
                }
                16 => {
                    let s = l.sqlite3_str_new(None).unwrap();
                    l.sqlite3_str_appendall(s, c"from ");
                    l.sqlite3_str_appendchar(s, 3, b'x' as i8);
                    l.sqlite3_result_str(ctx.unwrap(), s, StrResult::SQLITE_FINISH);
                }
                17 => l.sqlite3_result_pointer(ctx.unwrap(), Some(Box::new(5u8)), c"five"),
                _ => unreachable!(),
            }
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let rc = l.sqlite3_create_function(
        db,
        c"sub",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_SUBTYPE,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let five = l.sqlite3_value_pointer(args[0], c"five").and_then(|v| v.downcast_ref::<u8>().copied());
            let st = l.sqlite3_value_subtype(args[0]) as i64;
            l.sqlite3_result_int64(ctx.unwrap(), five.map_or(st, |f| f as i64 * 1000));
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let res = |l: &mut Library, k: i32| -> (i32, Datatype, Option<Vec<u8>>) {
        let s = prepare(l, db, &format!("SELECT r({k}, 'x')"));
        let rc = match l.sqlite3_step(s) {
            Ok(Step::Row) => ROW,
            Ok(Step::Done) => DONE,
            Err(e) => e.code,
        };
        let out = if rc == ROW {
            (rc, l.sqlite3_column_type(s, 0), l.sqlite3_column_blob(s, 0).map(|b| b.to_vec()))
        } else {
            (rc, Datatype(0), l.sqlite3_errmsg(db).map(|m| m.to_bytes().to_vec()))
        };
        let _ = l.sqlite3_finalize(s);
        out
    };
    assert_eq!(res(&mut l, 0), (ROW, Datatype::SQLITE_NULL, None));
    assert_eq!(res(&mut l, 1), (ROW, Datatype::SQLITE_BLOB, Some(b"ab".to_vec())));
    assert_eq!(res(&mut l, 2), (ROW, Datatype::SQLITE_BLOB, Some(b"abc".to_vec())));
    assert_eq!(res(&mut l, 3), (SQLITE_ERROR, Datatype(0), Some(b"bad".to_vec())));
    assert_eq!(res(&mut l, 4), (SQLITE_ERROR, Datatype(0), Some(b"bad16".to_vec())));
    assert_eq!(res(&mut l, 5).0, SQLITE_CONSTRAINT);
    assert_eq!(l.sqlite3_extended_errcode(db), ResultCode::SQLITE_CONSTRAINT_CHECK);
    assert_eq!(res(&mut l, 6).0, SQLITE_NOMEM);
    assert_eq!(res(&mut l, 7).0, SQLITE_TOOBIG);
    assert_eq!(res(&mut l, 8), (ROW, Datatype::SQLITE_TEXT, Some(b"t16".to_vec())));
    assert_eq!(res(&mut l, 9), (ROW, Datatype::SQLITE_TEXT, Some(b"be".to_vec())));
    assert_eq!(res(&mut l, 10), (ROW, Datatype::SQLITE_TEXT, Some(b"le".to_vec())));
    assert_eq!(res(&mut l, 11), (ROW, Datatype::SQLITE_TEXT, Some(b"t64".to_vec())));
    assert_eq!(res(&mut l, 12), (ROW, Datatype::SQLITE_TEXT, Some(b"x".to_vec())));
    assert_eq!(res(&mut l, 13), (ROW, Datatype::SQLITE_BLOB, Some(vec![0; 3])));
    assert_eq!(res(&mut l, 14), (ROW, Datatype::SQLITE_BLOB, Some(vec![0; 4])));
    assert_eq!(res(&mut l, 16), (ROW, Datatype::SQLITE_TEXT, Some(b"from xxx".to_vec())));
    assert_eq!(one(&mut l, db, "SELECT sub(r(15, 0))").as_deref(), Some("74"));
    assert_eq!(one(&mut l, db, "SELECT sub(r(17, 0))").as_deref(), Some("5000"));
    // the legacy entry points: an aggregate counting its steps, a UTF-16 name
    let rc = l.sqlite3_create_function(
        db,
        c"steps",
        1,
        FunctionFlags::SQLITE_UTF8,
        None,
        Some(Box::new(|_l: &mut Library, _ctx: Option<Handle<sqlite3_context>>, _args: &[Handle<sqlite3_value>]| {})),
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>| {
            let n = l.sqlite3_aggregate_count(ctx.unwrap());
            l.sqlite3_result_int(ctx.unwrap(), n);
        })),
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one(&mut l, db, "SELECT steps(x) FROM (SELECT 1 x UNION ALL SELECT 2 UNION ALL SELECT 3)").as_deref(), Some("3"));
    let mut name = u16s("twice");
    name.push(0);
    let rc = l.sqlite3_create_function16(
        db,
        Some(&name),
        1,
        FunctionFlags::SQLITE_UTF16,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let v = l.sqlite3_value_int64(args[0]);
            l.sqlite3_result_int64(ctx.unwrap(), 2 * v);
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one(&mut l, db, "SELECT twice(21)").as_deref(), Some("42"));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn function_arguments() {
    let mut l = Library::new();
    let db = open(&mut l);
    let seen: Arc<Mutex<Vec<String>>> = Default::default();
    let s = seen.clone();
    let rc = l.sqlite3_create_function(
        db,
        c"v",
        1,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let v = args[0];
            let d = l.sqlite3_value_dup(v).unwrap();
            let blob = l.sqlite3_value_blob(d).map(|b| b.to_vec());
            l.sqlite3_value_free(d);
            let rec = format!(
                "type {} bytes {} enc {} bind {} nochange {} blob {:?}",
                l.sqlite3_value_type(v),
                l.sqlite3_value_bytes(v),
                l.sqlite3_value_encoding(v),
                l.sqlite3_value_frombind(v),
                l.sqlite3_value_nochange(v),
                blob
            );
            let t16 = (l.sqlite3_value_text16(v), l.sqlite3_value_text16le(v), l.sqlite3_value_text16be(v));
            let rec = format!("{rec} t16 {} bytes16 {} numeric {}", t16.0 == t16.1 && t16.1.as_ref().map(|t| t.len()) == t16.2.as_ref().map(|t| t.len()), l.sqlite3_value_bytes16(v), l.sqlite3_value_numeric_type(v));
            s.lock().unwrap().push(rec);
            l.sqlite3_result_null(ctx.unwrap());
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let st = prepare(&mut l, db, "SELECT v('12'), v(?1)");
    assert_eq!(l.sqlite3_bind_text(st, 1, Some(b"ab")), Ok(()));
    assert_eq!(l.sqlite3_step(st), Ok(Step::Row));
    assert_eq!(l.sqlite3_finalize(st), Ok(()));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "type SQLITE_TEXT bytes 2 enc SQLITE_UTF8 bind 0 nochange 0 blob Some([49, 50]) t16 true bytes16 4 numeric SQLITE_INTEGER".to_owned(),
            "type SQLITE_TEXT bytes 2 enc SQLITE_UTF8 bind 1 nochange 0 blob Some([97, 98]) t16 true bytes16 4 numeric SQLITE_TEXT".to_owned(),
        ]
    );
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn dynamic_strings() {
    let mut l = Library::new();
    let s = l.sqlite3_str_new(None).unwrap();
    l.sqlite3_str_appendall(s, c"abcdef");
    l.sqlite3_str_appendchar(s, 2, b'!' as i8);
    assert_eq!(l.sqlite3_str_value(s), Some(c"abcdef!!"));
    l.sqlite3_str_truncate(s, 3);
    assert_eq!(l.sqlite3_str_value(s), Some(c"abc"));
    assert_eq!(l.sqlite3_str_errcode(s), OK);
    l.sqlite3_str_reset(s);
    assert_eq!(l.sqlite3_str_length(s), 0);
    l.sqlite3_str_free(s);
}

// ---- WAL, snapshots, shared cache, backup, blobs

#[test]
fn wal_and_snapshots() {
    let dir = temp_dir("wal");
    let path = dir.join("w.db");
    let mut l = Library::new();
    let db = open_file(&mut l, &path);
    assert_eq!(one(&mut l, db, "PRAGMA journal_mode = WAL").as_deref(), Some("wal"));
    let frames = Arc::new(Mutex::new(Vec::new()));
    let f = frames.clone();
    l.sqlite3_wal_hook(
        db,
        Some(Box::new(move |_l: &mut Library, _db: Option<Handle<sqlite3>>, name: Option<&CStr>, n: i32| {
            f.lock().unwrap().push((name.unwrap().to_str().unwrap().to_owned(), n));
            OK
        })),
    );
    exec(&mut l, db, "CREATE TABLE t(x); INSERT INTO t VALUES (1)");
    assert!(frames.lock().unwrap().iter().all(|(n, f)| n == "main" && *f > 0));
    assert_eq!(frames.lock().unwrap().len(), 2);
    assert_eq!(l.sqlite3_wal_autocheckpoint(db, 100), Ok(()));
    let (log, ckpt) = l.sqlite3_wal_checkpoint_v2(db, None, CheckpointMode::SQLITE_CHECKPOINT_PASSIVE).unwrap();
    assert!(log > 0 && ckpt == log);
    assert_eq!(l.sqlite3_wal_checkpoint(db, Some("main")), Ok(()));
    // a snapshot: a reader's view of the database, opened again later (of
    // a WAL with frames: one checkpointed empty has none to keep)
    exec(&mut l, db, "INSERT INTO t VALUES (1)");
    let r = open_file(&mut l, &path);
    exec(&mut l, r, "BEGIN; SELECT * FROM t");
    let snap = l.sqlite3_snapshot_get(r, c"main").unwrap();
    assert_eq!(l.sqlite3_snapshot_cmp(snap, snap), 0);
    exec(&mut l, r, "COMMIT");
    exec(&mut l, db, "INSERT INTO t VALUES (2)");
    exec(&mut l, r, "BEGIN");
    assert_eq!(l.sqlite3_snapshot_open(r, c"main", snap), Ok(()));
    assert_eq!(one(&mut l, r, "SELECT count(*) FROM t").as_deref(), Some("2"));
    exec(&mut l, r, "COMMIT");
    assert_eq!(one(&mut l, r, "SELECT count(*) FROM t").as_deref(), Some("3"));
    l.sqlite3_snapshot_free(snap);
    assert_eq!(l.sqlite3_snapshot_recover(r, c"main"), Ok(()));
    assert_eq!(l.sqlite3_close(r), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn shared_cache_unlock_notify() {
    let dir = temp_dir("shared");
    let path = CString::new(dir.join("s.db").to_str().unwrap()).unwrap();
    let mut l = Library::new();
    let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_SHAREDCACHE;
    let a = l.sqlite3_open_v2(&path, OpenFlags(flags), None).unwrap();
    let b = l.sqlite3_open_v2(&path, OpenFlags(flags), None).unwrap();
    exec(&mut l, a, "CREATE TABLE t(x); BEGIN; INSERT INTO t VALUES (1)");
    let s = prepare(&mut l, b, "SELECT * FROM t");
    assert_eq!(l.sqlite3_step(s).map_err(|e| e.code), Err(SQLITE_LOCKED));
    assert_eq!(l.sqlite3_extended_errcode(b), ResultCode::SQLITE_LOCKED_SHAREDCACHE);
    assert_eq!(l.sqlite3_finalize(s).map_err(|e| e.code), Err(SQLITE_LOCKED));
    let notified = Arc::new(Mutex::new(false));
    let n = notified.clone();
    assert_eq!(l.sqlite3_unlock_notify(b, Some(Box::new(move |_l: &mut Library| *n.lock().unwrap() = true))), Ok(()));
    assert!(!*notified.lock().unwrap());
    exec(&mut l, a, "COMMIT");
    assert!(*notified.lock().unwrap());
    assert_eq!(one(&mut l, b, "SELECT count(*) FROM t").as_deref(), Some("1"));
    assert_eq!(l.sqlite3_close(a), Ok(()));
    assert_eq!(l.sqlite3_close(b), Ok(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn backup_and_blobs() {
    let mut l = Library::new();
    let src = open(&mut l);
    exec(&mut l, src, "CREATE TABLE t(id INTEGER PRIMARY KEY, b BLOB); INSERT INTO t VALUES (1, x'0102'), (2, x'0304'), (3, zeroblob(20000))");
    let dst = open(&mut l);
    let bk = l.sqlite3_backup_init(dst, c"main", src, c"main");
    assert!(bk.is_some());
    assert_eq!(l.sqlite3_backup_step(bk.unwrap(), 1), Ok(BackupStep::More));
    let total = l.sqlite3_backup_pagecount(bk.unwrap());
    assert!(total > 1);
    assert_eq!(l.sqlite3_backup_remaining(bk.unwrap()), total - 1);
    assert_eq!(l.sqlite3_backup_step(bk.unwrap(), -1), Ok(BackupStep::Done));
    assert_eq!(l.sqlite3_backup_remaining(bk.unwrap()), 0);
    assert_eq!(l.sqlite3_backup_finish(bk.unwrap()), Ok(()));
    assert_eq!(one(&mut l, dst, "SELECT count(*) FROM t").as_deref(), Some("3"));
    // a blob moved to another row
    let blob = l.sqlite3_blob_open(dst, c"main", c"t", c"b", 1, 0).unwrap();
    let mut buf = [0u8; 2];
    assert_eq!(l.sqlite3_blob_read(blob, &mut buf, 0), Ok(()));
    assert_eq!(buf, [1, 2]);
    assert_eq!(l.sqlite3_blob_reopen(blob, 2), Ok(()));
    assert_eq!(l.sqlite3_blob_read(blob, &mut buf, 0), Ok(()));
    assert_eq!(buf, [3, 4]);
    assert_eq!(l.sqlite3_blob_reopen(blob, 99).map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(l.sqlite3_blob_close(blob), Ok(()));
    assert_eq!(l.sqlite3_close(dst), Ok(()));
    assert_eq!(l.sqlite3_close(src), Ok(()));
}

// ---- the pre-update hook's functions

#[test]
fn preupdate_values() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(id INTEGER PRIMARY KEY, v); INSERT INTO t VALUES (1, 'old')");
    let seen: Arc<Mutex<Vec<String>>> = Default::default();
    let s = seen.clone();
    l.sqlite3_preupdate_hook(
        db,
        Some(Box::new(move |l: &mut Library, db: Option<Handle<sqlite3>>, op: i32, _db: Option<&CStr>, _t: Option<&CStr>, _k1: i64, _k2: i64| {
            let db = db.unwrap();
            let old = if op != SQLITE_INSERT { l.sqlite3_preupdate_old(db, 1).unwrap() } else { None };
            let new = if op != SQLITE_DELETE { l.sqlite3_preupdate_new(db, 1).unwrap() } else { None };
            let text = |l: &mut Library, v: Option<Handle<sqlite3_value>>| v.and_then(|v| l.sqlite3_value_text(v).map(|t| t.to_str().unwrap().to_owned()));
            let (old, new) = (text(l, old), text(l, new));
            s.lock().unwrap().push(format!(
                "{op} {old:?} {new:?} depth {} blobwrite {}",
                l.sqlite3_preupdate_depth(db),
                l.sqlite3_preupdate_blobwrite(db)
            ));
        })),
    );
    exec(&mut l, db, "UPDATE t SET v = 'new'; INSERT INTO t VALUES (2, 'two'); DELETE FROM t WHERE id = 1");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            format!("{SQLITE_UPDATE} Some(\"old\") Some(\"new\") depth 0 blobwrite -1"),
            format!("{SQLITE_INSERT} None Some(\"two\") depth 0 blobwrite -1"),
            format!("{SQLITE_DELETE} Some(\"new\") None depth 0 blobwrite -1"),
        ]
    );
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

// ---- the virtual table functions, from a module's closures

#[test]
fn virtual_table_functions() {
    let mut l = Library::new();
    let db = open(&mut l);
    let seen: Arc<Mutex<Vec<String>>> = Default::default();
    let cursors: Arc<Mutex<std::collections::HashMap<Handle<sqlite3_vtab_cursor>, (Vec<i64>, usize)>>> = Default::default();
    let (s1, s2, s3, s4) = (seen.clone(), seen.clone(), seen.clone(), seen.clone());
    let (c1, c2, c3, c4, c5, c6, c7) = (cursors.clone(), cursors.clone(), cursors.clone(), cursors.clone(), cursors.clone(), cursors.clone(), cursors.clone());
    let connect = |l: &mut Library, db: Option<Handle<sqlite3>>, _a: &[Option<&CStr>], vt: &mut Option<Handle<sqlite3_vtab>>, _e: &mut Option<CString>| {
        assert_eq!(l.sqlite3_declare_vtab(db.unwrap(), c"CREATE TABLE x(v INTEGER PRIMARY KEY, w TEXT)"), Ok(()));
        *vt = l.alloc_record::<sqlite3_vtab>();
        OK
    };
    let module = sqlite3_module {
        iVersion: 1,
        xCreate: Some(Arc::new(connect)),
        xConnect: Some(Arc::new(connect)),
        xBestIndex: Some(Arc::new(move |l: &mut Library, _vt: Option<Handle<sqlite3_vtab>>, info: Option<Handle<sqlite3_index_info>>| {
            let info = info.unwrap();
            let (n, cons) = {
                let v = l.view(info);
                (v.nConstraint(), v.aConstraint())
            };
            let mut argv = 0;
            for i in 0..n {
                let c: Handle<sqlite3_index_constraint> = l.element(cons.unwrap(), i as usize);
                let (usable, op) = {
                    let v = l.view(c);
                    (v.usable(), v.op())
                };
                if usable == 0 || op != SQLITE_INDEX_CONSTRAINT_EQ as u8 {
                    continue;
                }
                let coll = l.sqlite3_vtab_collation(info, i).map(|c| c.to_str().unwrap().to_owned());
                let is_in = l.sqlite3_vtab_in(info, i, 1);
                let rhs = l.sqlite3_vtab_rhs_value(info, i).unwrap().map(|v| l.sqlite3_value_int64(v));
                s1.lock().unwrap().push(format!("best {coll:?} in {is_in} rhs {rhs:?} distinct {}", l.sqlite3_vtab_distinct(info)));
                let u = l.view(info).aConstraintUsage();
                let u: Handle<sqlite3_index_constraint_usage> = l.element(u.unwrap(), i as usize);
                argv += 1;
                l.view_mut(u).set_argvIndex(argv);
                l.view_mut(info).set_idxNum(is_in);
            }
            OK
        })),
        xDisconnect: Some(Arc::new(|l: &mut Library, vt: Option<Handle<sqlite3_vtab>>| {
            l.free_record(vt.unwrap());
            OK
        })),
        xDestroy: Some(Arc::new(|l: &mut Library, vt: Option<Handle<sqlite3_vtab>>| {
            l.free_record(vt.unwrap());
            OK
        })),
        xOpen: Some(Arc::new(move |l: &mut Library, _vt: Option<Handle<sqlite3_vtab>>, cur: &mut Option<Handle<sqlite3_vtab_cursor>>| {
            *cur = l.alloc_record::<sqlite3_vtab_cursor>();
            c1.lock().unwrap().insert(cur.unwrap(), (Vec::new(), 0));
            OK
        })),
        xClose: Some(Arc::new(move |l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>| {
            c2.lock().unwrap().remove(&cur.unwrap());
            l.free_record(cur.unwrap());
            OK
        })),
        xFilter: Some(Arc::new(move |l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>, idx: i32, _s: Option<&CStr>, argv: &[Handle<sqlite3_value>]| {
            let rows = if argv.is_empty() {
                vec![1, 2, 3]
            } else if idx == 1 {
                // IN (...): every value, one at a time
                let mut out = Vec::new();
                let mut v = l.sqlite3_vtab_in_first(argv[0]).unwrap();
                while let Some(x) = v {
                    out.push(l.sqlite3_value_int64(x));
                    v = l.sqlite3_vtab_in_next(argv[0]).unwrap();
                }
                out.sort();
                out
            } else {
                vec![l.sqlite3_value_int64(argv[0])]
            };
            *c3.lock().unwrap().get_mut(&cur.unwrap()).unwrap() = (rows, 0);
            OK
        })),
        xNext: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>| {
            c4.lock().unwrap().get_mut(&cur.unwrap()).unwrap().1 += 1;
            OK
        })),
        xEof: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>| {
            let g = c5.lock().unwrap();
            let (rows, i) = &g[&cur.unwrap()];
            (*i >= rows.len()) as i32
        })),
        xColumn: Some(Arc::new(move |l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>, ctx: Option<Handle<sqlite3_context>>, col: i32| {
            let v = {
                let g = c6.lock().unwrap();
                let (rows, i) = &g[&cur.unwrap()];
                rows[*i]
            };
            if col == 1 && l.sqlite3_vtab_nochange(ctx.unwrap()) != 0 {
                s2.lock().unwrap().push("nochange".into());
                return OK;
            }
            if col == 0 {
                l.sqlite3_result_int64(ctx.unwrap(), v);
            } else {
                l.sqlite3_result_text(ctx.unwrap(), Some(format!("w{v}").as_bytes()));
            }
            OK
        })),
        xRowid: Some(Arc::new(move |_l: &mut Library, cur: Option<Handle<sqlite3_vtab_cursor>>, rowid: &mut i64| {
            let g = c7.lock().unwrap();
            let (rows, i) = &g[&cur.unwrap()];
            *rowid = rows[*i];
            OK
        })),
        xUpdate: Some(Arc::new(move |l: &mut Library, vt: Option<Handle<sqlite3_vtab>>, argv: &[Handle<sqlite3_value>], _rowid: &mut i64| {
            let _ = vt;
            let conflict = l.sqlite3_vtab_on_conflict(db);
            let nochange = if argv.len() > 3 { l.sqlite3_value_nochange(argv[3]) } else { 0 };
            s3.lock().unwrap().push(format!("update {} {nochange} conflict {conflict}", argv.len()));
            OK
        })),
        ..Default::default()
    };
    let _ = &s4;
    assert_eq!(l.sqlite3_create_module_v2(db, c"vals", module), Ok(()));
    exec(&mut l, db, "CREATE VIRTUAL TABLE v USING vals");
    assert_eq!(one(&mut l, db, "SELECT group_concat(v) FROM v WHERE v IN (3, 1)").as_deref(), Some("1,3"));
    assert_eq!(one(&mut l, db, "SELECT w FROM v WHERE v = 2").as_deref(), Some("w2"));
    exec(&mut l, db, "UPDATE v SET v = 5 WHERE v = 2; INSERT INTO v(v, w) VALUES (10, 'a'); INSERT OR IGNORE INTO v(v, w) VALUES (11, 'b'); INSERT OR REPLACE INTO v(v, w) VALUES (12, 'c')");
    let s = seen.lock().unwrap().clone();
    assert!(s.contains(&"best Some(\"BINARY\") in 1 rhs None distinct 0".to_owned()), "{s:?}");
    assert!(s.contains(&"best Some(\"BINARY\") in 0 rhs Some(2) distinct 0".to_owned()), "{s:?}");
    assert!(s.contains(&"nochange".to_owned()), "{s:?}");
    assert!(s.contains(&"update 4 1 conflict SQLITE_ABORT".to_owned()), "{s:?}");
    assert!(s.contains(&"update 4 0 conflict SQLITE_ABORT".to_owned()), "{s:?}");
    assert!(s.contains(&"update 4 0 conflict SQLITE_IGNORE".to_owned()), "{s:?}");
    assert!(s.contains(&"update 4 0 conflict SQLITE_REPLACE".to_owned()), "{s:?}");
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

// ---- sessions, changesets, rebasing, change groups

fn changeset_of(l: &mut Library, db: Handle<sqlite3>, sql: &str) -> Vec<u8> {
    let s = l.sqlite3session_create(db, c"main").unwrap();
    assert_eq!(l.sqlite3session_attach(s, None), Ok(()));
    exec(l, db, sql);
    let cs = l.sqlite3session_changeset(s).unwrap();
    l.sqlite3session_delete(s);
    cs.unwrap()
}

/// A reader of `data` in pieces (a stream's xInput).
fn input(data: Vec<u8>) -> Option<Box<dyn Fn(&mut Library, &mut [u8], &mut i32) -> i32 + Send + Sync>> {
    let at = AtomicUsize::new(0);
    Some(Box::new(move |_l: &mut Library, buf: &mut [u8], n: &mut i32| {
        let pos = at.load(Ordering::SeqCst);
        let k = (*n as usize).min(data.len() - pos).min(7);
        buf[..k].copy_from_slice(&data[pos..pos + k]);
        at.store(pos + k, Ordering::SeqCst);
        *n = k as i32;
        OK
    }))
}

/// A writer into `out` (a stream's xOutput).
fn output(out: &Arc<Mutex<Vec<u8>>>) -> Option<Box<dyn Fn(&mut Library, &[u8]) -> i32 + Send + Sync>> {
    let out = out.clone();
    Some(Box::new(move |_l: &mut Library, b: &[u8]| {
        out.lock().unwrap().extend_from_slice(b);
        OK
    }))
}

fn rows(l: &mut Library, db: Handle<sqlite3>) -> String {
    one(l, db, "SELECT group_concat(id || '=' || v, ',') FROM (SELECT * FROM t ORDER BY id)").unwrap_or_default()
}

#[test]
fn sessions_and_changesets() {
    let mut l = Library::new();
    let db = open(&mut l);
    let schema = "CREATE TABLE t(id INTEGER PRIMARY KEY, v)";
    exec(&mut l, db, &format!("{schema}; INSERT INTO t VALUES (1, 'a')"));
    let s = l.sqlite3session_create(db, c"main").unwrap();
    // (the size is kept only when asked for, before a table is attached)
    let mut on = 1i32.to_ne_bytes();
    assert_eq!(l.sqlite3session_object_config(s, SessionObjectConfig::SQLITE_SESSION_OBJCONFIG_SIZE, &mut on), Ok(()));
    assert_eq!(l.sqlite3session_attach(s, Some("t")), Ok(()));
    assert_eq!(l.sqlite3session_enable(s, -1), 1);
    assert_eq!(l.sqlite3session_indirect(s, -1), 0);
    exec(&mut l, db, "INSERT INTO t VALUES (2, 'b'); UPDATE t SET v = 'c' WHERE id = 1");
    assert!(l.sqlite3session_changeset_size(s) > 0);
    assert!(l.sqlite3session_memory_used(s) > 0);
    let cs = l.sqlite3session_changeset(s).unwrap().unwrap();
    assert_eq!(l.sqlite3session_changeset_size(s), cs.len() as i64);
    let ps = l.sqlite3session_patchset(s).unwrap().unwrap();
    let streamed = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(l.sqlite3session_patchset_strm(s, output(&streamed)), Ok(()));
    assert_eq!(*streamed.lock().unwrap(), ps);
    assert_eq!(l.sqlite3session_enable(s, 0), 0);
    l.sqlite3session_delete(s);
    // a diff against another database
    exec(&mut l, db, &format!("ATTACH ':memory:' AS aux; {} ; INSERT INTO aux.t VALUES (1, 'z')", schema.replace("TABLE t", "TABLE aux.t")));
    let s = l.sqlite3session_create(db, c"main").unwrap();
    assert_eq!(l.sqlite3session_attach(s, Some("t")), Ok(()));
    assert_eq!(l.sqlite3session_diff(s, c"aux", c"t"), Ok(()));
    let d = l.sqlite3session_changeset(s).unwrap();
    assert!(!d.unwrap().is_empty());
    l.sqlite3session_delete(s);
    // applied: to a copy as it was before, through each entry point
    let fresh = |l: &mut Library| {
        let t = open(l);
        exec(l, t, &format!("{schema}; INSERT INTO t VALUES (1, 'a')"));
        t
    };
    let t1 = fresh(&mut l);
    assert_eq!(l.sqlite3changeset_apply(t1, &mut cs.clone(), None, None), Ok(()));
    assert_eq!(rows(&mut l, t1), "1=c,2=b");
    let t2 = fresh(&mut l);
    let rebase = l
        .sqlite3changeset_apply_v2(
            t2,
            &mut cs.clone(),
            Some(Box::new(|_l: &mut Library, tab: Option<&CStr>| (tab == Some(c"t")) as i32)),
            None,
            ChangesetApplyFlags(0),
        )
        .unwrap();
    assert_eq!(rows(&mut l, t2), "1=c,2=b");
    let t3 = fresh(&mut l);
    let rc = l.sqlite3changeset_apply_v2_strm(t3, input(cs.clone()), None, None, ChangesetApplyFlags(0));
    assert!(rc.is_ok());
    assert_eq!(rows(&mut l, t3), "1=c,2=b");
    let t4 = fresh(&mut l);
    let ops = Arc::new(Mutex::new(Vec::new()));
    let o = ops.clone();
    let rc = l.sqlite3changeset_apply_v3(
        t4,
        &mut cs.clone(),
        Some(Box::new(move |l: &mut Library, it: Option<Handle<sqlite3_changeset_iter>>| {
            let (_tab, _ncol, op, _) = l.sqlite3changeset_op(it.unwrap()).unwrap();
            o.lock().unwrap().push(op);
            (op == SQLITE_INSERT) as i32
        })),
        None,
        ChangesetApplyFlags(0),
    );
    assert!(rc.is_ok());
    assert_eq!(rows(&mut l, t4), "1=a,2=b");
    let mut o = ops.lock().unwrap().clone();
    o.sort();
    assert_eq!(o, vec![SQLITE_INSERT, SQLITE_UPDATE]);
    let t5 = fresh(&mut l);
    let rc = l.sqlite3changeset_apply_v3_strm(t5, input(cs.clone()), None, None, ChangesetApplyFlags(0));
    assert!(rc.is_ok());
    assert_eq!(rows(&mut l, t5), "1=c,2=b");
    // a conflict: the row is there already
    let t6 = fresh(&mut l);
    exec(&mut l, t6, "INSERT INTO t VALUES (2, 'theirs')");
    let conflicts = Arc::new(Mutex::new(Vec::new()));
    let c = conflicts.clone();
    let rc = l.sqlite3changeset_apply(
        t6,
        &mut cs.clone(),
        None,
        Some(Box::new(move |l: &mut Library, kind: i32, it: Option<Handle<sqlite3_changeset_iter>>| {
            let it = it.unwrap();
            let v = l.sqlite3changeset_conflict(it, 1).unwrap();
            let theirs = l.sqlite3_value_text(v.unwrap()).map(|t| t.to_str().unwrap().to_owned());
            c.lock().unwrap().push((kind, theirs));
            SQLITE_CHANGESET_OMIT
        })),
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(*conflicts.lock().unwrap(), vec![(SQLITE_CHANGESET_CONFLICT, Some("theirs".to_owned()))]);
    // iterated: old values, foreign key conflicts (none outside a conflict handler's FOREIGN_KEY case)
    let it = l.sqlite3changeset_start_v2(&mut cs.clone(), ChangesetStartFlags::SQLITE_CHANGESETSTART_INVERT).unwrap();
    let mut olds = Vec::new();
    while l.sqlite3changeset_next(it) == Ok(Step::Row) {
        let (_tab, _ncol, op, _) = l.sqlite3changeset_op(it).unwrap();
        if op != SQLITE_INSERT {
            let v = l.sqlite3changeset_old(it, 1).unwrap();
            olds.push(l.sqlite3_value_text(v.unwrap()).map(|t| t.to_str().unwrap().to_owned()));
        }
    }
    olds.sort();
    assert_eq!(olds, vec![Some("b".to_owned()), Some("c".to_owned())]);
    assert_eq!(l.sqlite3changeset_fk_conflicts(it).map_err(|e| e.code), Err(SQLITE_MISUSE));
    assert_eq!(l.sqlite3changeset_finalize(it), Ok(()));
    for start in 0..2 {
        let it = if start == 0 {
            l.sqlite3changeset_start_strm(input(cs.clone()))
        } else {
            l.sqlite3changeset_start_v2_strm(input(cs.clone()), ChangesetStartFlags(0))
        }
        .unwrap();
        let mut k = 0;
        while l.sqlite3changeset_next(it) == Ok(Step::Row) {
            k += 1;
        }
        assert_eq!(k, 2);
        assert_eq!(l.sqlite3changeset_finalize(it), Ok(()));
    }
    // inverted and concatenated, streamed
    let inv = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(l.sqlite3changeset_invert_strm(input(cs.clone()), output(&inv)), Ok(()));
    let inv2 = l.sqlite3changeset_invert(&cs).unwrap();
    assert_eq!(*inv.lock().unwrap(), inv2.unwrap());
    let cs2 = changeset_of(&mut l, t1, "INSERT INTO t VALUES (3, 'd')");
    let both = l.sqlite3changeset_concat(&mut cs.clone(), &mut cs2.clone()).unwrap().unwrap();
    let streamed = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(l.sqlite3changeset_concat_strm(input(cs.clone()), input(cs2.clone()), output(&streamed)), Ok(()));
    assert_eq!(*streamed.lock().unwrap(), both);
    let t7 = fresh(&mut l);
    assert_eq!(l.sqlite3changeset_apply(t7, &mut both.clone(), None, None), Ok(()));
    assert_eq!(rows(&mut l, t7), "1=c,2=b,3=d");
    // rebased: a local change over a remote one that conflicted
    let r = l.sqlite3rebaser_create().unwrap();
    let rebase = rebase.unwrap_or_default();
    assert_eq!(l.sqlite3rebaser_configure(r, &rebase), Ok(()));
    let out = l.sqlite3rebaser_rebase(r, &cs2).unwrap().unwrap();
    let streamed = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(l.sqlite3rebaser_rebase_strm(r, input(cs2.clone()), output(&streamed)), Ok(()));
    assert_eq!(*streamed.lock().unwrap(), out);
    l.sqlite3rebaser_delete(r);
    // a change group: a schema, changesets added (streamed, by change), a
    // change made by hand
    let g = l.sqlite3changegroup_new().unwrap();
    assert_eq!(l.sqlite3changegroup_schema(g, db, c"main"), Ok(()));
    assert_eq!(l.sqlite3changegroup_add_strm(g, input(cs.clone())), Ok(()));
    let it = l.sqlite3changeset_start(&mut cs2.clone()).unwrap();
    assert_eq!(l.sqlite3changeset_next(it), Ok(Step::Row));
    assert_eq!(l.sqlite3changegroup_add_change(g, it), Ok(()));
    assert_eq!(l.sqlite3changeset_finalize(it), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_begin(g, ChangeOp::SQLITE_INSERT, c"t", 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_int64(g, 1, 0, 4), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_text(g, 1, 1, b"e"), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_finish(g, 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_begin(g, ChangeOp::SQLITE_INSERT, c"t", 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_int64(g, 1, 0, 5), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_double(g, 1, 1, 0.5), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_finish(g, 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_begin(g, ChangeOp::SQLITE_INSERT, c"t", 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_int64(g, 1, 0, 6), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_blob(g, 1, 1, b"\x01"), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_finish(g, 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_begin(g, ChangeOp::SQLITE_INSERT, c"t", 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_int64(g, 1, 0, 7), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_null(g, 1, 1), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_finish(g, 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_begin(g, ChangeOp::SQLITE_INSERT, c"t", 0), Ok(()));
    assert_eq!(l.sqlite3changegroup_change_finish(g, 1), Ok(()));
    let out = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(l.sqlite3changegroup_output_strm(g, output(&out)), Ok(()));
    l.sqlite3changegroup_delete(g);
    let t8 = fresh(&mut l);
    let all = out.lock().unwrap().clone();
    assert_eq!(l.sqlite3changeset_apply(t8, &mut all.clone(), None, None), Ok(()));
    assert_eq!(one(&mut l, t8, "SELECT group_concat(id || ':' || typeof(v), ',') FROM (SELECT * FROM t ORDER BY id)").as_deref(), Some("1:text,2:text,3:text,4:text,5:real,6:blob,7:null"));
    for t in [t1, t2, t3, t4, t5, t6, t7, t8, db] {
        assert_eq!(l.sqlite3_close(t), Ok(()));
    }
    // real foreign-key conflict handler verifying sqlite3changeset_fk_conflicts(it, &mut n) -> n == 1
    let fk_src = open(&mut l);
    exec(&mut l, fk_src, "PRAGMA foreign_keys = OFF; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(id INTEGER PRIMARY KEY, pid INTEGER REFERENCES p(id)); INSERT INTO p VALUES (1); INSERT INTO c VALUES (10, 1)");
    let sess = l.sqlite3session_create(fk_src, c"main").unwrap();
    assert_eq!(l.sqlite3session_attach(sess, None), Ok(()));
    exec(&mut l, fk_src, "DELETE FROM p WHERE id = 1");
    let fk_cs = l.sqlite3session_changeset(sess).unwrap();
    l.sqlite3session_delete(sess);
    let fk_dst = open(&mut l);
    exec(&mut l, fk_dst, "PRAGMA foreign_keys = ON; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(id INTEGER PRIMARY KEY, pid INTEGER REFERENCES p(id)); INSERT INTO p VALUES (1); INSERT INTO c VALUES (10, 1)");
    let fk_seen = Arc::new(Mutex::new(Vec::new()));
    let fks = fk_seen.clone();
    let rc = l.sqlite3changeset_apply(
        fk_dst,
        &mut fk_cs.unwrap(),
        None,
        Some(Box::new(move |l: &mut Library, kind: i32, it: Option<Handle<sqlite3_changeset_iter>>| {
            let n = l.sqlite3changeset_fk_conflicts(it.unwrap()).unwrap();
            fks.lock().unwrap().push((kind, n));
            SQLITE_CHANGESET_OMIT
        })),
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(*fk_seen.lock().unwrap(), vec![(SQLITE_CHANGESET_FOREIGN_KEY, 1)]);
    assert_eq!(l.sqlite3_close(fk_src), Ok(()));
    assert_eq!(l.sqlite3_close(fk_dst), Ok(()));
}
