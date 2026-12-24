//! What an interrupt stops, and what it does not.
#![forbid(unsafe_code)]

use ::ox_rusqlite::functions::FunctionFlags;
use ::ox_rusqlite::{Connection, ErrorCode, Result, Statement};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Too long to end before an interrupt is seen.
const LONG: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000) SELECT count(*) FROM n";

fn long(db: &Connection) -> Result<i64> {
    db.query_row(LONG, [], |r| r.get(0))
}

fn interrupted<T: std::fmt::Debug>(r: Result<T>) -> bool {
    r.unwrap_err().sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
}

fn many(db: &Connection) -> Vec<Statement<'_>> {
    (0..300).map(|i| db.prepare(&format!("SELECT a + {i} FROM t")).unwrap()).collect()
}

fn table() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES (1), (2)").unwrap();
    db
}

#[test]
fn interrupt_while_nothing_runs() -> Result<()> {
    let db = table();
    let handle = db.get_interrupt_handle();
    let _kept = many(&db);
    for _ in 0..3 {
        handle.interrupt();
        assert!(db.is_interrupted());
        assert_eq!(long(&db)?, 1000);
        assert!(!db.is_interrupted());
        handle.interrupt();
        assert_eq!(db.execute("INSERT INTO t SELECT a FROM t LIMIT 2", [])?, 2);
        handle.interrupt();
        db.execute_batch(LONG)?;
    }
    Ok(())
}

#[test]
fn interrupt_while_one_of_many_is_at_a_row() -> Result<()> {
    let db = table();
    let handle = db.get_interrupt_handle();
    let mut kept = many(&db);
    for i in [0, 150, 299] {
        let mut rows = kept[i].query([])?;
        assert!(rows.next()?.is_some());
        handle.interrupt();
        // (every statement is stopped until none runs)
        assert!(interrupted(long(&db)));
        assert!(interrupted(long(&db)));
        drop(rows);
        assert_eq!(long(&db)?, 1000);
    }
    Ok(())
}

#[test]
fn interrupt_from_another_thread() -> Result<()> {
    let db = table();
    let handle = db.get_interrupt_handle();
    let _kept = many(&db);
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    let t = std::thread::spawn(move || {
        while !d.load(Ordering::SeqCst) {
            handle.interrupt();
            std::thread::yield_now();
        }
    });
    let r = db.query_row("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n", [], |r| r.get::<_, i64>(0));
    done.store(true, Ordering::SeqCst);
    t.join().unwrap();
    assert!(interrupted(r));
    assert_eq!(long(&db)?, 1000);
    Ok(())
}

#[test]
fn interrupt_beside_a_progress_handler() -> Result<()> {
    let mut db = table();
    let calls = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let handle = db.get_interrupt_handle();
    let (c, s) = (calls.clone(), stop.clone());
    // the handler raises the handle's interrupt itself, or says to stop
    db.progress_handler(100, Some(move || {
        if c.fetch_add(1, Ordering::SeqCst) == 3 {
            handle.interrupt();
        }
        s.load(Ordering::SeqCst)
    }))?;
    let _kept = many(&db);
    assert!(interrupted(long(&db)));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(long(&db)?, 1000);
    stop.store(true, Ordering::SeqCst);
    assert!(interrupted(long(&db)));
    stop.store(false, Ordering::SeqCst);
    assert_eq!(long(&db)?, 1000);
    Ok(())
}

/// A database file with `t`, for a test that needs two connections.
fn on_file(name: &str, f: impl FnOnce(&std::path::Path) -> Result<()>) -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-interrupt-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.db");
    Connection::open(&path)?.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES (1), (2)")?;
    let r = f(&path);
    std::fs::remove_dir_all(&dir).unwrap();
    r
}

type Other = Arc<Mutex<Option<Connection>>>;

/// Waits by a handler whose first call interrupts and whose third drops
/// `other` (if `free`); it gives up at its sixth.
fn wait_by(db: &mut Connection, other: &Other, free: bool) -> Result<()> {
    let (handle, other) = (db.get_interrupt_handle(), other.clone());
    HANDLER.with(|h| *h.borrow_mut() = Some(Box::new(move |n| {
        if n == 0 {
            handle.interrupt();
        }
        if n == 2 && free {
            drop(other.lock().unwrap().take());
        }
        n < 5
    })));
    db.busy_handler(Some(|n| HANDLER.with(|h| h.borrow_mut().as_mut().unwrap()(n))))
}

thread_local! {
    // (rusqlite's `busy_handler` takes a plain function)
    static HANDLER: std::cell::RefCell<Option<Box<dyn FnMut(i32) -> bool>>> = const { std::cell::RefCell::new(None) };
}

fn count(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap()
}

#[test]
fn interrupt_between_two_rows() -> Result<()> {
    let db = table();
    let handle = db.get_interrupt_handle();
    let mut st = db.prepare("SELECT a FROM t")?;
    let mut rows = st.query([])?;
    assert!(rows.next()?.is_some());
    handle.interrupt();
    assert!(db.is_interrupted());
    assert!(interrupted(rows.next().map(|r| r.is_some())));
    assert!(rows.next()?.is_none());
    // a write that is at a row: undone
    db.execute_batch("BEGIN")?;
    let mut st = db.prepare("INSERT INTO t SELECT a FROM t RETURNING a")?;
    let mut rows = st.query([])?;
    assert!(rows.next()?.is_some());
    handle.interrupt();
    assert!(interrupted(rows.next().map(|r| r.is_some())));
    drop(rows);
    assert!(db.is_autocommit());
    assert_eq!(count(&db), 2);
    Ok(())
}

#[test]
fn interrupt_before_the_first_row() -> Result<()> {
    let db = table();
    let handle = db.get_interrupt_handle();
    let mut st = db.prepare(LONG)?;
    let mut rows = st.query([])?;
    handle.interrupt();
    assert!(rows.next()?.is_some());
    Ok(())
}

#[test]
fn interrupt_with_several_at_a_row() -> Result<()> {
    let db = table();
    let handle = db.get_interrupt_handle();
    let mut st: Vec<_> = (0..3).map(|_| db.prepare("SELECT a FROM t").unwrap()).collect();
    let mut rows: Vec<_> = st.iter_mut().map(|s| s.query([]).unwrap()).collect();
    for r in &mut rows {
        assert!(r.next()?.is_some());
    }
    handle.interrupt();
    assert!(interrupted(db.prepare("SELECT 1").map(|_| ())));
    for r in &mut rows {
        assert!(interrupted(r.next().map(|r| r.is_some())));
    }
    assert_eq!(count(&db), 2);
    Ok(())
}

#[test]
fn interrupt_in_a_function() -> Result<()> {
    let calls = Arc::new(AtomicUsize::new(0));
    let add = |db: &Connection| {
        let (c, handle) = (calls.clone(), db.get_interrupt_handle());
        db.create_scalar_function("f", 1, FunctionFlags::SQLITE_UTF8, move |x| {
            if c.fetch_add(1, Ordering::SeqCst) == 1 {
                handle.interrupt();
            }
            x.get::<i64>(0)
        })
    };
    let write = "INSERT INTO t SELECT f(x.a) FROM t x, t y";
    let db = table();
    add(&db)?;
    assert!(interrupted(db.execute(write, [])));
    assert_eq!(calls.swap(0, Ordering::SeqCst), 2);
    assert_eq!(count(&db), 2);
    // beside a reader, whose end the write's commit would wait for, and with
    // another statement at a row: undone, and no transaction stays open
    on_file("function", |path| {
        let db = Connection::open(path)?;
        add(&db)?;
        let other = Connection::open(path)?;
        other.execute_batch("BEGIN; SELECT count(*) FROM t")?;
        let mut st = db.prepare("SELECT a FROM t")?;
        let mut rows = st.query([])?;
        assert!(rows.next()?.is_some());
        assert!(interrupted(db.execute(write, [])));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(db.is_autocommit());
        assert!(interrupted(rows.next().map(|r| r.is_some())));
        drop(rows);
        assert_eq!(count(&db), 2);
        // raised as a write ends that cannot be committed: undone too
        let mut rows = st.query([])?;
        assert!(rows.next()?.is_some());
        calls.store(1, Ordering::SeqCst);
        db.busy_timeout(std::time::Duration::ZERO)?;
        let r = db.execute("INSERT INTO t VALUES (f(3))", []);
        assert!(r.is_err());
        assert!(db.is_autocommit());
        drop(rows);
        assert_eq!(count(&db), 2);
        Ok(())
    })
}

#[test]
fn interrupt_in_a_wait_for_a_lock() -> Result<()> {
    on_file("wait", |path| {
        let other = Other::default();
        let lock = |sql| {
            let o = Connection::open(path).unwrap();
            o.execute_batch(sql).unwrap();
            *other.lock().unwrap() = Some(o);
        };
        let mut db = Connection::open(path)?;
        // (the schema is read, so the wait is the statement's own)
        assert_eq!(count(&db), 2);
        for sql in ["INSERT INTO t VALUES (3)", "UPDATE t SET a = 0"] {
            // the wait goes on; the statement is stopped once it has the lock
            wait_by(&mut db, &other, true)?;
            lock("BEGIN EXCLUSIVE");
            assert!(interrupted(db.execute(sql, [])));
            assert!(other.lock().unwrap().is_none());
            assert_eq!(db.query_row("SELECT sum(a) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
            // ... or gets none
            wait_by(&mut db, &other, false)?;
            lock("BEGIN EXCLUSIVE");
            assert_eq!(db.execute(sql, []).unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
            *other.lock().unwrap() = None;
        }
        assert_eq!(long(&db)?, 1000);
        // a write that waits to commit is not stopped
        wait_by(&mut db, &other, true)?;
        lock("BEGIN; SELECT count(*) FROM t");
        assert_eq!(db.execute("INSERT INTO t VALUES (3)", [])?, 1);
        assert!(db.is_autocommit());
        assert_eq!(count(&db), 3);
        Ok(())
    })
}

#[test]
fn interrupt_in_a_wait_of_what_is_done_or_not_begun() -> Result<()> {
    // SQLite looks for an interrupt while a statement works: not at a COMMIT's
    // end, and not before a statement that has just got its lock
    on_file("done", |path| {
        let mut db = Connection::open(path)?;
        let other = Other::default();
        let lock = |sql| {
            let o = Connection::open(path).unwrap();
            o.execute_batch(sql).unwrap();
            *other.lock().unwrap() = Some(o);
        };
        assert_eq!(count(&db), 2);
        db.execute_batch("BEGIN; INSERT INTO t VALUES (3)")?;
        wait_by(&mut db, &other, true)?;
        lock("BEGIN; SELECT count(*) FROM t");
        db.execute_batch("COMMIT")?;
        assert!(other.lock().unwrap().is_none() && db.is_autocommit());
        assert_eq!(count(&db), 3);

        db.execute_batch("SAVEPOINT s; INSERT INTO t VALUES (4)")?;
        wait_by(&mut db, &other, true)?;
        lock("BEGIN; SELECT count(*) FROM t");
        db.execute_batch("RELEASE s")?;
        assert!(other.lock().unwrap().is_none() && db.is_autocommit());
        assert_eq!(count(&db), 4);

        for begin in ["BEGIN IMMEDIATE", "BEGIN EXCLUSIVE"] {
            wait_by(&mut db, &other, true)?;
            lock("BEGIN IMMEDIATE");
            db.execute_batch(begin)?;
            assert!(other.lock().unwrap().is_none() && !db.is_autocommit());
            db.execute_batch("ROLLBACK")?;
        }
        wait_by(&mut db, &other, true)?;
        lock("BEGIN EXCLUSIVE");
        assert_eq!(db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?, 0);
        // (a query that works is stopped after its wait too)
        wait_by(&mut db, &other, true)?;
        lock("BEGIN EXCLUSIVE");
        assert!(interrupted(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))));
        assert!(other.lock().unwrap().is_none());
        assert_eq!(count(&db), 4);
        Ok(())
    })
}

#[test]
fn interrupt_from_code_of_a_write_beside_a_reader() -> Result<()> {
    use ::ox_rusqlite::hooks::Action;
    on_file("beside", |path| {
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(20))?;
        let handle = db.get_interrupt_handle();
        db.create_scalar_function("stop", 0, FunctionFlags::SQLITE_UTF8, move |_| {
            handle.interrupt();
            Ok(5)
        })?;
        let read = || {
            let r = Connection::open(path).unwrap();
            r.execute_batch("BEGIN; SELECT count(*) FROM t").unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                drop(r);
            })
        };
        // (the function is the last thing the write does: it is not stopped,
        // nor is its commit, which waits)
        let r = read();
        assert_eq!(db.execute("INSERT INTO t VALUES (stop())", [])?, 1);
        r.join().unwrap();
        assert_eq!(count(&db), 3);
        // (here it is not the last)
        let r = read();
        assert!(interrupted(db.execute("UPDATE t SET a = stop()", [])));
        r.join().unwrap();
        assert_eq!(db.query_row("SELECT sum(a) FROM t", [], |r| r.get::<_, i64>(0))?, 8);

        let handle = db.get_interrupt_handle();
        db.update_hook(Some(move |_: Action, _: &str, _: &str, _: i64| handle.interrupt()))?;
        let r = read();
        assert!(interrupted(db.execute("UPDATE t SET a = 0", [])));
        r.join().unwrap();
        db.update_hook(None::<fn(Action, &str, &str, i64)>)?;
        assert_eq!(db.query_row("SELECT sum(a) FROM t", [], |r| r.get::<_, i64>(0))?, 8);
        assert!(db.is_autocommit());
        Ok(())
    })
}

#[test]
fn interrupt_before_a_checkpoint() -> Result<()> {
    use ::ox_rusqlite::wal::CheckpointMode;
    on_file("checkpoint", |path| {
        let db = Connection::open(path)?;
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        db.execute("INSERT INTO t VALUES (3)", [])?;
        db.get_interrupt_handle().interrupt();
        assert!(interrupted(db.wal_checkpoint_v2(None::<&str>, CheckpointMode::PASSIVE)));
        assert_eq!(db.wal_checkpoint_v2(None::<&str>, CheckpointMode::PASSIVE)?, (1, 1));
        Ok(())
    })
}

#[test]
fn interrupt_from_a_hook() -> Result<()> {
    use ::ox_rusqlite::hooks::{Action, AuthContext, Authorization};
    use ::ox_rusqlite::trace::{TraceEvent, TraceEventCodes};
    let mut db = table();
    let handle = db.get_interrupt_handle();
    db.update_hook(Some(move |_: Action, _: &str, _: &str, id: i64| {
        if id == 4 {
            handle.interrupt();
        }
    }))?;
    assert!(interrupted(db.execute("INSERT INTO t SELECT a FROM t", [])));
    assert_eq!(count(&db), 2);
    db.update_hook(None::<fn(Action, &str, &str, i64)>)?;

    let handle = db.get_interrupt_handle();
    db.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(move |_: TraceEvent<'_>| handle.interrupt()))?;
    assert!(interrupted(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))));
    db.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, None::<fn(TraceEvent<'_>)>)?;
    assert_eq!(count(&db), 2);

    #[cfg(feature = "preupdate_hook")]
    {
        use ::ox_rusqlite::hooks::PreUpdateCase;
        let handle = db.get_interrupt_handle();
        db.preupdate_hook(Some(move |_: Action, _: &str, _: &str, _: &PreUpdateCase| handle.interrupt()))?;
        assert!(interrupted(db.execute("INSERT INTO t SELECT a FROM t", [])));
        db.preupdate_hook(None::<fn(Action, &str, &str, &PreUpdateCase)>)?;
        assert_eq!(count(&db), 2);
    }

    let handle = db.get_interrupt_handle();
    db.authorizer(Some(move |_: AuthContext<'_>| {
        handle.interrupt();
        Authorization::Allow
    }))?;
    assert!(interrupted(db.execute_batch("CREATE TABLE u(a, b, c)")));
    db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    assert_eq!(count(&db), 2);
    Ok(())
}

#[test]
fn interrupt_before_a_blob_is_closed() -> Result<()> {
    on_file("blob", |path| {
        let mut db = Connection::open(path)?;
        db.execute_batch("UPDATE t SET a = zeroblob(2)")?;
        let other = Other::default();
        wait_by(&mut db, &other, true)?;
        let handle = db.get_interrupt_handle();
        let mut st = db.prepare("SELECT 1 FROM t")?;
        let mut rows = st.query([])?;
        assert!(rows.next()?.is_some());
        let mut blob = db.blob_open(::ox_rusqlite::MAIN_DB, "t", "a", 1, false)?;
        blob.write_at(&[1], 0)?;
        // (a reader the commit waits for; the wait raises it again)
        let reader = Connection::open(path)?;
        reader.execute_batch("BEGIN; SELECT count(*) FROM t")?;
        *other.lock().unwrap() = Some(reader);
        handle.interrupt();
        blob.close()?;
        assert!(db.is_autocommit());
        assert!(interrupted(rows.next().map(|r| r.is_some())));
        drop(rows);
        assert_eq!(db.query_row("SELECT hex(a) FROM t", [], |r| r.get::<_, String>(0))?, "0100");
        Ok(())
    })
}

#[test]
fn an_interrupt_handle_leaves_the_progress_handler_its_period() -> Result<()> {
    for period in [1, 7, 100, 1000, 1500] {
        let calls = [false, true].map(|with| {
            let mut db = table();
            let _handle = with.then(|| db.get_interrupt_handle());
            let calls = Arc::new(AtomicUsize::new(0));
            let c = calls.clone();
            db.progress_handler(period, Some(move || {
                c.fetch_add(1, Ordering::SeqCst);
                false
            })).unwrap();
            long(&db).unwrap();
            calls.load(Ordering::SeqCst)
        });
        assert_eq!(calls[0], calls[1], "{period}");
    }
    Ok(())
}

/// A write whose cache is full while another connection reads is refused the
/// lock to make room, and works on: an interrupt stops it then too, and a
/// query of its transaction (ox-sqlite issue 123).
#[test]
fn interrupt_after_the_cache_was_full_beside_a_reader() -> Result<()> {
    // (5000 rows fill the cache; the rest takes long and changes nothing)
    let fill = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000000)
        INSERT INTO t SELECT CASE i WHEN 5000 THEN f() ELSE zeroblob(40) END FROM n WHERE i <= 5000";
    let query = "WITH RECURSIVE n(i) AS (SELECT f() UNION ALL SELECT i + 1 FROM n WHERE i < 1000000)
        SELECT (SELECT count(*) FROM t) + count(*) FROM n";
    for (name, own, sql) in [("full", false, fill), ("full-begin", true, fill), ("full-query", true, query)] {
        on_file(name, |path| {
            let mut db = Connection::open(path)?;
            db.execute_batch("PRAGMA cache_size = 10")?;
            db.busy_timeout(std::time::Duration::ZERO)?;
            // (not while the function runs, after which it is looked for)
            let (at, reached) = std::sync::mpsc::channel();
            let full = Arc::new(AtomicBool::new(false));
            let set = full.clone();
            db.create_scalar_function("f", 0, FunctionFlags::SQLITE_UTF8, move |_| {
                set.store(true, Ordering::SeqCst);
                Ok(1)
            })?;
            db.progress_handler(
                1000,
                Some(move || {
                    if full.swap(false, Ordering::SeqCst) {
                        at.send(()).unwrap();
                    }
                    false
                }),
            )?;
            let reader = Connection::open(path)?;
            reader.execute_batch("BEGIN; SELECT count(*) FROM t")?;
            if own {
                db.execute_batch("BEGIN; INSERT INTO t VALUES (3)")?;
            }
            if sql == query {
                db.execute_batch("CREATE TABLE u(a); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
                    INSERT INTO u SELECT zeroblob(40) FROM n")?;
            }
            let handle = db.get_interrupt_handle();
            let stop = std::thread::spawn(move || {
                reached.recv().unwrap();
                handle.interrupt();
            });
            let r = if sql == query { db.query_row(sql, [], |_| Ok(0)) } else { db.execute(sql, []) };
            assert!(interrupted(r), "{name}");
            stop.join().unwrap();
            // (a write takes its transaction with it)
            assert_eq!(db.is_autocommit(), sql == fill, "{name}");
            if sql == query {
                db.execute_batch("ROLLBACK")?;
            }
            reader.execute_batch("COMMIT")?;
            assert_eq!(count(&reader), 2, "{name}");
            Ok(())
        })?;
    }
    Ok(())
}
