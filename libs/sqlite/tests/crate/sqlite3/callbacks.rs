//! SQLite's Level 1 callbacks (`capi`) from the safe translation:
//! closures the library calls, given the `Library` and what C passes,
//! dropped when the library drops them (a destructor), when replaced, or
//! after the call they were lent to. Safe code only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use std::ffi::CStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const OK: i32 = SQLITE_OK;

fn open(l: &mut Library) -> Handle<sqlite3> {
    l.sqlite3_open(c":memory:").expect("a connection")
}

fn exec(l: &mut Library, db: Handle<sqlite3>, sql: &CStr) {
    let rc = l.sqlite3_exec(db, sql, None);
    let err = rc.as_ref().err().and_then(|e| e.message.clone());
    assert_eq!(rc, Ok(()), "{sql:?}: {err:?}");
}

/// The rows of a query, as text (sqlite3_exec's callback).
fn rows(l: &mut Library, db: Handle<sqlite3>, sql: &CStr) -> Vec<Vec<Option<String>>> {
    let out = Arc::new(Mutex::new(Vec::new()));
    let o = out.clone();
    let rc = l.sqlite3_exec(db, sql, Some(Box::new(move |_l: &mut Library, values: &[Option<&CStr>], _names: &[Option<&CStr>]| {
            o.lock().unwrap().push(values.iter().map(|v| v.map(|s| s.to_str().unwrap().to_owned())).collect());
            0
        })));
    assert_eq!(rc, Ok(()), "{sql:?}");
    Arc::try_unwrap(out).unwrap().into_inner().unwrap()
}

fn one(l: &mut Library, db: Handle<sqlite3>, sql: &CStr) -> String {
    rows(l, db, sql)[0][0].clone().unwrap_or_default()
}

/// Counts its drops (what a closure captures is dropped with it).
struct Dropped(Arc<AtomicUsize>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn exec_callback_rows_and_names() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 'x'), (2, NULL)");
    let names = Arc::new(Mutex::new(Vec::new()));
    let n = names.clone();
    let rc = l.sqlite3_exec(db, c"SELECT a, b FROM t ORDER BY a", Some(Box::new(move |_l: &mut Library, _v: &[Option<&CStr>], cols: &[Option<&CStr>]| {
            n.lock().unwrap().push(cols.iter().map(|c| c.unwrap().to_owned()).collect::<Vec<_>>());
            0
        })));
    assert_eq!(rc, Ok(()));
    assert_eq!(names.lock().unwrap()[0], vec![c"a".to_owned(), c"b".to_owned()]);
    assert_eq!(rows(&mut l, db, c"SELECT a, b FROM t ORDER BY a"), vec![
        vec![Some("1".into()), Some("x".into())],
        vec![Some("2".into()), None]
    ]);
    // a callback that stops: SQLITE_ABORT
    let rc = l.sqlite3_exec(
        db,
        c"SELECT a FROM t",
        Some(Box::new(|_l: &mut Library, _v: &[Option<&CStr>], _c: &[Option<&CStr>]| 1)));
    let err = rc.as_ref().err().and_then(|e| e.message.clone());
    assert_eq!(rc.map_err(|e| e.code), Err(SQLITE_ABORT));
    assert_eq!(err.as_deref(), Some("query aborted"));
}

#[test]
fn scalar_function_and_its_destructor() {
    let mut l = Library::new();
    let db = open(&mut l);
    let drops = Arc::new(AtomicUsize::new(0));
    let d = Dropped(drops.clone());
    let rc = l.sqlite3_create_function_v2(
        db,
        c"half",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        Some(Box::new(move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let _ = &d;
            let x = l.sqlite3_value_double(args[0]);
            l.sqlite3_result_double(ctx.unwrap(), x / 2.0);
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one(&mut l, db, c"SELECT half(5)"), "2.5");
    // the function uses the library inside: a query from the function
    let rc = l.sqlite3_create_function_v2(
        db,
        c"version_of",
        0,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, _a: &[Handle<sqlite3_value>]| {
            let v = l.sqlite3_libversion().unwrap().to_bytes().to_vec();
            l.sqlite3_result_text(ctx.unwrap(), Some(&v));
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one(&mut l, db, c"SELECT version_of()"), SQLITE_VERSION.to_str().unwrap());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    // replaced: the library calls the destructor, the closure is dropped
    let rc = l.sqlite3_create_function_v2(db, c"half", 1, FunctionFlags::SQLITE_UTF8, None, None, None);
    assert_eq!(rc, Ok(()));
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(l.sqlite3_close(db), Ok(()));
}

#[test]
fn aggregate_and_window_functions() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(x); INSERT INTO t VALUES (1), (2), (3), (4)");
    // an aggregate: its state in the library's aggregate context
    let step = |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, a: &[Handle<sqlite3_value>]| {
        let x = l.sqlite3_value_int64(a[0]);
        let s = l.sqlite3_aggregate_context(ctx.unwrap(), 8).unwrap();
        let v = i64::from_le_bytes(s[..8].try_into().unwrap()) + x;
        s[..8].copy_from_slice(&v.to_le_bytes());
    };
    let fin = |l: &mut Library, ctx: Option<Handle<sqlite3_context>>| {
        // (the same size as xStep's, as C does: no rows, a zeroed one)
        let v = l.sqlite3_aggregate_context(ctx.unwrap(), 8).map_or(0, |s| i64::from_le_bytes(s[..8].try_into().unwrap()));
        l.sqlite3_result_int64(ctx.unwrap(), v);
    };
    assert_eq!(l.sqlite3_create_function_v2(db, c"mysum", 1, FunctionFlags::SQLITE_UTF8, None, Some(Box::new(step)), Some(Box::new(fin))), Ok(()));
    assert_eq!(one(&mut l, db, c"SELECT mysum(x) FROM t"), "10");
    // a window function: its state in Rust, shared by its closures
    let total = Arc::new(Mutex::new(0i64));
    let (t1, t2, t3, t4) = (total.clone(), total.clone(), total.clone(), total.clone());
    let rc = l.sqlite3_create_window_function(
        db,
        c"winsum",
        1,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(move |l: &mut Library, _c: Option<Handle<sqlite3_context>>, a: &[Handle<sqlite3_value>]| {
            *t1.lock().unwrap() += l.sqlite3_value_int64(a[0]);
        })),
        Some(Box::new(move |l: &mut Library, c: Option<Handle<sqlite3_context>>| {
            l.sqlite3_result_int64(c.unwrap(), *t2.lock().unwrap());
        })),
        Some(Box::new(move |l: &mut Library, c: Option<Handle<sqlite3_context>>| {
            l.sqlite3_result_int64(c.unwrap(), *t3.lock().unwrap());
        })),
        Some(Box::new(move |l: &mut Library, _c: Option<Handle<sqlite3_context>>, a: &[Handle<sqlite3_value>]| {
            *t4.lock().unwrap() -= l.sqlite3_value_int64(a[0]);
        })),
    );
    assert_eq!(rc, Ok(()));
    let r = rows(&mut l, db, c"SELECT winsum(x) OVER (ORDER BY x ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t");
    let r: Vec<String> = r.into_iter().map(|row| row[0].clone().unwrap()).collect();
    assert_eq!(r, vec!["1", "3", "5", "7"]);
}

#[test]
fn collations() {
    let mut l = Library::new();
    let db = open(&mut l);
    let drops = Arc::new(AtomicUsize::new(0));
    let d = Dropped(drops.clone());
    let rc = l.sqlite3_create_collation_v2(
        db,
        c"reverse",
        TextEncoding::SQLITE_UTF8,
        Some(Box::new(move |_l: &mut Library, a: &[u8], b: &[u8]| {
            let _ = &d;
            b.cmp(a) as i32
        })),
    );
    assert_eq!(rc, Ok(()));
    exec(&mut l, db, c"CREATE TABLE t(s); INSERT INTO t VALUES ('a'), ('c'), ('b')");
    let r = rows(&mut l, db, c"SELECT s FROM t ORDER BY s COLLATE reverse");
    assert_eq!(r.concat(), vec![Some("c".into()), Some("b".into()), Some("a".into())]);
    // a collation needed: made when a statement asks for it
    let rc = l.sqlite3_collation_needed(
        db,
        Some(Box::new(|l: &mut Library, db: Option<Handle<sqlite3>>, _enc: i32, name: Option<&CStr>| {
            assert_eq!(name, Some(c"nocase2"));
            let _ = l.sqlite3_create_collation(
                db.unwrap(),
                c"nocase2",
                TextEncoding::SQLITE_UTF8,
                Some(Box::new(|_l: &mut Library, a: &[u8], b: &[u8]| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()) as i32)),
            );
        })),
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one(&mut l, db, c"SELECT 'ABC' = 'abc' COLLATE nocase2"), "1");
    assert_eq!(l.sqlite3_close(db), Ok(()));
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn hooks() {
    let mut l = Library::new();
    let db = open(&mut l);
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let (a, b, c, e) = (log.clone(), log.clone(), log.clone(), log.clone());
    l.sqlite3_commit_hook(db, Some(Box::new(move |_l: &mut Library| {
        a.lock().unwrap().push("commit".into());
        0
    })));
    l.sqlite3_rollback_hook(db, Some(Box::new(move |_l: &mut Library| b.lock().unwrap().push("rollback".into()))));
    l.sqlite3_update_hook(
        db,
        Some(Box::new(move |_l: &mut Library, op: i32, dbname: Option<&CStr>, table: Option<&CStr>, rowid: i64| {
            assert_eq!(dbname, Some(c"main"));
            c.lock().unwrap().push(format!("{op} {} {rowid}", table.unwrap().to_str().unwrap()));
        })),
    );
    l.sqlite3_preupdate_hook(
        db,
        Some(Box::new(move |l: &mut Library, db: Option<Handle<sqlite3>>, op: i32, _d: Option<&CStr>, _t: Option<&CStr>, k1: i64, k2: i64| {
            assert_eq!(l.sqlite3_preupdate_count(db.unwrap()), 1);
            e.lock().unwrap().push(format!("pre {op} {k1} {k2}"));
        })),
    );
    exec(&mut l, db, c"CREATE TABLE t(a); INSERT INTO t VALUES (7); BEGIN; DELETE FROM t; ROLLBACK");
    let got = log.lock().unwrap().clone();
    assert_eq!(got, vec![
        "commit",
        &format!("pre {SQLITE_INSERT} 1 1"),
        &format!("{SQLITE_INSERT} t 1"),
        "commit",
        &format!("pre {SQLITE_DELETE} 1 1"),
        &format!("{SQLITE_DELETE} t 1"),
        "rollback"
    ]);
    // a commit hook that refuses: the commit becomes a rollback
    l.sqlite3_commit_hook(db, Some(Box::new(|_l: &mut Library| 1)));
    let rc = l.sqlite3_exec(db, c"INSERT INTO t VALUES (8)", None);
    assert_eq!(rc.map_err(|e| e.code), Err(SQLITE_CONSTRAINT));
    assert_eq!(l.sqlite3_extended_errcode(db), ResultCode::SQLITE_CONSTRAINT_COMMITHOOK);
    l.sqlite3_commit_hook(db, None);
    assert_eq!(one(&mut l, db, c"SELECT count(*) FROM t"), "1");
}

#[test]
fn replaced_closures_are_dropped() {
    let mut l = Library::new();
    let db = open(&mut l);
    let drops = Arc::new(AtomicUsize::new(0));
    for _ in 0..3 {
        let d = Dropped(drops.clone());
        assert_eq!(l.sqlite3_busy_handler(db, Some(Box::new(move |_l: &mut Library, _n: i32| {
            let _ = &d;
            0
        }))), Ok(()));
    }
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    assert_eq!(l.sqlite3_busy_handler(db, None), Ok(()));
    assert_eq!(drops.load(Ordering::SeqCst), 3);
    // dropped with the library
    let d = Dropped(drops.clone());
    l.sqlite3_progress_handler(db, 1, Some(Box::new(move |_l: &mut Library| {
        let _ = &d;
        0
    })));
    drop(l);
    assert_eq!(drops.load(Ordering::SeqCst), 4);
}

#[test]
fn busy_handler_between_connections() {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-cb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = std::ffi::CString::new(dir.join("busy.db").to_str().unwrap()).unwrap();
    let mut l = Library::new();
    let a = l.sqlite3_open(&path).unwrap();
    let b = l.sqlite3_open(&path).unwrap();
    exec(&mut l, a, c"CREATE TABLE t(x); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1)");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let c = calls.clone();
    let _ = l.sqlite3_busy_handler(b, Some(Box::new(move |_l: &mut Library, n: i32| {
        c.lock().unwrap().push(n);
        (n < 2) as i32
    })));
    let rc = l.sqlite3_exec(b, c"SELECT * FROM t", None);
    assert_eq!(rc.map_err(|e| e.code), Err(SQLITE_BUSY));
    assert_eq!(*calls.lock().unwrap(), vec![0, 1, 2]);
    exec(&mut l, a, c"COMMIT");
    assert_eq!(one(&mut l, b, c"SELECT x FROM t"), "1");
    let _ = l.sqlite3_close(a);
    let _ = l.sqlite3_close(b);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn authorizer_progress_and_trace() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE secret(x); CREATE TABLE open(y)");
    let _ = l.sqlite3_set_authorizer(
        db,
        Some(Box::new(|_l: &mut Library, op: i32, a: Option<&CStr>, _b: Option<&CStr>, _c: Option<&CStr>, _d: Option<&CStr>| {
            if op == SQLITE_READ && a == Some(c"secret") { SQLITE_DENY } else { SQLITE_OK }
        })),
    );
    let rc = l.sqlite3_exec(db, c"SELECT * FROM secret", None);
    let err = rc.as_ref().err().and_then(|e| e.message.clone());
    assert_eq!(rc.map_err(|e| e.code), Err(SQLITE_AUTH));
    assert_eq!(err.as_deref(), Some("access to secret.x is prohibited"));
    assert_eq!(l.sqlite3_set_authorizer(db, None), Ok(()));
    // progress: interrupts a long query
    let n = Arc::new(AtomicUsize::new(0));
    let k = n.clone();
    l.sqlite3_progress_handler(db, 100, Some(Box::new(move |_l: &mut Library| (k.fetch_add(1, Ordering::SeqCst) >= 3) as i32)));
    let rc = l.sqlite3_exec(db, c"WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c) SELECT count(*) FROM c", None);
    assert_eq!(rc.map_err(|e| e.code), Err(SQLITE_INTERRUPT));
    assert_eq!(n.load(Ordering::SeqCst), 4);
    l.sqlite3_progress_handler(db, 0, None);
    // trace_v2: each statement's SQL (X: its text, read through the library)
    let sqls = Arc::new(Mutex::new(Vec::new()));
    let s = sqls.clone();
    let rc = l.sqlite3_trace_v2(
        db,
        TraceFlags::SQLITE_TRACE_STMT,
        Some(Box::new(move |l: &mut Library, ev: TraceEvent| {
            let TraceEvent::Stmt { stmt, sql } = ev else { panic!("{ev:?}") };
            let text = l.sqlite3_sql(stmt).unwrap().to_owned();
            assert_eq!(sql, text);
            s.lock().unwrap().push(text);
            0
        })),
    );
    assert_eq!(rc, Ok(()));
    exec(&mut l, db, c"SELECT 1; SELECT 2");
    // (sqlite3_exec prepares the rest of the text: a statement's text ends with its `;`)
    assert_eq!(*sqls.lock().unwrap(), vec![c"SELECT 1;".to_owned(), c"SELECT 2".to_owned()]);
}

#[test]
fn values_the_library_keeps() {
    let mut l = Library::new();
    let db = open(&mut l);
    // client data: a Rust value per name
    assert_eq!(l.sqlite3_set_clientdata(db, c"k", Some(Box::new(String::from("v")))), Ok(()));
    assert_eq!(l.sqlite3_get_clientdata(db, c"k").and_then(|v| v.downcast_ref::<String>()).map(|s| s.as_str()), Some("v"));
    assert!(l.sqlite3_get_clientdata(db, c"none").is_none());
    // a pointer bound and read back by a function (sqlite3_value_pointer)
    let rc = l.sqlite3_create_function_v2(
        db,
        c"peek",
        1,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, a: &[Handle<sqlite3_value>]| {
            let n = l.sqlite3_value_pointer(a[0], c"vec").and_then(|v| v.downcast_mut::<Vec<i32>>()).map(|v| {
                v.push(4);
                v.len() as i64
            });
            l.sqlite3_result_int64(ctx.unwrap(), n.unwrap_or(-1));
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let (stmt, _) = l.sqlite3_prepare_v2(db, Some(b"SELECT peek(?1)")).unwrap();
    let stmt = stmt.unwrap();
    assert_eq!(l.sqlite3_bind_pointer(stmt, 1, Some(Box::new(vec![1, 2, 3])), c"vec"), Ok(()));
    assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_int64(stmt, 0), 4);
    assert_eq!(l.sqlite3_finalize(stmt), Ok(()));
    // auxiliary data: kept for the same argument, given back on the next row
    let rc = l.sqlite3_create_function_v2(
        db,
        c"cached",
        1,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, _a: &[Handle<sqlite3_value>]| {
            let hit = l.sqlite3_get_auxdata(ctx.unwrap(), 0).and_then(|v| v.downcast_ref::<u8>()).is_some();
            if !hit {
                l.sqlite3_set_auxdata(ctx.unwrap(), 0, Some(Box::new(1u8)));
            }
            l.sqlite3_result_int(ctx.unwrap(), hit as i32);
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let r = rows(&mut l, db, c"SELECT cached('x') FROM (VALUES (1), (2), (3))");
    assert_eq!(r.concat(), vec![Some("0".into()), Some("1".into()), Some("1".into())]);
}

#[test]
fn a_panic_in_a_closure() {
    let mut l = Library::new();
    let db = open(&mut l);
    let rc = l.sqlite3_create_function_v2(
        db,
        c"boom",
        0,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|_l: &mut Library, _c: Option<Handle<sqlite3_context>>, _a: &[Handle<sqlite3_value>]| panic!("boom"))),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| one(&mut l, db, c"SELECT boom()")));
    assert!(r.is_err());
    // the library has its memory back
    assert_eq!(l.sqlite3_libversion(), Some(SQLITE_VERSION));
}

#[test]
fn changesets_streamed() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(id INTEGER PRIMARY KEY, v)");
    let s = l.sqlite3session_create(db, c"main").unwrap();
    // only table t: a filter the session holds
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    l.sqlite3session_table_filter(s, Some(Box::new(move |_l: &mut Library, t: Option<&CStr>| {
        a.lock().unwrap().push(t.unwrap().to_owned());
        1
    })));
    assert_eq!(l.sqlite3session_attach(s, None), Ok(()));
    exec(&mut l, db, c"INSERT INTO t VALUES (1, 'a'), (2, 'b')");
    assert_eq!(*asked.lock().unwrap(), vec![c"t".to_owned()]);
    // the changeset, streamed out in pieces
    let out = Arc::new(Mutex::new(Vec::<u8>::new()));
    let o = out.clone();
    let rc = l.sqlite3session_changeset_strm(s, Some(Box::new(move |_l: &mut Library, b: &[u8]| {
        o.lock().unwrap().extend_from_slice(b);
        OK
    })));
    assert_eq!(rc, Ok(()));
    let cs = out.lock().unwrap().clone();
    assert!(!cs.is_empty());
    l.sqlite3session_delete(s);
    // applied to another database, streamed in a few bytes at a time
    let db2 = open(&mut l);
    exec(&mut l, db2, c"CREATE TABLE t(id INTEGER PRIMARY KEY, v); INSERT INTO t VALUES (2, 'old')");
    let at = AtomicUsize::new(0);
    let conflicts = Arc::new(Mutex::new(Vec::new()));
    let c = conflicts.clone();
    let rc = l.sqlite3changeset_apply_strm(
        db2,
        Some(Box::new(move |_l: &mut Library, buf: &mut [u8], n: &mut i32| {
            let pos = at.load(Ordering::SeqCst);
            let k = (cs.len() - pos).min(buf.len()).min(5);
            buf[..k].copy_from_slice(&cs[pos..pos + k]);
            at.store(pos + k, Ordering::SeqCst);
            *n = k as i32;
            OK
        })),
        Some(Box::new(|_l: &mut Library, t: Option<&CStr>| (t == Some(c"t")) as i32)),
        Some(Box::new(move |_l: &mut Library, kind: i32, _it: Option<Handle<sqlite3_changeset_iter>>| {
            c.lock().unwrap().push(kind);
            SQLITE_CHANGESET_REPLACE
        })),
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(*conflicts.lock().unwrap(), vec![SQLITE_CHANGESET_CONFLICT]);
    assert_eq!(rows(&mut l, db2, c"SELECT v FROM t ORDER BY id").concat(), vec![Some("a".into()), Some("b".into())]);
}

#[test]
fn callback_library_swap_is_rejected() {
    let mut l = Library::new();
    let db = open(&mut l);
    let rc = l.sqlite3_create_function_v2(
        db,
        c"swap_lib",
        0,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(|l: &mut Library, _ctx: Option<Handle<sqlite3_context>>, _args: &[Handle<sqlite3_value>]| {
            *l = Library::new();
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    let (stmt, _) = l.sqlite3_prepare_v2(db, Some(b"SELECT swap_lib()")).unwrap();
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = l.sqlite3_step(stmt.unwrap());
    }))
    .unwrap_err();
    let msg = err
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| err.downcast_ref::<&'static str>().copied())
        .unwrap_or("");
    assert!(msg.contains("callback replaced the Library"), "unexpected panic: {msg}");
}

#[test]
fn held_callbacks_released_on_replace_and_close() {
    let mut l = Library::new();
    let db = open(&mut l);

    // progress_handler replaces previous handler even when nOps changes, and None frees it.
    let p1 = Arc::new(AtomicUsize::new(0));
    let d1 = Dropped(p1.clone());
    l.sqlite3_progress_handler(
        db,
        10,
        Some(Box::new(move |_l: &mut Library| {
            let _keep = &d1;
            0
        })),
    );
    let p2 = Arc::new(AtomicUsize::new(0));
    let d2 = Dropped(p2.clone());
    l.sqlite3_progress_handler(
        db,
        20,
        Some(Box::new(move |_l: &mut Library| {
            let _keep = &d2;
            0
        })),
    );
    assert_eq!(p1.load(Ordering::SeqCst), 1);
    l.sqlite3_progress_handler(db, 0, None);
    assert_eq!(p2.load(Ordering::SeqCst), 1);

    // trace_v2 replaces previous handler even when mask changes, and sqlite3_close frees remaining held closures.
    let t1 = Arc::new(AtomicUsize::new(0));
    let dt1 = Dropped(t1.clone());
    assert_eq!(
        l.sqlite3_trace_v2(
            db,
            TraceFlags::SQLITE_TRACE_STMT,
            Some(Box::new(move |_l: &mut Library, _ev: TraceEvent| {
                let _keep = &dt1;
                0
            })),
        ),
        Ok(())
    );
    let t2 = Arc::new(AtomicUsize::new(0));
    let dt2 = Dropped(t2.clone());
    assert_eq!(
        l.sqlite3_trace_v2(
            db,
            TraceFlags::SQLITE_TRACE_PROFILE,
            Some(Box::new(move |_l: &mut Library, _ev: TraceEvent| {
                let _keep = &dt2;
                0
            })),
        ),
        Ok(())
    );
    assert_eq!(t1.load(Ordering::SeqCst), 1);

    // Session filter is freed immediately on sqlite3session_delete.
    let sf = Arc::new(AtomicUsize::new(0));
    let dsf = Dropped(sf.clone());
    let s = l.sqlite3session_create(db, c"main").unwrap();
    l.sqlite3session_table_filter(
        s,
        Some(Box::new(move |_l: &mut Library, _| {
            let _keep = &dsf;
            1
        })),
    );
    l.sqlite3session_delete(s);
    assert_eq!(sf.load(Ordering::SeqCst), 1);

    assert_eq!(l.sqlite3_close(db), Ok(()));
    assert_eq!(t2.load(Ordering::SeqCst), 1);
}

#[test]
fn reentrant_callbacks_and_self_unregister() {
    // (SQLite's tkt3718-4.1) a scalar UDF executing nested SQL that
    // invokes the same UDF 3 levels deep, plus deferred drop on self-removal
    // and unwind recovery of the active recursion depth.
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t1(a PRIMARY KEY, b);
        INSERT INTO t1 VALUES(1,'one'),(2,'two'),(3,'three'),(4,'four'),(5,'five');
        CREATE TABLE t2(a PRIMARY KEY, b);
        INSERT INTO t2 SELECT a+5, b FROM t1;
        INSERT INTO t2 SELECT a+15, b FROM t1;
        INSERT INTO t2 SELECT a+25, b FROM t1;");
    let rc = l.sqlite3_create_function_v2(
        db,
        c"sql",
        2,
        FunctionFlags::SQLITE_UTF8,
        Some(Box::new(move |l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            if l.sqlite3_value_int(args[0]) != 0 {
                if let Some(z) = l.sqlite3_value_text(args[1]) {
                    let z = z.to_owned();
                    let _ = l.sqlite3_exec(db, &z, None);
                }
            }
            l.sqlite3_result_null(ctx.unwrap());
        })),
        None,
        None,
    );
    assert_eq!(rc, Ok(()));
    exec(&mut l, db, c"BEGIN;
        INSERT INTO t2 SELECT a+0, sql(a==3,
            'INSERT INTO t2 SELECT a+10, sql(a==3, ''INSERT INTO t2 SELECT a+20, b FROM t1'') FROM t1'
        ) FROM t1;
        COMMIT;");
    assert_eq!(
        rows(&mut l, db, c"SELECT group_concat(a, ',') FROM (SELECT a FROM t2 WHERE (a%5)==0 ORDER BY a+0)"),
        vec![vec![Some("5,10,15,20,25,30".into())]]
    );
    assert_eq!(one(&mut l, db, c"PRAGMA integrity_check"), "ok");

    // Self-unregistration at depth 2 defers dropping captured data until outermost call returns
    // (using sqlite3_trace_v2, which allows clearing while statements are active).
    let drops = Arc::new(AtomicUsize::new(0));
    let d_guard = Dropped(drops.clone());
    let drops_in_cb = drops.clone();
    let depth = Arc::new(AtomicUsize::new(0));
    let depth_cb = depth.clone();
    let alive_at_depth1 = Arc::new(AtomicUsize::new(0));
    let alive_flag = alive_at_depth1.clone();
    let rc = l.sqlite3_trace_v2(
        db,
        TraceFlags::SQLITE_TRACE_STMT,
        Some(Box::new(move |l: &mut Library, _ev: TraceEvent| {
            let _keep = &d_guard;
            let d = depth_cb.fetch_add(1, Ordering::SeqCst);
            if d == 0 {
                let _ = l.sqlite3_exec(db, c"SELECT 2", None);
                if drops_in_cb.load(Ordering::SeqCst) == 0 {
                    alive_flag.store(1, Ordering::SeqCst);
                }
            } else if d == 1 {
                assert_eq!(l.sqlite3_trace_v2(db, TraceFlags(0), None), Ok(()));
            }
            0
        })),
    );
    assert_eq!(rc, Ok(()));
    assert_eq!(one(&mut l, db, c"SELECT 1"), "1");
    assert_eq!(alive_at_depth1.load(Ordering::SeqCst), 1);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert_eq!(l.sqlite3_close(db), Ok(()));

    // A panic across recursive calls: the library refuses what follows (the engine
    // was in the middle of it), and lets the closure go with itself, not leaked.
    let db2 = open(&mut l);
    let boom_drops = Arc::new(AtomicUsize::new(0));
    let bd = Dropped(boom_drops.clone());
    let boom_depth = Arc::new(AtomicUsize::new(0));
    let bd_cnt = boom_depth.clone();
    assert_eq!(
        l.sqlite3_trace_v2(
            db2,
            TraceFlags::SQLITE_TRACE_STMT,
            Some(Box::new(move |l: &mut Library, _ev: TraceEvent| {
                let _keep = &bd;
                let d = bd_cnt.fetch_add(1, Ordering::SeqCst);
                if d >= 1 {
                    panic!("boom depth 2");
                }
                let _ = l.sqlite3_exec(db2, c"SELECT 2", None);
                0
            })),
        ),
        Ok(())
    );
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| one(&mut l, db2, c"SELECT 1")));
    assert!(r.is_err());
    assert_eq!(boom_drops.load(Ordering::SeqCst), 0);
    assert_eq!(l.sqlite3_trace_v2(db2, TraceFlags(0), None).unwrap_err().code, SQLITE_INTERNAL);
    assert_eq!(l.sqlite3_libversion(), Some(SQLITE_VERSION));
    drop(l);
    assert_eq!(boom_drops.load(Ordering::SeqCst), 1);
}

/// `sqlite3_close_v2` with something still open: the closures registered on
/// the connection are dropped when the last of it is closed (ox-sqlite issue
/// 80).
#[test]
fn closures_go_with_a_connection_closed_early() {
    for last in ["statement", "blob", "backup"] {
        let mut l = Library::new();
        let other = open(&mut l);
        let held = Arc::new(());
        for round in 0..3 {
            let db = open(&mut l);
            exec(&mut l, db, c"CREATE TABLE t(a); INSERT INTO t VALUES (x'01')");
            let (h1, h2, h3, h4, h5) = (held.clone(), held.clone(), held.clone(), held.clone(), held.clone());
            let f = Box::new(move |l: &mut Library, c: Option<Handle<sqlite3_context>>, _: &[Handle<sqlite3_value>]| {
                let _ = &h1;
                l.sqlite3_result_int(c.unwrap(), 7)
            });
            l.sqlite3_create_function(db, c"f", 0, FunctionFlags::SQLITE_UTF8, Some(f), None, None).unwrap();
            let c = move |_: &mut Library, a: &[u8], b: &[u8]| (&h2, b.cmp(a) as i32).1;
            l.sqlite3_create_collation(db, c"c", TextEncoding::SQLITE_UTF8, Some(Box::new(c))).unwrap();
            l.sqlite3_commit_hook(db, Some(Box::new(move |_: &mut Library| (&h3, 0).1)));
            l.sqlite3_busy_handler(db, Some(Box::new(move |_: &mut Library, _| (&h4, 0).1))).unwrap();
            l.sqlite3_progress_handler(db, 1000, Some(Box::new(move |_: &mut Library| (&h5, 0).1)));
            // (another statement, finalized while the connection still lives)
            let (first, _) = l.sqlite3_prepare_v2(db, Some(&b"SELECT 1"[..])).unwrap();
            let close: Box<dyn Fn(&mut Library)> = match last {
                "statement" => {
                    let (s, _) = l.sqlite3_prepare_v2(db, Some(&b"SELECT f() FROM t"[..])).unwrap();
                    assert_eq!(l.sqlite3_step(s.unwrap()), Ok(Step::Row));
                    Box::new(move |l| l.sqlite3_finalize(s.unwrap()).unwrap())
                }
                "blob" => {
                    let b = l.sqlite3_blob_open(db, c"main", c"t", c"a", 1, 0).unwrap();
                    Box::new(move |l| l.sqlite3_blob_close(b).unwrap())
                }
                _ => {
                    let b = l.sqlite3_backup_init(other, c"main", db, c"main").unwrap();
                    Box::new(move |l| l.sqlite3_backup_finish(b).unwrap())
                }
            };
            l.sqlite3_close_v2(db).unwrap();
            l.sqlite3_finalize(first.unwrap()).unwrap();
            assert_eq!(Arc::strong_count(&held), 6, "{last}, round {round}: still in use");
            close(&mut l);
            assert_eq!(Arc::strong_count(&held), 1, "{last}, round {round}: dropped");
        }
        assert_eq!(one(&mut l, other, c"SELECT 1"), "1");
    }

    // the statement that ends the connection also reports its error
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(a NOT NULL)");
    let (s, _) = l.sqlite3_prepare_v2(db, Some(&b"INSERT INTO t VALUES (NULL)"[..])).unwrap();
    assert!(l.sqlite3_step(s.unwrap()).is_err());
    l.sqlite3_close_v2(db).unwrap();
    assert_eq!(l.sqlite3_finalize(s.unwrap()).unwrap_err().code, SQLITE_CONSTRAINT);
    assert!(l.sqlite3_open(c":memory:").is_ok());
}

/// A closure given to a call that fails is dropped, also where C's function
/// leaves the caller's data to the caller (ox-sqlite issue 81).
#[test]
fn a_refused_closure_is_dropped() {
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(a); INSERT INTO t VALUES ('a'), ('b')");
    let held = Arc::new(());
    let c = |h: &Arc<()>| {
        let h = h.clone();
        Some(Box::new(move |_: &mut Library, a: &[u8], b: &[u8]| (&h, b.cmp(a) as i32).1) as Box<dyn Fn(&mut Library, &[u8], &[u8]) -> i32 + Send + Sync>)
    };
    // an encoding there is not
    assert_eq!(l.sqlite3_create_collation_v2(db, c"r", TextEncoding(99), c(&held)).unwrap_err().code, SQLITE_MISUSE);
    assert_eq!(Arc::strong_count(&held), 1);
    // one in use is not replaced: it goes on, the other is dropped
    l.sqlite3_create_collation_v2(db, c"r", TextEncoding::SQLITE_UTF8, c(&held)).unwrap();
    let (s, _) = l.sqlite3_prepare_v2(db, Some(&b"SELECT a FROM t ORDER BY a COLLATE r"[..])).unwrap();
    let s = s.unwrap();
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!(l.sqlite3_create_collation_v2(db, c"r", TextEncoding::SQLITE_UTF8, c(&held)).unwrap_err().code, SQLITE_BUSY);
    assert_eq!(Arc::strong_count(&held), 2);
    assert_eq!(l.sqlite3_step(s), Ok(Step::Row));
    assert_eq!(l.sqlite3_column_text(s, 0), Some(c"a"));
    l.sqlite3_finalize(s).unwrap();
    l.sqlite3_create_collation_v2(db, c"r", TextEncoding::SQLITE_UTF8, c(&held)).unwrap();
    assert_eq!(Arc::strong_count(&held), 2);
    // a name there is no memory for
    let used = l.sqlite3_memory_used();
    l.sqlite3_hard_heap_limit64(used + (1 << 20));
    let long = "n".repeat(4 << 20);
    assert!(l.sqlite3_create_collation_v2(db, long.as_str(), TextEncoding::SQLITE_UTF8, c(&held)).is_err());
    assert_eq!(Arc::strong_count(&held), 2);
    l.sqlite3_close(db).unwrap();
    assert_eq!(Arc::strong_count(&held), 1);
}

/// A function for every encoding is registered for one after another: where
/// the memory ends between them, the call fails and the function works, as in
/// SQLite (ox-sqlite issue 124).
#[test]
fn a_function_registered_for_some_encodings() {
    type Function = Box<dyn Fn(&mut Library, Option<Handle<sqlite3_context>>, &[Handle<sqlite3_value>]) + Send + Sync>;
    let name = "n".repeat(200);
    let name16: Vec<u16> = name.encode_utf16().collect();
    let sql = std::ffi::CString::new(format!("SELECT {name}()")).unwrap();
    let any = FunctionFlags(SQLITE_ANY as _);
    for case in ["function", "function16", "over another"] {
        // (8 bytes more each time, until the call succeeds)
        let (mut some, mut done) = (0, false);
        for k in 0.. {
            let mut l = Library::new();
            let db = open(&mut l);
            let held = Arc::new(());
            let f = |n: i32| -> Option<Function> {
                let h = held.clone();
                Some(Box::new(move |l, c, _| {
                    let _ = &h;
                    l.sqlite3_result_int(c.unwrap(), n)
                }))
            };
            if case == "over another" {
                l.sqlite3_create_function(db, name.as_str(), 0, FunctionFlags::SQLITE_UTF8, f(1), None, None).unwrap();
            }
            let used = l.sqlite3_memory_used();
            l.sqlite3_hard_heap_limit64(used + 8 * k);
            let r = match case {
                "function16" => l.sqlite3_create_function16(db, Some(&name16), 0, any, f(2), None, None),
                _ => l.sqlite3_create_function(db, name.as_str(), 0, any, f(2), None, None),
            };
            l.sqlite3_hard_heap_limit64(0);
            let there = l.sqlite3_exec(db, &sql, None).is_ok();
            if there {
                let n = one(&mut l, db, &sql);
                assert!(n == "2" || (n == "1" && r.is_err()), "{case} {k}: {n}");
            }
            match r {
                Ok(()) => done = true,
                Err(e) => assert_eq!(e.code, SQLITE_NOMEM, "{case} {k}"),
            }
            assert!(there || !done, "{case} {k}");
            some += (there && !done) as i32;
            // registered again, the closures of the failed call go
            if case != "over another" {
                l.sqlite3_create_function(db, name.as_str(), 0, any, f(3), None, None).unwrap();
                assert_eq!(one(&mut l, db, &sql), "3");
                if case == "function" {
                    assert_eq!(Arc::strong_count(&held), 2, "{case} {k}");
                }
            }
            l.sqlite3_close(db).unwrap();
            assert_eq!(Arc::strong_count(&held), 1, "{case} {k}");
            if done {
                break;
            }
        }
        assert!(some > 0, "{case}: never registered in part");
    }
}

/// An error text there is no memory for: the call fails without it (ox-sqlite
/// issue 78).
#[test]
fn an_error_text_over_the_heap_limit() {
    fn refuses(_: &mut Library, _: Option<Handle<sqlite3>>, err: &mut Option<std::ffi::CString>) -> i32 {
        *err = Some(std::ffi::CString::new("a".repeat(4 << 20)).unwrap());
        SQLITE_ERROR
    }
    let mut l = Library::new();
    let db = open(&mut l);
    exec(&mut l, db, c"CREATE TABLE t(a); INSERT INTO t VALUES (1)");
    let connect = |l: &mut Library, db: Option<Handle<sqlite3>>, _: &[Option<&CStr>], _: &mut Option<Handle<sqlite3_vtab>>, err: &mut Option<std::ffi::CString>| refuses(l, db, err);
    let destroy = |_: &mut Library, _: Option<Handle<sqlite3_vtab>>| OK;
    let module = sqlite3_module { xCreate: Some(Arc::new(connect)), xConnect: Some(Arc::new(connect)), xDestroy: Some(Arc::new(destroy)), ..Default::default() };
    l.sqlite3_create_module_v2(db, c"m", module).unwrap();
    l.sqlite3_auto_extension(Some(refuses)).unwrap();
    let used = l.sqlite3_memory_used();
    l.sqlite3_hard_heap_limit64(used + (1 << 20));

    let e = l.sqlite3_open(c":memory:").unwrap_err();
    assert_eq!((e.code, e.message.as_deref()), (SQLITE_ERROR, Some("automatic extension loading failed: ")));
    let e = l.sqlite3_exec(db, c"CREATE VIRTUAL TABLE v USING m", None).unwrap_err();
    assert_eq!((e.code, e.message.as_deref()), (SQLITE_ERROR, Some("vtable constructor failed: v")));

    l.sqlite3_hard_heap_limit64(0);
    l.sqlite3_reset_auto_extension();
    assert_eq!(one(&mut l, db, c"SELECT a FROM t"), "1");
    let again = open(&mut l);
    assert_eq!(one(&mut l, again, c"SELECT 2"), "2");
}

/// A name of 100 MiB where the process has little memory: refused, as SQLite
/// refuses it, and the process goes on (ox-sqlite issue 79). The test runs
/// the next one in a process of its own, under `ulimit -v`.
#[cfg(target_os = "linux")]
#[test]
fn a_very_long_function_name() {
    let run = std::process::Command::new("sh")
        .args(["-c", "ulimit -v 600000 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "a_very_long_function_name_child", "--ignored", "--test-threads=1"])
        .env("RUST_MIN_STACK", "8388608")
        .env("MALLOC_ARENA_MAX", "1")
        .output()
        .unwrap();
    assert!(run.status.success(), "{:?}\n{}\n{}", run.status, String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
}

#[test]
#[ignore = "run by a_very_long_function_name"]
fn a_very_long_function_name_child() {
    let mut l = Library::new();
    let db = open(&mut l);
    let name = "a".repeat(100 << 20);
    let held = Arc::new(());
    let h = held.clone();
    let f = Box::new(move |l: &mut Library, c: Option<Handle<sqlite3_context>>, _: &[Handle<sqlite3_value>]| {
        let _ = &h;
        l.sqlite3_result_int(c.unwrap(), 7)
    });
    let r = l.sqlite3_create_function(db, name.as_str(), 0, FunctionFlags::SQLITE_UTF8, Some(f), None, None);
    assert_eq!(r.unwrap_err().code, SQLITE_MISUSE);
    assert_eq!(Arc::strong_count(&held), 1);
    assert_eq!(one(&mut l, db, c"SELECT 1"), "1");
}

/// Collations with long names, which SQLite takes: each works, and is dropped
/// with its connection.
#[test]
fn collations_with_long_names() {
    let mut l = Library::new();
    let db = open(&mut l);
    let held = Arc::new(());
    for n in [1000usize, 1001, 1001, 5000] {
        let h = held.clone();
        let name = "n".repeat(n);
        l.sqlite3_create_collation(db, name.as_str(), TextEncoding::SQLITE_UTF8, Some(Box::new(move |_: &mut Library, a: &[u8], b: &[u8]| (&h, b.cmp(a) as i32).1)))
            .unwrap();
        let sql = std::ffi::CString::new(format!("SELECT 'a' < 'b' COLLATE {name}")).unwrap();
        assert_eq!(one(&mut l, db, &sql), "0");
    }
    l.sqlite3_close(db).unwrap();
    assert_eq!(Arc::strong_count(&held), 1);
}
