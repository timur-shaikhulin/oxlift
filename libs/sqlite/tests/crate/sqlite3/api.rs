//! SQLite's Level 1 API (`capi`, D30) from the safe translation
//! (./oxlift c --lib): safe code only, the library owning its memory.
//! Each test checks what the functions return, not only that they run
//!; text and blobs come back as the library's bytes.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use std::ffi::CStr;

// SQLite's own constants, from the API
const OK: i32 = SQLITE_OK;

fn open(l: &mut Library) -> Handle<sqlite3> {
    l.sqlite3_open(c":memory:").expect("a connection")
}

fn prepare(l: &mut Library, db: Handle<sqlite3>, sql: &str) -> Handle<sqlite3_stmt> {
    l.sqlite3_prepare_v2(db, Some(sql.as_bytes())).expect(sql).0.expect("a statement")
}

/// Runs every statement of `sql` (the tail of each prepare is the next).
fn exec(l: &mut Library, db: Handle<sqlite3>, sql: &str) {
    let mut rest: &[u8] = sql.as_bytes();
    while !rest.is_empty() {
        let (stmt, tail) = l.sqlite3_prepare_v2(db, Some(rest)).expect(sql);
        if let Some(s) = stmt {
            while l.sqlite3_step(s) == Ok(Step::Row) {}
            assert_eq!(l.sqlite3_finalize(s), Ok(()));
        }
        rest = tail;
    }
}

#[test]
fn version() {
    let mut l = Library::new();
    assert_eq!(l.sqlite3_libversion(), Some(SQLITE_VERSION));
    assert_eq!(l.sqlite3_libversion_number(), SQLITE_VERSION_NUMBER);
    assert_eq!(l.sqlite3_sourceid(), Some(SQLITE_SOURCE_ID));
}

#[test]
fn create_insert_select() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a INTEGER, b TEXT); INSERT INTO t VALUES (1, 'one'), (2, 'two'), (3, 'three')");
    assert_eq!(l.sqlite3_changes(db), 3);
    assert_eq!(l.sqlite3_total_changes64(db), 3);
    assert_eq!(l.sqlite3_last_insert_rowid(db), 3);
    let stmt = prepare(&mut l, db, "SELECT a, b FROM t ORDER BY a DESC");
    assert_eq!(l.sqlite3_column_count(stmt), 2);
    assert_eq!(l.sqlite3_column_name(stmt, 1), Some(c"b"));
    assert_eq!(l.sqlite3_stmt_readonly(stmt), 1);
    let mut rows = Vec::new();
    while l.sqlite3_step(stmt) == Ok(Step::Row) {
        let a = l.sqlite3_column_int(stmt, 0);
        let b = l.sqlite3_column_text(stmt, 1).map(CStr::to_owned);
        rows.push((a, b.unwrap()));
    }
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    assert_eq!(rows, vec![(3, c"three".to_owned()), (2, c"two".to_owned()), (1, c"one".to_owned())]);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn bind_and_read_values() {
    let mut l = Library::new();
    let db = open(&mut l);
    let stmt = prepare(&mut l, db, "SELECT ?1, ?2, ?3, :four, @five, typeof(?1), length(?2)");
    assert_eq!(l.sqlite3_bind_parameter_count(stmt), 5);
    assert_eq!(l.sqlite3_bind_parameter_name(stmt, 4), Some(c":four"));
    assert_eq!(l.sqlite3_bind_parameter_index(stmt, c"@five"), 5);
    // text with a NUL inside and bytes that are not UTF-8: given and read back as they are
    assert_eq!(l.sqlite3_bind_text(stmt, 1, Some(b"a\xffb")), Ok(()));
    assert_eq!(l.sqlite3_bind_blob(stmt, 2, Some(&[0u8, 1, 2, 0, 255])), Ok(()));
    assert_eq!(l.sqlite3_bind_double(stmt, 3, 2.5), Ok(()));
    assert_eq!(l.sqlite3_bind_int64(stmt, 4, -(1 << 40)), Ok(()));
    assert_eq!(l.sqlite3_bind_null(stmt, 5), Ok(()));
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_type(stmt, 0), Datatype::SQLITE_TEXT);
    assert_eq!(l.sqlite3_column_text(stmt, 0).map(CStr::to_bytes), Some(&b"a\xffb"[..]));
    assert_eq!(l.sqlite3_column_bytes(stmt, 0), 3);
    assert_eq!(l.sqlite3_column_blob(stmt, 1), Some(&[0u8, 1, 2, 0, 255][..]));
    assert_eq!(l.sqlite3_column_double(stmt, 2), 2.5);
    assert_eq!(l.sqlite3_column_int64(stmt, 3), -(1 << 40));
    assert_eq!(l.sqlite3_column_type(stmt, 4), Datatype::SQLITE_NULL);
    assert_eq!(l.sqlite3_column_text(stmt, 4), None);
    assert_eq!(l.sqlite3_column_text(stmt, 5), Some(c"text"));
    assert_eq!(l.sqlite3_column_int(stmt, 6), 5);
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Done));
    // what was bound, with its values
    assert_eq!(l.sqlite3_sql(stmt), Some(c"SELECT ?1, ?2, ?3, :four, @five, typeof(?1), length(?2)"));
    assert_eq!(l.sqlite3_reset(stmt), Ok(()));
    assert_eq!(l.sqlite3_bind_text(stmt, 1, Some(b"it's")), Ok(()));
    let sql = l.sqlite3_expanded_sql(stmt).unwrap();
    assert!(sql.to_bytes().starts_with(b"SELECT 'it''s', x'00010200ff', 2.5, -1099511627776, NULL"), "{sql:?}");
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // text the library makes is its bytes too: no lossy conversion
    let stmt = prepare(&mut l, db, "SELECT CAST(x'ff41' AS TEXT)");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_text(stmt, 0).map(CStr::to_bytes), Some(&b"\xffA"[..]));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
}

#[test]
fn tails_split_statements() {
    let mut l = Library::new();
    let db = open(&mut l);
    let sql = b"SELECT 1; SELECT 2;  ";
    let (stmt, tail) = l.sqlite3_prepare_v2(db, Some(sql)).unwrap();
    assert_eq!(tail, b" SELECT 2;  ");
    assert_eq!(l.sqlite3_finalize(stmt.unwrap()), Ok(()));
    let rest = tail;
    let (stmt, tail) = l.sqlite3_prepare_v3(db, Some(rest), PrepareFlags(0)).unwrap();
    assert_eq!(tail, b"  ");
    let stmt = stmt.unwrap();
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int(stmt, 0), 2);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // only blanks: no statement
    let (stmt, _) = l.sqlite3_prepare_v2(db, Some(tail)).unwrap();
    assert!(stmt.is_none());
}

#[test]
fn errors_are_reported() {
    let mut l = Library::new();
    let db = open(&mut l);
    let e = l.sqlite3_prepare_v2(db, Some(b"SELEC nonsense")).unwrap_err();
    assert_eq!((e.code, e.message.as_deref()), (SQLITE_ERROR, Some("near \"SELEC\": syntax error")));
    assert_eq!(l.sqlite3_errcode(db), ResultCode::SQLITE_ERROR);
    assert_eq!(l.sqlite3_errmsg(db), Some(c"near \"SELEC\": syntax error"));
    let utf16: Vec<u16> = "near \"SELEC\": syntax error".encode_utf16().collect();
    assert_eq!(l.sqlite3_errmsg16(db), Some(utf16));
    assert_eq!(l.sqlite3_errstr(ResultCode::SQLITE_BUSY), Some(c"database is locked"));
}

#[test]
fn utf16() {
    let mut l = Library::new();
    let name: Vec<u16> = ":memory:".encode_utf16().collect();
    let db = l.sqlite3_open16(Some(&name)).unwrap();
    let sql: Vec<u8> = "SELECT 'héllo'".encode_utf16().flat_map(u16::to_ne_bytes).collect();
    let stmt = l.sqlite3_prepare16_v2(db, Some(&sql)).unwrap().0.unwrap();
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_text16(stmt, 0), Some("héllo".encode_utf16().collect()));
    assert_eq!(l.sqlite3_column_text(stmt, 0), Some(c"héllo"));
    assert_eq!(l.sqlite3_reset(stmt), Ok(()));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    let complete: Vec<u16> = "SELECT 1;".encode_utf16().collect();
    assert_eq!(l.sqlite3_complete16(Some(&complete)), 1);
    assert_eq!(l.sqlite3_complete16(Some(&complete[..5])), 0);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn statement_text() {
    let mut l = Library::new();
    assert_eq!(l.sqlite3_complete(c"SELECT 1;"), 1);
    assert_eq!(l.sqlite3_complete(c"SELECT 'a;"), 0);
    let n = l.sqlite3_keyword_count();
    assert!(n > 100);
    let mut names = Vec::new();
    for i in 0..n {
        let name = l.sqlite3_keyword_name(i).unwrap();
        names.push(name.unwrap().to_vec());
    }
    assert!(names.contains(&b"SELECT".to_vec()));
    assert_eq!(l.sqlite3_keyword_name(n).map_err(|e| e.code), Err(SQLITE_ERROR));
}

#[test]
fn metadata() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL COLLATE NOCASE)");
    let (ty, coll, notnull, pk, autoinc) = l.sqlite3_table_column_metadata(db, None, c"t", Some("name")).unwrap();
    assert_eq!((ty, coll), (Some(c"TEXT"), Some(c"NOCASE")));
    assert_eq!((notnull, pk, autoinc), (1, 0, 0));
    let (_, _, _, pk, autoinc) = l.sqlite3_table_column_metadata(db, None, c"t", Some("id")).unwrap();
    assert_eq!((pk, autoinc), (1, 1));
    assert_eq!(l.sqlite3_db_name(db, 0), Some(c"main"));
    assert_eq!(l.sqlite3_get_autocommit(db), 1);
    assert_eq!(l.sqlite3_db_readonly(db, c"main"), 0);
    assert_eq!(l.sqlite3_compileoption_used(c"ENABLE_FTS5"), 1);
    assert!(l.sqlite3_compileoption_get(0).is_some());
}

#[test]
fn status_counters() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a); INSERT INTO t VALUES (1)");
    let (cur, _hi) = l.sqlite3_db_status(db, DbStatus::SQLITE_DBSTATUS_SCHEMA_USED, 0).unwrap();
    assert!(cur > 0, "{cur}");
    let (cur, hi) = l.sqlite3_status64(Status::SQLITE_STATUS_MEMORY_USED, 0).unwrap();
    assert!(cur > 0 && hi >= cur, "{cur} {hi}");
    let (cur, _hi) = l.sqlite3_status(Status::SQLITE_STATUS_MALLOC_COUNT, 0).unwrap();
    assert!(cur > 0);
    // an unknown counter: misuse
    assert_eq!(l.sqlite3_status(Status(-1), 0).map_err(|e| e.code), Err(SQLITE_MISUSE));
}

#[test]
fn filenames() {
    let mut l = Library::new();
    let f = l
        .sqlite3_create_filename(c"/tmp/x.db", c"/tmp/x.db-journal", c"/tmp/x.db-wal", 2, &[c"cache", c"shared", c"n", c"7"])
        .expect("a filename");
    assert_eq!(l.filename_text(f), c"/tmp/x.db");
    assert_eq!(l.sqlite3_filename_database(f), Some(c"/tmp/x.db"));
    assert_eq!(l.sqlite3_filename_journal(f), Some(c"/tmp/x.db-journal"));
    assert_eq!(l.sqlite3_filename_wal(f), Some(c"/tmp/x.db-wal"));
    assert_eq!(l.sqlite3_uri_parameter(f, c"cache"), Some(c"shared"));
    assert_eq!(l.sqlite3_uri_parameter(f, c"none"), None);
    assert_eq!(l.sqlite3_uri_key(f, 1), Some(c"n"));
    assert_eq!(l.sqlite3_uri_int64(f, c"n", 0), 7);
    assert_eq!(l.sqlite3_uri_boolean(f, c"none", 1), 1);
    l.sqlite3_free_filename(f);
    // a database's own: an in-memory database has an empty name
    let db = open(&mut l);
    let f = l.sqlite3_db_filename(db, c"main").expect("a filename");
    assert_eq!(l.filename_text(f), c"");
}

#[test]
fn incremental_blobs() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(b BLOB); INSERT INTO t VALUES (zeroblob(8))");
    let blob = l.sqlite3_blob_open(db, c"main", c"t", c"b", 1, 1).unwrap();
    assert_eq!(l.sqlite3_blob_bytes(blob), 8);
    assert_eq!(l.sqlite3_blob_write(blob, b"abc", 2), Ok(()));
    let mut buf = [9u8; 6];
    assert_eq!(l.sqlite3_blob_read(blob, &mut buf, 1), Ok(()));
    assert_eq!(&buf, b"\0abc\0\0");
    assert_eq!(l.sqlite3_blob_read(blob, &mut buf, 4).map_err(|e| e.code), Err(SQLITE_ERROR));
    assert_eq!(l.sqlite3_blob_close(blob), Ok(()));
}

// ---- stale handles: a handle used after its object was freed
// panics (Handle: "checked: a stale one panics"), crt's check naming a
// dangling pointer. The engine is
// translated without lookaside, so every statement and blob is a block of
// its own and its freed handle fails crt's check.

/// The code audit's case: a finalized SELECT, stepped after a DELETE was
/// prepared (with lookaside, into the same slot: it ran the DELETE).
#[test]
#[should_panic(expected = "through a dangling pointer")]
fn stale_statement_step() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a); INSERT INTO t VALUES (1), (2)");
    let select = prepare(&mut l, db, "SELECT a FROM t");
    assert_eq!(l.sqlite3_finalize(select), Ok(()));
    let delete = prepare(&mut l, db, "DELETE FROM t");
    let _ = l.sqlite3_step(select);
    let _ = delete;
}

/// A finalized statement's column, with nothing prepared since (with
/// lookaside: an error whose code was 0, "not an error").
#[test]
#[should_panic(expected = "through a dangling pointer")]
fn stale_statement_column() {
    let mut l = Library::new();
    let db = open(&mut l);
    let s = prepare(&mut l, db, "SELECT 42");
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int(s, 0), 42);
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    let _ = l.sqlite3_column_int(s, 0);
}

/// A finalized statement's value.
#[test]
#[should_panic(expected = "through a dangling pointer")]
fn stale_statement_value() {
    let mut l = Library::new();
    let db = open(&mut l);
    let s = prepare(&mut l, db, "SELECT 'text'");
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!(l.column_value(s, 0), ColumnValue::Text(Some(b"text")));
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    let _ = l.column_value(s, 0);
}

/// A column's value is what `sqlite3_column_type` and the function for that
/// type give: also out of range and at no row. A UTF-16 text that a function read as a blob and
/// gave back is as long as its UTF-8, not as `sqlite3_column_bytes` says alone.
#[test]
fn a_columns_value_is_what_the_functions_give() {
    let text = "a\u{e4}\u{20ac}\u{1f600}".as_bytes();
    for encoding in ["UTF-8", "UTF-16le", "UTF-16be"] {
        let mut l = Library::new();
        let db = open(&mut l);
        exec(&mut l, db, &format!("PRAGMA encoding = '{encoding}'; CREATE TABLE t(a, b); INSERT INTO t VALUES (7, 'seven'), (8.5, x'00ff')"));
        let same = |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            assert!(l.sqlite3_value_blob(args[0]).is_some());
            l.sqlite3_result_value(ctx.unwrap(), args[0])
        };
        assert_eq!(l.sqlite3_create_function(db, "same", 1, FunctionFlags::SQLITE_UTF8, Some(Box::new(same)), None, None), Ok(()));
        let sql = "SELECT 'a\u{e4}\u{20ac}\u{1f600}', same('a\u{e4}\u{20ac}\u{1f600}'), 'a' || char(0) || 'b', '', -9223372036854775807 - 1, 1e300, NULL, zeroblob(3), a, b, CAST(5 AS TEXT) FROM t";
        let s = prepare(&mut l, db, sql);
        assert_eq!(l.column_value(s, 0), ColumnValue::Null, "{encoding}: no row yet");
        for (a, b) in [(ColumnValue::Integer(7), ColumnValue::Text(Some(b"seven"))), (ColumnValue::Float(8.5), ColumnValue::Blob)] {
            assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
            let expected = [
                ColumnValue::Text(Some(text)),
                ColumnValue::Text(Some(text)),
                ColumnValue::Text(Some(b"a\0b")),
                ColumnValue::Text(Some(b"")),
                ColumnValue::Integer(i64::MIN),
                ColumnValue::Float(1e300),
                ColumnValue::Null,
                ColumnValue::Blob,
                a,
                b,
                ColumnValue::Text(Some(b"5")),
            ];
            // (and again, converted by then)
            for _ in 0..2 {
                for (i, expected) in expected.iter().enumerate() {
                    assert_eq!(l.column_value(s, i as i32), *expected, "{encoding} {i}");
                }
            }
            for (i, expected) in expected.iter().enumerate() {
                let i = i as i32;
                match (l.sqlite3_column_type(s, i), *expected) {
                    (Datatype::SQLITE_INTEGER, ColumnValue::Integer(v)) => assert_eq!(l.sqlite3_column_int64(s, i), v),
                    (Datatype::SQLITE_FLOAT, ColumnValue::Float(v)) => assert_eq!(l.sqlite3_column_double(s, i), v),
                    (Datatype::SQLITE_TEXT, ColumnValue::Text(Some(v))) => assert_eq!(l.sqlite3_column_bytes(s, i) as usize, v.len()),
                    (Datatype::SQLITE_BLOB, ColumnValue::Blob) | (Datatype::SQLITE_NULL, ColumnValue::Null) => {}
                    other => panic!("{encoding} {i}: {other:?}"),
                }
            }
            for i in [11, -1] {
                assert_eq!(l.column_value(s, i), ColumnValue::Null);
                assert_eq!(l.sqlite3_errcode(db), ResultCode(SQLITE_RANGE), "{encoding}");
            }
        }
        assert_eq!(l.sqlite3_finalize(s), Ok(()));
        assert_eq!(l.sqlite3_close(db), Ok(()));
    }
}

/// What a statement gives and keeps after its values are read is the same by
/// `column_value` as by the functions, `read` being one of the two: its next
/// steps, the connection's error after each, and the values read again, as
/// another type too. `column_value` marks a static text (a literal, one bound
/// so) as one that may go.
#[test]
fn a_columns_value_leaves_what_the_functions_leave() {
    type Read = fn(&mut Library, Handle<sqlite3_stmt>, i32) -> Option<Vec<u8>>;
    let by_functions: Read = |l, s, i| match l.sqlite3_column_type(s, i) {
        Datatype::SQLITE_INTEGER => Some(l.sqlite3_column_int64(s, i).to_string().into_bytes()),
        Datatype::SQLITE_FLOAT => Some(l.sqlite3_column_double(s, i).to_string().into_bytes()),
        Datatype::SQLITE_TEXT => {
            let text = l.sqlite3_column_text(s, i).map(|t| t.to_bytes().to_vec());
            assert!(text.is_none() || l.sqlite3_column_bytes(s, i) as usize == text.as_ref().unwrap().len());
            text
        }
        _ => None,
    };
    let by_value: Read = |l, s, i| match l.column_value(s, i) {
        ColumnValue::Integer(v) => Some(v.to_string().into_bytes()),
        ColumnValue::Float(v) => Some(v.to_string().into_bytes()),
        ColumnValue::Text(t) => t.map(<[u8]>::to_vec),
        ColumnValue::Blob | ColumnValue::Null => None,
    };
    for encoding in ["UTF-8", "UTF-16le", "UTF-16be"] {
        let run = |read: Read| {
            let mut log = Vec::new();
            let mut l = Library::new();
            let db = open(&mut l);
            exec(&mut l, db, &format!("PRAGMA encoding = '{encoding}'; CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 'x'), (2, 'y'), (3, x'7a')"));
            // a literal and a parameter are one value for all rows, and what is
            // made of them here must not show in what the statement makes of them
            let sql = "SELECT 'liter\u{e4}l', ?1, 'liter\u{e4}l' || a, b, a, a / 2.0, max('liter\u{e4}l', b), group_concat('liter\u{e4}l', ?1) OVER (ORDER BY a) FROM t";
            let s = prepare(&mut l, db, sql);
            assert_eq!(l.sqlite3_bind_text(s, 1, Some("b\u{f6}und".as_bytes())), Ok(()));
            for _ in 0..2 {
                for i in [0, 8, -1] {
                    log.push(format!("no row, {i}: {:?} {:?}", read(&mut l, s, i), l.sqlite3_errcode(db)));
                }
                loop {
                    let step = l.sqlite3_step(s);
                    log.push(format!("{step:?} {:?}", l.sqlite3_errcode(db)));
                    if step != Ok(Step::Row) {
                        break;
                    }
                    for i in [0, 1, 2, 3, 4, 5, 6, 7, 8, -1] {
                        let first = read(&mut l, s, i);
                        let code = l.sqlite3_errcode(db);
                        let blob = l.sqlite3_column_blob(s, i).map(<[u8]>::to_vec);
                        let wide = l.sqlite3_column_bytes16(s, i);
                        let again = read(&mut l, s, i);
                        log.push(format!("{i}: {first:?} {code:?} {blob:?} {wide} {again:?} {:?} {:?}", l.sqlite3_column_type(s, i), l.sqlite3_errcode(db)));
                    }
                }
                log.push(format!("{:?} {:?}", l.sqlite3_reset(s), l.sqlite3_errcode(db)));
            }
            log.push(format!("{:?}", l.sqlite3_finalize(s)));
            // no memory for the conversion: none; the error is the connection's
            // and the statement's at once, for its next step
            let long = "replace(hex(zeroblob(500000)), '0', 'x')";
            for next in ["step", "read again", "another statement"] {
                let s = prepare(&mut l, db, &format!("SELECT {long} FROM t"));
                assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
                let used = l.sqlite3_memory_used();
                l.sqlite3_hard_heap_limit64(used + 1000);
                let refused = read(&mut l, s, 0);
                assert_eq!(refused.is_none(), encoding != "UTF-8", "{encoding}");
                l.sqlite3_hard_heap_limit64(0);
                // (no function of a column between: each cleans up at its end)
                if next == "read again" {
                    assert!(read(&mut l, s, 0) == Some(vec![b'x'; 1_000_000]), "{encoding}");
                } else if next == "another statement" {
                    let other = l.sqlite3_prepare_v2(db, Some(b"SELECT 1")).map(|(s, _)| s.unwrap());
                    log.push(format!("other {:?}", other.as_ref().map(|_| ())));
                    if let Ok(other) = other {
                        log.push(format!("{:?} {:?}", l.sqlite3_step(other), l.sqlite3_finalize(other)));
                    }
                }
                log.push(format!("{next}: {:?}", l.sqlite3_errcode(db)));
                for _ in 0..2 {
                    log.push(format!("then {:?} {:?}", l.sqlite3_step(s), l.sqlite3_errcode(db)));
                }
                log.push(format!("{:?} {:?}", l.sqlite3_finalize(s), l.sqlite3_errcode(db)));
            }
            assert_eq!(l.sqlite3_close(db), Ok(()));
            log
        };
        let (functions, value) = (run(by_functions), run(by_value));
        assert_eq!(functions.len(), value.len(), "{encoding}");
        for (f, v) in functions.iter().zip(&value) {
            assert_eq!(f, v, "{encoding}");
        }
        assert_eq!(functions.iter().any(|l| l.contains("NOMEM") || l.contains("ResultCode(7)")), encoding != "UTF-8", "{functions:?}");
    }
}

#[test]
#[should_panic(expected = "through a dangling pointer")]
fn stale_blob() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(b BLOB); INSERT INTO t VALUES (zeroblob(8))");
    let blob = l.sqlite3_blob_open(db, c"main", c"t", c"b", 1, 0).unwrap();
    assert_eq!(l.sqlite3_blob_close(blob), Ok(()));
    let mut buf = [0u8; 4];
    let _ = l.sqlite3_blob_read(blob, &mut buf, 0);
}

#[test]
fn library_memory() {
    let mut l = Library::new();
    let p = l.sqlite3_malloc(10).expect("a block");
    assert!(l.sqlite3_msize(p) >= 10);
    l.alloc_bytes(p, 10).copy_from_slice(b"0123456789");
    let q = l.sqlite3_realloc(Some(p), 20).expect("a block");
    assert_eq!(&l.alloc_bytes(q, 10)[..], b"0123456789");
    l.sqlite3_free(q);
    let mut a = [0u8; 16];
    let mut b = [0u8; 16];
    l.sqlite3_randomness(Some(&mut a));
    l.sqlite3_randomness(Some(&mut b));
    assert_ne!(a, b);
}

#[test]
fn serialize_and_deserialize() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a); INSERT INTO t VALUES (42)");
    let (image, size) = l.sqlite3_serialize(db, Some("main"), SerializeFlags(0));
    let image = image.expect("a copy");
    assert!(size >= 512);
    let mut bytes = l.alloc_bytes(image, size as usize).to_vec();
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
    l.sqlite3_free(image);
    // into another connection: the library keeps (and frees) its copy
    let db2 = open(&mut l);
    let flags = (SQLITE_DESERIALIZE_FREEONCLOSE | SQLITE_DESERIALIZE_RESIZEABLE) as u32;
    assert_eq!(l.sqlite3_deserialize(db2, Some("main"), Some(&mut bytes), size, DeserializeFlags(flags)), Ok(()));
    let stmt = prepare(&mut l, db2, "SELECT a FROM t");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int(stmt, 0), 42);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    exec(&mut l, db2, "INSERT INTO t VALUES (43)");
    assert_eq!(l.sqlite3_close(db2), Ok(()));
}

/// One call can use as much memory as SQLite's own limits let it, on a new
/// connection (ox-sqlite issue 15). On Windows an instance starts smaller.
#[cfg(not(windows))]
#[test]
fn one_call_can_use_much_memory() {
    let mut l = Library::new();
    let db = open(&mut l);
    let sql = "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 100000) \
               SELECT length(group_concat(printf('%0600d', n), '')) FROM c";
    let stmt = prepare(&mut l, db, sql);
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int(stmt, 0), 60_000_000);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // a recursive trigger to SQLite's own limit, and past it
    exec(&mut l, db, "PRAGMA recursive_triggers = ON; CREATE TABLE tc(n INTEGER); INSERT INTO tc VALUES (0); \
                      CREATE TRIGGER tr AFTER UPDATE ON tc WHEN NEW.n < 900 BEGIN UPDATE tc SET n = NEW.n + 1; END; \
                      UPDATE tc SET n = 1");
    let stmt = prepare(&mut l, db, "SELECT n FROM tc");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int(stmt, 0), 900);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    exec(&mut l, db, "DROP TRIGGER tr; CREATE TRIGGER tr AFTER UPDATE ON tc WHEN NEW.n < 5000 \
                      BEGIN UPDATE tc SET n = NEW.n + 1; END");
    let stmt = prepare(&mut l, db, "UPDATE tc SET n = 1");
    let e = l.sqlite3_step(stmt).unwrap_err();
    assert!(e.to_string().contains("nested too deep"), "{e}");
    assert!(l.sqlite3_finalize(stmt).is_err());
    // values and SQL of 60 MiB, given in one call
    let big = vec![b'x'; 60 << 20];
    let stmt = prepare(&mut l, db, "SELECT length(?1), length(?2)");
    assert_eq!(l.sqlite3_bind_blob(stmt, 1, Some(&big)), Ok(()));
    assert_eq!(l.sqlite3_bind_text(stmt, 2, Some(&big)), Ok(()));
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!((l.sqlite3_column_int(stmt, 0), l.sqlite3_column_int(stmt, 1)), (60 << 20, 60 << 20));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

/// Where the library's allocator refuses the copy of a parameter, the
/// answer is SQLite's code for it, not a panic (ox-sqlite issue 16).
#[test]
fn no_memory_for_a_parameter_is_an_error() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a); INSERT INTO t VALUES (42)");
    let (image, size) = l.sqlite3_serialize(db, Some("main"), SerializeFlags(0));
    let image = image.expect("a copy");
    let mut bytes = l.alloc_bytes(image, size as usize).to_vec();
    l.sqlite3_free(image);
    let db2 = open(&mut l);
    l.sqlite3_hard_heap_limit64(4096);
    let e = l.sqlite3_deserialize(db2, Some("main"), Some(&mut bytes), size, DeserializeFlags(0)).unwrap_err();
    assert_eq!(e.code, SQLITE_NOMEM);
    // and the library goes on
    l.sqlite3_hard_heap_limit64(0);
    let flags = DeserializeFlags((SQLITE_DESERIALIZE_FREEONCLOSE | SQLITE_DESERIALIZE_RESIZEABLE) as u32);
    assert_eq!(l.sqlite3_deserialize(db2, Some("main"), Some(&mut bytes), size, flags), Ok(()));
    let stmt = prepare(&mut l, db2, "SELECT a FROM t");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
}

/// The instance's memory taken but for less than 8 MiB (addresses only: the
/// blocks are not touched): a value of 8 MiB cannot be copied in.
fn fill(l: &mut Library) -> Vec<Handle<Alloc>> {
    let (mut n, mut held) = (1u64 << 30, Vec::new());
    while n >= 8 << 20 {
        match l.sqlite3_malloc64(n) {
            Some(p) => held.push(p),
            None => n /= 2,
        }
    }
    held
}

fn free(l: &mut Library, held: Vec<Handle<Alloc>>) {
    for p in held {
        l.sqlite3_free(p);
    }
}

/// The copy of an input that the library keeps is freed when it is done
/// with it, however the call and the object end (ox-sqlite issue 70): there
/// is memory for 4 to 12 MiB here, and each kind of call copies 16 MiB.
#[test]
fn a_kept_input_is_freed_with_what_keeps_it() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a INTEGER PRIMARY KEY, b); INSERT INTO t VALUES (42, zeroblob(140000))");
    let (image, size) = l.sqlite3_serialize(db, Some("main"), SerializeFlags(0));
    let image = image.expect("a copy");
    let mut bytes = l.alloc_bytes(image, size as usize).to_vec();
    l.sqlite3_free(image);
    assert!(bytes.len() >= 1 << 17);
    let session = l.sqlite3session_create(db, c"main").unwrap();
    assert_eq!(l.sqlite3session_attach(session, Some("t")), Ok(()));
    exec(&mut l, db, "INSERT INTO t VALUES (43, zeroblob(130000))");
    let mut changeset = l.sqlite3session_changeset(session).unwrap().expect("a changeset");
    l.sqlite3session_delete(session);
    changeset.resize(changeset.len().max(1 << 17), 0);
    let all = (16 << 20) / (1 << 17);

    let room = l.sqlite3_malloc64(4 << 20).expect("a block");
    let held = fill(&mut l);
    l.sqlite3_free(room);

    // a database: closed, replaced by the next, and refused
    for flags in [0, SQLITE_DESERIALIZE_RESIZEABLE, SQLITE_DESERIALIZE_FREEONCLOSE] {
        for i in 0..all {
            let db2 = open(&mut l);
            for _ in 0..2 {
                assert_eq!(l.sqlite3_deserialize(db2, None, Some(&mut bytes), size, DeserializeFlags(flags as u32)), Ok(()), "{flags} {i}");
                let stmt = prepare(&mut l, db2, "SELECT a FROM t");
                assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
                assert_eq!(l.sqlite3_column_int(stmt, 0), 42);
                assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
            }
            for (schema, size, code) in [("none", size, SQLITE_ERROR), ("main", size * 2, SQLITE_MISUSE)] {
                let e = l.sqlite3_deserialize(db2, Some(schema), Some(&mut bytes), size, DeserializeFlags(flags as u32));
                assert_eq!(e.unwrap_err().code, code, "{flags} {i}");
            }
            assert_eq!(l.sqlite3_close(db2), Ok(()));
        }
    }
    // changesets, two at a time: each iterator reads its own to its end
    for i in 0..all {
        let one = l.sqlite3changeset_start(&mut changeset).unwrap_or_else(|e| panic!("{i}: {e}"));
        let two = l.sqlite3changeset_start_v2(&mut changeset, ChangesetStartFlags(0)).unwrap_or_else(|e| panic!("{i}: {e}"));
        assert_eq!(l.sqlite3changeset_next(one), Ok(Step::Row));
        assert_eq!(l.sqlite3changeset_finalize(one), Ok(()));
        assert_eq!(l.sqlite3changeset_next(two), Ok(Step::Row));
        let v = l.sqlite3changeset_new(two, 1).unwrap().unwrap();
        assert_eq!(l.sqlite3_value_bytes(v), 130000);
        assert_eq!(l.sqlite3changeset_finalize(two), Ok(()));
    }
    // arrays: with a value dropped at the same time and without, bound
    // again and again, and refused
    let dropped = std::sync::Arc::new(());
    let stmt = prepare(&mut l, db, "SELECT sum(value) FROM carray(?1)");
    let mut data = [1i32.to_le_bytes(); 1 << 15].concat();
    for i in 0..all {
        for value in [None, Some(Box::new(dropped.clone()) as Box<dyn std::any::Any + Send>)] {
            assert_eq!(l.sqlite3_carray_bind_v2(stmt, 1, &mut data, 100, CarrayType::SQLITE_CARRAY_INT32, value), Ok(()), "{i}");
            assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
            assert_eq!(l.sqlite3_column_int(stmt, 0), 100);
            assert_eq!(l.sqlite3_reset(stmt), Ok(()));
        }
        assert_eq!(std::sync::Arc::strong_count(&dropped), 2);
        let value = Some(Box::new(dropped.clone()) as Box<dyn std::any::Any + Send>);
        assert!(l.sqlite3_carray_bind_v2(stmt, 1, &mut data, 100, CarrayType(99), value).is_err());
        assert_eq!(std::sync::Arc::strong_count(&dropped), 2);
    }
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    assert_eq!(std::sync::Arc::strong_count(&dropped), 1);
    // the names of types, bound and returned: C's static strings
    let name = "n".repeat(1 << 14);
    let result = name.clone();
    let f = move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, _: &[Handle<sqlite3_value>]| {
        l.sqlite3_result_pointer(ctx.unwrap(), Some(Box::new(7i32)), &result)
    };
    assert_eq!(l.sqlite3_create_function(db, "p", 0, FunctionFlags::SQLITE_UTF8, Some(Box::new(f)), None, None), Ok(()));
    let expected = name.clone();
    let g = move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
        let other = l.sqlite3_value_pointer(args[0], "n").is_some();
        let v = l.sqlite3_value_pointer(args[0], &expected).and_then(|v| v.downcast_ref::<i32>().copied());
        l.sqlite3_result_int(ctx.unwrap(), if other { -1 } else { v.unwrap_or(0) })
    };
    assert_eq!(l.sqlite3_create_function(db, "v", 1, FunctionFlags::SQLITE_UTF8, Some(Box::new(g)), None, None), Ok(()));
    let stmt = prepare(&mut l, db, "SELECT v(?1), v(p())");
    for i in 0..(16 << 20) / (1 << 14) {
        assert_eq!(l.sqlite3_bind_pointer(stmt, 1, Some(Box::new(i)), &name), Ok(()));
        assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row), "{i}");
        assert_eq!((l.sqlite3_column_int(stmt, 0), l.sqlite3_column_int(stmt, 1)), (i, 7));
        assert_eq!(l.sqlite3_reset(stmt), Ok(()));
    }
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // the main database's name
    for i in 0..(16 << 20) / (1 << 14) {
        let c = std::ffi::CString::new(name.as_str()).unwrap();
        assert!(l.sqlite3_db_config(db, DbConfig::SQLITE_DBCONFIG_MAINDBNAME, &mut [Arg::Text(&c)]).is_ok(), "{i}");
    }
    assert_eq!(l.sqlite3_db_name(db, 0).map(|n| n.to_str().unwrap()), Some(&*name));
    free(&mut l, held);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

/// The connection's error: code and message.
fn error(l: &mut Library, db: Handle<sqlite3>) -> (i32, String) {
    (l.sqlite3_errcode(db).0, l.sqlite3_errmsg(db).expect("a message").to_string_lossy().into_owned())
}

const TOO_BIG: (i32, &str) = (SQLITE_TOOBIG, "string or blob too big");
const NO_MEMORY: (i32, &str) = (SQLITE_NOMEM, "out of memory");

fn is(got: (i32, String), expected: (i32, &str), what: &str) {
    assert_eq!((got.0, got.1.as_str()), expected, "{what}");
}

/// A value that cannot be copied in is refused as the engine refuses one:
/// a misuse and a bad index first, then too big, then no memory; the
/// connection has the error, the parameter is NULL (ox-sqlite issue 35).
#[test]
fn a_parameter_that_does_not_fit_is_refused_as_by_the_engine() {
    type Bind = fn(&mut Library, Handle<sqlite3_stmt>, i32, &[u8]) -> Result<()>;
    let binds: [(&str, Bind); 6] = [
        ("blob", |l, s, i, v| l.sqlite3_bind_blob(s, i, Some(v))),
        ("text", |l, s, i, v| l.sqlite3_bind_text(s, i, Some(v))),
        ("text16", |l, s, i, v| l.sqlite3_bind_text16(s, i, Some(v))),
        ("blob64", |l, s, i, v| l.sqlite3_bind_blob64(s, i, Some(v))),
        ("text64", |l, s, i, v| l.sqlite3_bind_text64(s, i, Some(v), TextEncoding::SQLITE_UTF8)),
        ("text64, UTF-16", |l, s, i, v| l.sqlite3_bind_text64(s, i, Some(v), TextEncoding::SQLITE_UTF16)),
    ];
    let big = vec![0u8; (1 << 31) + 16];   // (zero pages, never read)
    for (name, bind) in binds {
        // past what C's int holds; past SQLite's limit; past the memory
        for (n, code) in [(big.len(), TOO_BIG), (1_000_000_010, TOO_BIG), (8 << 20, NO_MEMORY)] {
            let what = format!("{name} of {n} bytes");
            let mut l = Library::new();
            let db = open(&mut l);
            let stmt = prepare(&mut l, db, "SELECT typeof(?1)");
            assert_eq!(l.sqlite3_bind_text(stmt, 1, Some(b"old")), Ok(()));
            let held = fill(&mut l);
            let e = bind(&mut l, stmt, 7, &big[..n]).unwrap_err();
            assert_eq!(e.code, SQLITE_RANGE, "{what}");
            is(error(&mut l, db), (SQLITE_RANGE, "column index out of range"), &what);
            assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
            assert_eq!(l.sqlite3_column_text(stmt, 0), Some(c"text"), "{what}");
            let e = bind(&mut l, stmt, 1, &big[..n]).unwrap_err();
            assert_eq!(e.code, SQLITE_MISUSE, "{what}");
            is(error(&mut l, db), (SQLITE_MISUSE, "bad parameter or other API misuse"), &what);
            assert_eq!(l.sqlite3_reset(stmt), Ok(()));
            let e = bind(&mut l, stmt, 1, &big[..n]).unwrap_err();
            is((e.code, e.message.expect("a message")), code, &what);
            is(error(&mut l, db), code, &what);
            free(&mut l, held);
            assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
            assert_eq!(l.sqlite3_column_text(stmt, 0), Some(c"null"), "{what}");
        }
    }
}

/// SQL, a changeset, a serialized database that cannot be copied in: the
/// connection has the error too (ox-sqlite issue 35).
#[test]
fn a_connection_knows_what_did_not_fit() {
    let mut l = Library::new();
    let db = open(&mut l);
    let held = fill(&mut l);
    let mut sql = vec![b' '; 8 << 20];
    sql[..8].copy_from_slice(b"SELECT 1");
    let fine = |l: &mut Library| {
        assert_eq!(l.sqlite3_exec(db, "SELECT 1", None), Ok(()));
        assert_eq!(l.sqlite3_errcode(db).0, OK);
    };
    assert_eq!(l.sqlite3_prepare_v2(db, Some(&sql)).unwrap_err().code, SQLITE_NOMEM);
    is(error(&mut l, db), NO_MEMORY, "prepare_v2");
    fine(&mut l);
    let e = l.sqlite3_exec(db, &sql, None).unwrap_err();
    is((e.code, e.message.expect("a message")), NO_MEMORY, "exec");
    is(error(&mut l, db), NO_MEMORY, "exec");
    fine(&mut l);
    assert_eq!(l.sqlite3changeset_apply(db, &mut sql, None, None).unwrap_err().code, SQLITE_NOMEM);
    is(error(&mut l, db), NO_MEMORY, "changeset_apply");
    fine(&mut l);
    assert_eq!(l.sqlite3_deserialize(db, None, Some(&mut sql), 4096, DeserializeFlags(0)).unwrap_err().code, SQLITE_NOMEM);
    is(error(&mut l, db), NO_MEMORY, "deserialize");
    fine(&mut l);
    // SQL longer than the connection takes, and than C's int counts
    let big = vec![0u8; (1 << 31) + 16];
    for n in [big.len(), 1_000_000_010] {
        assert_eq!(l.sqlite3_prepare_v2(db, Some(&big[..n])).unwrap_err().code, SQLITE_TOOBIG);
        assert_eq!(l.sqlite3_errcode(db).0, SQLITE_TOOBIG);
    }
    // no memory for an argument of a format: NULL, not the text without it
    let big = std::ffi::CString::new(vec![b'x'; 8 << 20]).unwrap();
    assert_eq!(l.sqlite3_mprintf("%s", &mut [Arg::Text(&big)]), None);
    // not a byte: the small blocks a call writes its results to
    let mut all = Vec::new();
    let mut n = 1u64 << 20;
    while n > 0 {
        match l.sqlite3_malloc64(n) {
            Some(p) => all.push(p),
            None => n /= 2,
        }
    }
    assert_eq!(l.sqlite3_prepare_v2(db, Some(b"SELECT 1")).unwrap_err().code, SQLITE_NOMEM);
    is(error(&mut l, db), NO_MEMORY, "prepare_v2, no memory at all");
    assert_eq!(l.sqlite3_mprintf("%d", &mut [Arg::Int(1)]), None);
    free(&mut l, all);
    free(&mut l, held);
    fine(&mut l);
}

/// A function's result that cannot be copied in fails the statement, as
/// one the engine refuses does (ox-sqlite issue 34).
#[test]
fn a_result_that_does_not_fit_fails_the_statement() {
    type Give = fn(&mut Library, Handle<sqlite3_context>, &[u8]);
    type Function = Box<dyn Fn(&mut Library, Option<Handle<sqlite3_context>>, &[Handle<sqlite3_value>]) + Send + Sync>;
    let gives: [(&str, Give); 9] = [
        ("blob", |l, c, v| l.sqlite3_result_blob(c, Some(v))),
        ("text", |l, c, v| l.sqlite3_result_text(c, Some(v))),
        ("text16", |l, c, v| l.sqlite3_result_text16(c, Some(v))),
        ("text16le", |l, c, v| l.sqlite3_result_text16le(c, Some(v))),
        ("text16be", |l, c, v| l.sqlite3_result_text16be(c, Some(v))),
        ("blob64", |l, c, v| l.sqlite3_result_blob64(c, Some(v))),
        ("text64", |l, c, v| l.sqlite3_result_text64(c, Some(v), TextEncoding::SQLITE_UTF8)),
        ("error", |l, c, v| l.sqlite3_result_error(c, Some(v))),
        ("error16", |l, c, v| l.sqlite3_result_error16(c, Some(v))),
    ];
    let big = std::sync::Arc::new(vec![0u8; (1 << 31) + 16]);
    for (name, give) in gives {
        for (n, code) in [(big.len(), TOO_BIG), (1_000_000_010, TOO_BIG), (8 << 20, NO_MEMORY)] {
            // (SQLite drops an error's message that is too big: an error without one)
            let code = if name.starts_with("error") && code == TOO_BIG { (SQLITE_ERROR, "") } else { code };
            let what = format!("{name} of {n} bytes");
            let mut l = Library::new();
            let db = open(&mut l);
            let big = big.clone();
            // (a result set before is not the error's message)
            let f: Function = Box::new(move |l, c, _| {
                let c = c.expect("a context");
                l.sqlite3_result_text(c, Some(b"before"));
                give(l, c, &big[..n])
            });
            assert_eq!(l.sqlite3_create_function_v2(db, "big", 0, FunctionFlags::SQLITE_UTF8, Some(f), None, None), Ok(()));
            let stmt = prepare(&mut l, db, "SELECT big()");
            let held = fill(&mut l);
            let e = l.sqlite3_step(stmt).unwrap_err();
            is((e.code, e.message.expect("a message")), code, &what);
            is(error(&mut l, db), code, &what);
            free(&mut l, held);
            assert_eq!(l.sqlite3_finalize(stmt).unwrap_err().code, code.0, "{what}");
            exec(&mut l, db, "SELECT 1");
        }
    }
}

/// A buffer that does not fit: a blob is read and written by parts, a text
/// written elsewhere first; nothing is copied back from nowhere (ox-sqlite
/// issue 36).
#[test]
fn a_buffer_that_does_not_fit() {
    const N: usize = 8 << 20;
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(id INTEGER PRIMARY KEY, b); INSERT INTO t VALUES (1, zeroblob(8388618))");
    let blob = l.sqlite3_blob_open(db, "main", "t", "b", 1, 1).unwrap();
    // (the pages are changed once, so in memory: what is read back is ours)
    let mut buf: Vec<u8> = (0..N).map(|i| (i % 251) as u8).collect();
    assert_eq!(l.sqlite3_blob_write(blob, &buf, 5), Ok(()));
    let held = fill(&mut l);
    let mut back = vec![1u8; N];
    assert_eq!(l.sqlite3_blob_read(blob, &mut back, 5), Ok(()));
    assert!(back == buf);
    // the range is the whole buffer's, tested before any of it is read or written
    for at in [-1, 11, i32::MAX] {
        assert_eq!(l.sqlite3_blob_read(blob, &mut back, at).unwrap_err().code, SQLITE_ERROR, "{at}");
        is(error(&mut l, db), (SQLITE_ERROR, "SQL logic error"), "blob_read");
        assert_eq!(l.sqlite3_blob_write(blob, &vec![9u8; N], at).unwrap_err().code, SQLITE_ERROR, "{at}");
        is(error(&mut l, db), (SQLITE_ERROR, "SQL logic error"), "blob_write");
    }
    assert!(back == buf);
    assert_eq!(l.sqlite3_blob_read(blob, &mut back, 5), Ok(()));
    assert!(back == buf);
    exec(&mut l, db, "UPDATE t SET b = 1");
    assert_eq!(l.sqlite3_blob_read(blob, &mut back, 5).unwrap_err().code, SQLITE_ABORT);
    is(error(&mut l, db), (SQLITE_ABORT, "query aborted"), "blob_read");
    let _ = l.sqlite3_blob_close(blob);
    // texts
    buf.fill(b'z');
    l.sqlite3_snprintf(Some(&mut buf), "hi %d", &mut [Arg::Int(42)]);
    assert_eq!(&buf[..8], b"hi 42\0zz");
    buf.fill(b'z');
    l.sqlite3_vsnprintf(Some(&mut buf), "hi %s", &mut [Arg::Text(c"you")]);
    assert_eq!(&buf[..9], b"hi you\0zz");
    // a string grows by parts; one that cannot is empty, and says why
    let s = l.sqlite3_str_new(Some(db)).expect("a string");
    l.sqlite3_str_append(s, b"hello");
    l.sqlite3_str_append(s, &buf);
    assert_eq!((l.sqlite3_str_errcode(s), l.sqlite3_str_length(s)), (SQLITE_NOMEM, 0));
    assert_eq!(l.sqlite3_str_finish(s), None);
    free(&mut l, held);
}

#[test]
fn dynamic_strings() {
    let mut l = Library::new();
    let s = l.sqlite3_str_new(None).expect("a string");
    l.sqlite3_str_append(s, b"hello, ");
    l.sqlite3_str_append(s, b"world");
    assert_eq!(l.sqlite3_str_length(s), 12);
    assert_eq!(l.sqlite3_str_value(s), Some(c"hello, world"));
    assert_eq!(l.sqlite3_str_finish(s).as_deref(), Some(c"hello, world"));
}

#[test]
fn sessions() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT)");
    let session = l.sqlite3session_create(db, c"main").unwrap();
    assert_eq!(l.sqlite3session_attach(session, Some("t")), Ok(()));
    exec(&mut l, db, "INSERT INTO t VALUES (1, 'a'), (2, 'b'); UPDATE t SET v = 'c' WHERE id = 2");
    let mut changeset = l.sqlite3session_changeset(session).unwrap().expect("a changeset");
    assert_eq!(l.sqlite3session_isempty(session), 0);
    l.sqlite3session_delete(session);

    // its changes, one by one
    let iter = l.sqlite3changeset_start(&mut changeset).unwrap();
    let mut seen = Vec::new();
    while l.sqlite3changeset_next(iter) == Ok(Step::Row) {
        let (tab, ncol, op, _indirect) = l.sqlite3changeset_op(iter).unwrap();
        let tab = tab.unwrap().to_owned();
        let pk = l.sqlite3changeset_pk(iter).unwrap();
        assert_eq!(pk, Some(&[1u8, 0][..]));
        let v = l.sqlite3changeset_new(iter, 1).unwrap();
        let v = l.sqlite3_value_text(v.unwrap()).map(CStr::to_owned);
        seen.push((tab, ncol, op, v));
    }
    assert_eq!(l.sqlite3changeset_finalize(iter), Ok(()));
    assert_eq!(
        seen,
        vec![(c"t".to_owned(), 2, SQLITE_INSERT, Some(c"a".to_owned())), (c"t".to_owned(), 2, SQLITE_INSERT, Some(c"c".to_owned()))]
    );

    // inverted, and combined in a group
    let mut inverted = l.sqlite3changeset_invert(&changeset).unwrap().unwrap();
    assert_eq!(inverted.len(), changeset.len());
    let group = l.sqlite3changegroup_new().unwrap();
    assert_eq!(l.sqlite3changegroup_add(group, &mut changeset), Ok(()));
    assert_eq!(l.sqlite3changegroup_add(group, &mut inverted), Ok(()));
    let out = l.sqlite3changegroup_output(group).unwrap();
    assert_eq!(out, None);   // a change and its inverse cancel: no buffer, as in C
    l.sqlite3changegroup_delete(group);
}

#[test]
fn constants_are_the_headers() {
    // text constants are C strings, numbers keep C's values
    // (the version's text and number agree: X.Y.Z is X*1000000 + Y*1000 + Z)
    let v: Vec<i32> = SQLITE_VERSION.to_str().unwrap().split('.').map(|x| x.parse().unwrap()).collect();
    assert_eq!(SQLITE_VERSION_NUMBER, v[0] * 1_000_000 + v[1] * 1000 + v[2]);
    assert_eq!(SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, 6);
    assert_eq!(SQLITE_IOERR_READ, SQLITE_IOERR | (1 << 8));
}

#[test]
fn globals_are_readable() {
    let mut l = Library::new();
    assert_eq!(l.sqlite3_version().as_c_str(), SQLITE_VERSION);
    // unset until a program sets them (they are for Windows, or a PRAGMA)
    assert_eq!(l.sqlite3_temp_directory(), None);
    assert_eq!(l.sqlite3_data_directory(), None);
}

// ---- Level 1 complete: ops' arguments as bytes, get_table,
// carray, R-Tree's callbacks

#[test]
fn ops_arguments_as_bytes() {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-fapi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = std::ffi::CString::new(dir.join("f.db").to_str().unwrap()).unwrap();
    let mut l = Library::new();
    let db = l.sqlite3_open(&path).unwrap();
    exec(&mut l, db, "CREATE TABLE t(a)");
    // an int the op reads and writes: -1 asks, the answer written back
    let mut arg = (-1i32).to_le_bytes();
    assert_eq!(l.sqlite3_file_control(db, Some("main"), FileControl::SQLITE_FCNTL_PERSIST_WAL, &mut arg), Ok(()));
    assert!(matches!(i32::from_le_bytes(arg), 0 | 1));
    // the sessions' options likewise
    let mut size = (-1i32).to_le_bytes();
    assert_eq!(l.sqlite3session_config(SessionConfig::SQLITE_SESSION_CONFIG_STRMSIZE, &mut size), Ok(()));
    assert!(i32::from_le_bytes(size) > 0);
    let s = l.sqlite3session_create(db, c"main").unwrap();
    let mut on = (-1i32).to_le_bytes();
    assert_eq!(l.sqlite3session_object_config(s, SessionObjectConfig::SQLITE_SESSION_OBJCONFIG_ROWID, &mut on), Ok(()));
    assert_eq!(i32::from_le_bytes(on), 0);
    l.sqlite3session_delete(s);
    let g = Some(l.sqlite3changegroup_new().unwrap());
    let mut p = (-1i32).to_le_bytes();
    assert_eq!(l.sqlite3changegroup_config(g.unwrap(), ChangegroupConfig::SQLITE_CHANGEGROUP_CONFIG_PATCHSET, &mut p), Ok(()));
    assert_eq!(i32::from_le_bytes(p), 0);
    l.sqlite3changegroup_delete(g.unwrap());
    assert_eq!(l.sqlite3_close(db), Ok(()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn get_table_and_carray() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 'x'), (2, NULL)");
    let (table, rows, cols) = l.sqlite3_get_table(db, c"SELECT a, b FROM t ORDER BY a").unwrap();
    assert_eq!((rows, cols), (2, 2));
    let t: Vec<Option<String>> = table.unwrap().into_iter().map(|s| s.map(|c| c.into_string().unwrap())).collect();
    assert_eq!(t, vec![Some("a".into()), Some("b".into()), Some("1".into()), Some("x".into()), Some("2".into()), None]);
    // an array bound as a table: the library copies it (SQLITE_TRANSIENT)
    let stmt = prepare(&mut l, db, "SELECT sum(value), count(*) FROM carray(?1)");
    let mut data: Vec<u8> = [10i64, 20, 30].iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(l.sqlite3_carray_bind(stmt, 1, &mut data, 3, CarrayType::SQLITE_CARRAY_INT64), Ok(()));
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!((l.sqlite3_column_int64(stmt, 0), l.sqlite3_column_int64(stmt, 1)), (60, 3));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // carray_bind_v2: the array kept, a Rust value dropped with it
    let stmt = prepare(&mut l, db, "SELECT sum(value) FROM carray(?1)");
    let mut data: Vec<u8> = [1.5f64, 2.5].iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(l.sqlite3_carray_bind_v2(stmt, 1, &mut data, 2, CarrayType::SQLITE_CARRAY_DOUBLE, Some(Box::new(()))), Ok(()));
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_double(stmt, 0), 4.0);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
}

#[test]
fn rtree_callbacks() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE VIRTUAL TABLE r USING rtree(id, x0, x1); INSERT INTO r VALUES (1, 0, 10), (2, 20, 30), (3, 25, 26)");
    // a geometry: boxes that start at or after its parameter
    let rc = l.sqlite3_rtree_geometry_callback(
        db,
        c"after",
        Some(Box::new(|l: &mut Library, g: Option<Handle<sqlite3_rtree_geometry>>, coord: &[f64], res: &mut i32| {
            let g = g.unwrap();
            let (n, p) = { let v = l.view(g); (v.nParam(), v.aParam()) };
            assert_eq!((n, coord.len()), (1, 2));
            *res = (coord[0] >= l.get(p.unwrap(), 0)) as i32;
            OK
        })),
    );
    assert_eq!(rc, Ok(()));
    let stmt = prepare(&mut l, db, "SELECT group_concat(id) FROM (SELECT id FROM r WHERE id MATCH after(20) ORDER BY id)");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_text(stmt, 0), Some(c"2,3"));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // a query function: every box, fully within, scored by its start
    let rc = l.sqlite3_rtree_query_callback(
        db,
        c"everywhere",
        Some(Box::new(|l: &mut Library, q: Option<Handle<sqlite3_rtree_query_info>>| {
            let q = q.unwrap();
            let c = l.view(q).aCoord();
            let x0 = l.get(c.unwrap(), 0);
            let mut v = l.view_mut(q);
            v.set_eWithin(2); // (sqlite3rtree.h FULLY_WITHIN)
            v.set_rScore(x0);
            OK
        })),
    );
    assert_eq!(rc, Ok(()));
    let stmt = prepare(&mut l, db, "SELECT count(*) FROM r WHERE id MATCH everywhere()");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int64(stmt, 0), 3);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
}

/// A geometry is a function for every encoding: one registered for some of
/// them before the memory ended works, as in SQLite (ox-sqlite issue 124).
#[test]
fn a_geometry_registered_for_some_encodings() {
    let name = "g".repeat(200);
    let sql = format!("SELECT count(*) FROM r WHERE id MATCH {name}()");
    let (mut some, mut done) = (0, false);
    for k in 0.. {
        let mut l = Library::new();
        let db = open(&mut l);
        exec(&mut l, db, "CREATE VIRTUAL TABLE r USING rtree(id, x0, x1); INSERT INTO r VALUES (1, 0, 10), (2, 20, 30)");
        let used = l.sqlite3_memory_used();
        l.sqlite3_hard_heap_limit64(used + 8 * k);
        let every = |_: &mut Library, _: Option<Handle<sqlite3_rtree_geometry>>, _: &[f64], res: &mut i32| {
            *res = 1;
            OK
        };
        let r = l.sqlite3_rtree_geometry_callback(db, name.as_str(), Some(Box::new(every)));
        l.sqlite3_hard_heap_limit64(0);
        match r {
            Ok(()) => done = true,
            Err(e) => assert_eq!(e.code, SQLITE_NOMEM, "{k}"),
        }
        match l.sqlite3_prepare_v2(db, Some(sql.as_bytes())) {
            Ok((s, _)) => {
                let s = s.unwrap();
                assert_eq!(l.sqlite3_step(s), Ok(Step::Row), "{k}");
                assert_eq!(l.sqlite3_column_int64(s, 0), 2, "{k}");
                l.sqlite3_finalize(s).unwrap();
                some += !done as i32;
            }
            Err(e) => assert!(!done && e.message.as_deref().is_some_and(|m| m.starts_with("no such function")), "{k}: {e:?}"),
        }
        l.sqlite3_close(db).unwrap();
        if done {
            break;
        }
    }
    assert!(some > 0, "never registered in part");
}

fn ext_answer(l: &mut Library, db: Option<Handle<sqlite3>>, _err: &mut Option<std::ffi::CString>) -> i32 {
    exec(l, db.unwrap(), "CREATE TEMP TABLE ext(x); INSERT INTO ext VALUES (42)");
    OK
}

fn ext_refuses(_l: &mut Library, _db: Option<Handle<sqlite3>>, err: &mut Option<std::ffi::CString>) -> i32 {
    *err = Some(c"no, thanks".to_owned());
    SQLITE_ERROR
}

#[test]
fn auto_extensions_are_fns() {
    // an extension's entry point is a Rust `fn`: the same `fn` is the same
    // C function pointer (registered once, cancelled by it)
    let mut l = Library::new();
    assert_eq!(l.sqlite3_auto_extension(Some(ext_answer)), Ok(()));
    assert_eq!(l.sqlite3_auto_extension(Some(ext_answer)), Ok(()));
    let db = open(&mut l);
    let stmt = prepare(&mut l, db, "SELECT count(*), sum(x) FROM ext");
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!((l.sqlite3_column_int64(stmt, 0), l.sqlite3_column_int64(stmt, 1)), (1, 42));
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
    // its error: the open fails with the extension's message
    assert_eq!(l.sqlite3_auto_extension(Some(ext_refuses)), Ok(()));
    // (the message read from the handle, which is closed)
    let e = l.sqlite3_open(c":memory:").unwrap_err();
    assert_eq!(e.code, SQLITE_ERROR);
    assert!(e.message.unwrap().contains("no, thanks"));
    assert_eq!(l.sqlite3_cancel_auto_extension(Some(ext_refuses)), 1);
    assert_eq!(l.sqlite3_cancel_auto_extension(Some(ext_refuses)), 0);
    let db = open(&mut l);
    assert_eq!(l.sqlite3_close(db), Ok(()));
    l.sqlite3_reset_auto_extension();
    assert_eq!(l.sqlite3_cancel_auto_extension(Some(ext_answer)), 0);
    // deprecated: the library never calls the alarm
    assert_eq!(l.sqlite3_memory_alarm(Some(Box::new(|_l: &mut Library, _used: i64, _n: i32| panic!("never called"))), 1 << 20), Ok(()));
}

#[test]
fn trace_events_read_by_their_type() {
    // P and X depend on the event: read with the Library's accessors
    let mut l = Library::new();
    let db = open(&mut l);
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let s = seen.clone();
    let rc = l.sqlite3_trace_v2(
        db,
        TraceFlags::SQLITE_TRACE_STMT | TraceFlags::SQLITE_TRACE_ROW,
        Some(Box::new(move |l: &mut Library, ev: TraceEvent| {
            let (stmt, what) = match ev {
                TraceEvent::Stmt { stmt, sql } => (stmt, format!("stmt {}", sql.to_str().unwrap())),
                TraceEvent::Row { stmt } => (stmt, "row".to_owned()),
                ev => panic!("{ev:?}"),
            };
            let sql = l.sqlite3_sql(stmt).map(|s| s.to_str().unwrap().to_owned());
            s.lock().unwrap().push((what, sql));
            0
        })),
    );
    assert_eq!(rc, Ok(()));
    exec(&mut l, db, "SELECT 1 UNION ALL SELECT 2");
    let q = Some("SELECT 1 UNION ALL SELECT 2".to_owned());
    assert_eq!(*seen.lock().unwrap(), vec![("stmt SELECT 1 UNION ALL SELECT 2".to_owned(), q.clone()), ("row".to_owned(), q.clone()), ("row".to_owned(), q)]);
    assert_eq!(l.sqlite3_trace_v2(db, TraceFlags(0), None), Ok(()));
}

#[test]
fn utf16_endianness_deser_dbconfig_and_concurrent_changeset_iters() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    struct Dropped(Arc<AtomicUsize>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let one_text = |l: &mut Library, db: Handle<sqlite3>, sql: &str| -> String {
        let s = prepare(l, db, sql);
        assert_eq!(l.sqlite3_step(s), Ok(Step::Row), "{sql}");
        let v = l.sqlite3_column_text(s, 0).unwrap().to_str().unwrap().to_owned();
        assert_eq!(l.sqlite3_finalize(s), Ok(()));
        v
    };

    let mut l = Library::new();
    let db = open(&mut l);

    // sqlite3_value_text16be and sqlite3_value_text16le decode with the right byte order.
    let rc = l.sqlite3_create_function_v2(
        db,
        c"u16eq",
        1,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let v = Some(args[0]);
            let be = l.sqlite3_value_text16be(v.unwrap()).unwrap();
            let le = l.sqlite3_value_text16le(v.unwrap()).unwrap();
            l.sqlite3_result_int(ctx.unwrap(), i32::from(be == le && be == "AB€".encode_utf16().collect::<Vec<u16>>()));
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one_text(&mut l, db, "SELECT u16eq('AB€')"), "1");

    // sqlite3_deserialize with FREEONCLOSE that fails must not UAF on copy-back (szDb > szBuf triggers sqlite3_free).
    let mut bad = vec![0xFFu8; 4096];
    let rc = l.sqlite3_deserialize(db, Some("main"), Some(&mut bad[..]), 8192, DeserializeFlags::SQLITE_DESERIALIZE_FREEONCLOSE);
    assert!(rc.is_err());

    // sqlite3_db_config(SQLITE_DBCONFIG_MAINDBNAME) keeps the C string alive after the call.
    assert_eq!(l.sqlite3_db_config(db, DbConfig::SQLITE_DBCONFIG_MAINDBNAME, &mut [Arg::Text(c"appdb")]), Ok(()));
    exec(&mut l, db, "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t VALUES (1, 'a')");
    assert_eq!(one_text(&mut l, db, "SELECT count(*) FROM appdb.t"), "1");

    // sqlite3changeset_start_v2_strm with two simultaneous iterators and same flags (0), plus cleanup on finalize.
    let make_cs = |l: &mut Library, sql: &str| -> Vec<u8> {
        let d = open(l);
        exec(l, d, "CREATE TABLE t(id INTEGER PRIMARY KEY, v INT)");
        let s = l.sqlite3session_create(d, c"main").unwrap();
        assert_eq!(l.sqlite3session_attach(s, None), Ok(()));
        exec(l, d, sql);
        let out = Arc::new(Mutex::new(Vec::<u8>::new()));
        let o = out.clone();
        assert_eq!(
            l.sqlite3session_changeset_strm(
                s,
                Some(Box::new(move |_l: &mut Library, b: &[u8]| {
                    o.lock().unwrap().extend_from_slice(b);
                    OK
                })),
            ),
            Ok(())
        );
        l.sqlite3session_delete(s);
        assert_eq!(l.sqlite3_close(d), Ok(()));
        let v = out.lock().unwrap().clone();
        v
    };
    let cs1 = make_cs(&mut l, "INSERT INTO t VALUES (10, 1)");
    let cs2 = make_cs(&mut l, "INSERT INTO t VALUES (20, 2)");
    let (d1, d2) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let make_strm = |bytes: Vec<u8>, cnt: Arc<AtomicUsize>| {
        let at = AtomicUsize::new(0);
        let guard = Dropped(cnt);
        Box::new(move |_l: &mut Library, buf: &mut [u8], n: &mut i32| {
            let _keep = &guard;
            let pos = at.load(Ordering::SeqCst);
            let k = (bytes.len() - pos).min(buf.len()).min(4);
            buf[..k].copy_from_slice(&bytes[pos..pos + k]);
            at.store(pos + k, Ordering::SeqCst);
            *n = k as i32;
            OK
        }) as Box<dyn Fn(&mut Library, &mut [u8], &mut i32) -> i32 + Send + Sync>
    };
    let it1 = l.sqlite3changeset_start_v2_strm(Some(make_strm(cs1, d1.clone())), ChangesetStartFlags(0)).unwrap();
    let it2 = l.sqlite3changeset_start_v2_strm(Some(make_strm(cs2, d2.clone())), ChangesetStartFlags(0)).unwrap();
    assert_eq!(d1.load(Ordering::SeqCst), 0);
    assert_eq!(l.sqlite3changeset_next(it1), Ok(Step::Row));
    assert_eq!(l.sqlite3changeset_next(it2), Ok(Step::Row));
    assert_eq!(l.sqlite3changeset_finalize(it1), Ok(()));
    assert_eq!(d1.load(Ordering::SeqCst), 1);
    assert_eq!(d2.load(Ordering::SeqCst), 0);
    assert_eq!(l.sqlite3changeset_finalize(it2), Ok(()));
    assert_eq!(d2.load(Ordering::SeqCst), 1);
}

// ---- errors and panics that read well

#[test]
fn errors_show_sqlites_name_number_message_and_offset() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, "CREATE TABLE t(x UNIQUE); INSERT INTO t VALUES (1)");
    let e = l.sqlite3_exec(db, "INSERT INTO t VALUES (1)", None).unwrap_err();
    assert_eq!(e.to_string(), "SQLITE_CONSTRAINT_UNIQUE (2067): UNIQUE constraint failed: t.x");
    let e = l.sqlite3_prepare_v2(db, Some(b"SELECT nosuch FROM t")).unwrap_err();
    assert_eq!(e.to_string(), "SQLITE_ERROR (1): no such column: nosuch at offset 7");
    assert_eq!(e.offset, Some(7));
    // (no offset where SQLite gives none)
    let e = l.sqlite3_prepare_v2(db, Some(b"SELECT * FROM nowhere")).unwrap_err();
    assert_eq!((e.to_string().as_str(), e.offset), ("SQLITE_ERROR (1): no such table: nowhere", None));
    // a code alone: its name and number
    assert_eq!(ResultCode::SQLITE_BUSY.to_string(), "SQLITE_BUSY");
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn an_engine_fault_panics_with_the_function_and_a_request() {
    let mut l = Library::new();
    let db = open(&mut l);
    assert_eq!(l.sqlite3_close(db), Ok(()));
    // a connection used after it was closed: the engine's checked access stops
    let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = l.sqlite3_exec(db, "SELECT 1", None);
    }))
    .unwrap_err();
    let msg = p.downcast_ref::<String>().map(String::as_str).unwrap_or_default();
    assert!(msg.starts_with("ox-sqlite: sqlite3_exec stopped on a checked access in the translated engine"), "{msg}");
    assert!(msg.contains("fault of the translation") && msg.contains("please report it"), "{msg}");
}

#[test]
fn a_closures_own_panic_goes_through_unchanged() {
    let mut l = Library::new();
    let db = open(&mut l);
    let rc = l.sqlite3_create_function(
        db,
        "boom",
        0,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|_l: &mut Library, _ctx: Option<Handle<sqlite3_context>>, _args: &[Handle<sqlite3_value>]| {
            panic!("mine")
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let s = prepare(&mut l, db, "SELECT boom()");
    let p = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = l.sqlite3_step(s);
    }))
    .unwrap_err();
    assert_eq!(p.downcast_ref::<&str>(), Some(&"mine"));
}

/// A panic of the `Drop` of what a closure owns ends there, whoever drops it:
/// it is neither the engine's nor the call's.
#[test]
fn a_closures_drop_that_panics_leaves_the_library_as_it_is() {
    struct Loud;
    impl Drop for Loud {
        fn drop(&mut self) {
            panic!("mine")
        }
    }
    let mut l = Library::new();
    let db = open(&mut l);
    for _ in 0..2 {
        let loud = Loud;
        let f = move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, _args: &[Handle<sqlite3_value>]| {
            let _ = &loud;
            l.sqlite3_result_int64(ctx.unwrap(), 1);
        };
        // (the second takes the place of the first, which is dropped)
        assert_eq!(l.sqlite3_create_function(db, "f", 0, FunctionFlags::SQLITE_UTF8, Some(Box::new(f)), None, None), Ok(()));
    }
    let s = prepare(&mut l, db, "SELECT f()");
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn a_panic_through_the_engine_stops_the_library() {
    // the panic comes in the middle of an INSERT (ox-sqlite issue 66): none of
    // its rows is in the file, which another library can open at once
    let path = std::env::temp_dir().join(format!("ox-sqlite-stopped-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let path = path.to_str().unwrap();
    let mut l = Library::new();
    let db = l.sqlite3_open(path).unwrap();
    let s = "CREATE TABLE t(x PRIMARY KEY); INSERT INTO t VALUES (0)";
    assert_eq!(l.sqlite3_exec(db, s, None), Ok(()));
    let boom = |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
        let i = l.sqlite3_value_int64(args[0]);
        assert!(i < 500, "mine");
        l.sqlite3_result_int64(ctx.unwrap(), i);
    };
    assert_eq!(l.sqlite3_create_function(db, "boom", 1, FunctionFlags::SQLITE_UTF8, Some(Box::new(boom)), None, None), Ok(()));
    let insert = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 900) INSERT INTO t SELECT boom(i) FROM n";
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l.sqlite3_exec(db, insert, None))).is_err());

    let e = l.sqlite3_exec(db, "INSERT INTO t VALUES (-1)", None).unwrap_err();
    assert_eq!(e.code, SQLITE_INTERNAL);
    assert!(e.to_string().contains("stopped with a panic in an earlier call"), "{e}");
    assert_eq!(l.sqlite3_open(path).unwrap_err().code, SQLITE_INTERNAL);
    assert_eq!(l.sqlite3_close(db).unwrap_err().code, SQLITE_INTERNAL);

    let mut other = Library::new();
    let db = other.sqlite3_open(path).unwrap();
    let count = prepare(&mut other, db, "SELECT count(*) FROM t");
    assert_eq!(other.sqlite3_step(count), Ok(Step::Row));
    assert_eq!(other.sqlite3_column_int64(count, 0), 1);
    assert_eq!(other.sqlite3_finalize(count), Ok(()));
    drop(l);
    assert_eq!(other.sqlite3_exec(db, "INSERT INTO t VALUES (1)", None), Ok(()));
    assert_eq!(other.sqlite3_close(db), Ok(()));
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_refused_handle_does_not_stop_the_library() {
    // nothing of the engine ran: the caller's error alone
    let mut l = Library::new();
    let db = open(&mut l);
    let s = prepare(&mut l, db, "SELECT 1");
    assert_eq!(l.sqlite3_finalize(s), Ok(()));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l.sqlite3_step(s))).is_err());
    assert_eq!(l.sqlite3_exec(db, "CREATE TABLE t(x)", None), Ok(()));
    assert_eq!(l.sqlite3_close(db), Ok(()));
}
