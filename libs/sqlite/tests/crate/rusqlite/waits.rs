//! What is told of a statement that waits for a lock: the library starts it
//! once for each time it asks, but its trace events and its counter of runs
//! are those of one start, as in SQLite. And who a write may have to wait for.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::trace::{TraceEvent, TraceEventCodes};
use ::ox_rusqlite::{Connection, Error, ErrorCode, Result, StatementStatus};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const WAIT: Duration = Duration::from_millis(200);

/// Two connections of a new file with a table `t`.
fn two(name: &str) -> Result<(std::path::PathBuf, Connection, Connection)> {
    let d = std::env::temp_dir().join(format!("ox-sqlite-waits-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let a = Connection::open(d.join("w.db"))?;
    a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
    let b = Connection::open(d.join("w.db"))?;
    b.busy_timeout(Duration::from_secs(20))?;
    Ok((d, a, b))
}

/// `f` while `a` holds the lock `begin` takes, for a time.
fn held<R>(a: &mut Connection, begin: &str, f: impl FnOnce() -> R) -> R {
    a.execute_batch(begin).unwrap();
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(WAIT);
            a.execute_batch("COMMIT").unwrap();
        });
        f()
    })
}

/// The events of `b`: the SQL of a start, and the counter of runs and
/// whether it took as long as the wait of an end.
fn events(b: &mut Connection) -> Result<Receiver<String>> {
    let (event, events) = channel();
    b.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE | TraceEventCodes::SQLITE_TRACE_ROW,
        Some(move |e: TraceEvent<'_>| {
            let _ = event.send(match e {
                TraceEvent::Stmt(s, sql) => format!("{sql} {}", s.get_status(StatementStatus::Run)),
                TraceEvent::Profile(s, time) => format!("end {} {}", s.get_status(StatementStatus::Run), time >= WAIT / 2),
                TraceEvent::Row(_) => "row".into(),
                _ => "?".into(),
            });
        }),
    )?;
    Ok(events)
}

/// `f`, a statement that waits for nobody: its last event is the end of run
/// `n`, and no wait is in its time. (A slow machine may need as long for it,
/// but then `f` took that long too, but for the steps of the clock the
/// library reads.)
fn waits_not<R>(events: &Receiver<String>, n: i32, f: impl FnOnce() -> R) -> (R, Vec<String>) {
    let start = std::time::Instant::now();
    let r = f();
    let took = start.elapsed();
    let slow = took + Duration::from_millis(20) >= WAIT / 2;
    let mut told: Vec<_> = events.try_iter().collect();
    let end = told.pop().unwrap_or_default();
    assert!(end == format!("end {n} false") || slow && end == format!("end {n} true"), "{told:?} {end}, in {took:?}");
    (r, told)
}

#[test]
fn a_statement_that_waits_is_traced_once() -> Result<()> {
    let (d, mut a, mut b) = two("trace")?;
    b.execute_batch("CREATE TABLE log(x); CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO log VALUES (new.x); END")?;
    let events = events(&mut b)?;
    held(&mut a, "BEGIN EXCLUSIVE", || -> Result<()> {
        let mut s = b.prepare("SELECT 1 FROM t")?;
        let mut rows = s.query([])?;
        rows.next()?;
        std::mem::forget(rows);
        s.finalize()
    })?;
    assert_eq!(events.try_iter().collect::<Vec<_>>(), ["SELECT 1 FROM t 0", "row", "end 1 true"]);
    let mut told = |begin: &str, sql: &str| {
        held(&mut a, begin, || b.execute_batch(sql)).unwrap();
        events.try_iter().collect::<Vec<_>>()
    };
    assert_eq!(told("BEGIN EXCLUSIVE", "SELECT count(*) FROM t"), ["SELECT count(*) FROM t 0", "row", "end 1 true"]);
    assert_eq!(told("BEGIN IMMEDIATE", "BEGIN IMMEDIATE"), ["BEGIN IMMEDIATE 0", "end 1 true"]);
    let (r, start) = waits_not(&events, 1, || b.execute_batch("COMMIT"));
    r?;
    assert_eq!(start, ["COMMIT 0"]);
    let mut told = |begin: &str, sql: &str| {
        held(&mut a, begin, || b.execute_batch(sql)).unwrap();
        events.try_iter().collect::<Vec<_>>()
    };
    assert_eq!(
        told("BEGIN IMMEDIATE", "INSERT INTO t VALUES (3)"),
        ["INSERT INTO t VALUES (3) 0", "-- TRIGGER g 1", "-- INSERT INTO log VALUES (new.x) 2", "end 2 true"]
    );
    assert_eq!(told("BEGIN EXCLUSIVE", "CREATE TABLE u(x)").iter().filter(|e| e.starts_with("CREATE")).count(), 1);
    // (what waits at its commit, for a reader)
    assert_eq!(
        {
            held(&mut a, "BEGIN; SELECT count(*) FROM t", || b.execute("INSERT INTO t VALUES (4)", []))?;
            events.try_iter().collect::<Vec<_>>()
        },
        ["INSERT INTO t VALUES (4) 0", "-- TRIGGER g 1", "-- INSERT INTO log VALUES (new.x) 2", "end 2 true"]
    );
    assert_eq!(waits_not(&events, 2, || b.execute("INSERT INTO t VALUES (5)", [])).0?, 1);
    b.execute_batch("BEGIN; INSERT INTO u VALUES (1)")?;
    events.try_iter().count();
    assert_eq!(
        {
            held(&mut a, "BEGIN; SELECT count(*) FROM t", || b.execute_batch("COMMIT"))?;
            events.try_iter().collect::<Vec<_>>()
        },
        ["COMMIT 0", "end 1 true"]
    );
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_statement_that_waits_in_vain_is_traced_once() -> Result<()> {
    let (d, a, mut b) = two("vain")?;
    b.busy_timeout(WAIT)?;
    let events = events(&mut b)?;
    {
        let mut s = b.prepare("DELETE FROM t WHERE x = ?")?;
        events.try_iter().count();
        a.execute_batch("BEGIN EXCLUSIVE")?;
        for n in 1..3 {
            let e = s.execute([1]).unwrap_err();
            assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
            assert_eq!(events.try_iter().collect::<Vec<_>>(), [format!("DELETE FROM t WHERE x = ? {}", n - 1), format!("end {n} true")]);
        }
        a.execute_batch("COMMIT")?;
        // (the time of a wait is not told again)
        let (r, start) = waits_not(&events, 3, || s.execute([1]));
        assert_eq!(r?, 1);
        assert_eq!(start, ["DELETE FROM t WHERE x = ? 2"]);
        assert_eq!(s.get_status(StatementStatus::Run), 3);
    }
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_statement_that_waits_runs_once() -> Result<()> {
    let (d, mut a, b) = two("runs")?;
    {
        let mut s = b.prepare("INSERT INTO t VALUES (?)")?;
        for n in 1..3 {
            held(&mut a, "BEGIN IMMEDIATE", || s.execute([n]))?;
            assert_eq!(s.get_status(StatementStatus::Run), n);
        }
        s.execute([4])?;
        assert_eq!(s.reset_status(StatementStatus::Run), 3);
        assert_eq!(s.get_status(StatementStatus::Run), 0);
        // (it waits at its commit, for a reader)
        held(&mut a, "BEGIN; SELECT count(*) FROM t", || s.execute([5]))?;
        assert_eq!(s.get_status(StatementStatus::Run), 1);
    }
    // a kept statement keeps its counter
    for n in 1..4 {
        let mut s = b.prepare_cached("SELECT count(*) FROM t")?;
        let count = |s: &mut ::ox_rusqlite::CachedStatement<'_>| s.query_row([], |r| r.get::<_, i64>(0));
        if n == 2 { count(&mut s)? } else { held(&mut a, "BEGIN EXCLUSIVE", || count(&mut s))? };
        assert_eq!(s.get_status(StatementStatus::Run), n);
    }
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A connection with `locking_mode=EXCLUSIVE` keeps its lock when it reads no
/// more: a write that cannot commit for it still runs once.
#[test]
fn a_write_that_waits_for_a_lock_without_a_reader_runs_once() -> Result<()> {
    let (d, a, b) = two("exclusive")?;
    b.busy_timeout(WAIT)?;
    let (called, calls) = channel();
    b.create_scalar_function("f", 0, Default::default(), move |_| Ok(called.send(()).is_ok()))?;
    a.query_row("PRAGMA locking_mode = EXCLUSIVE", [], |_| Ok(()))?;
    let count = |c: &Connection| c.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0));
    assert_eq!(count(&a)?, 2);
    let e = b.execute("INSERT INTO t VALUES (f())", []).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    assert_eq!(calls.try_iter().count(), 1);
    assert_eq!((count(&a)?, count(&b)?), (2, 2));
    // (it writes once the lock is given up)
    a.query_row("PRAGMA locking_mode = NORMAL", [], |_| Ok(()))?;
    count(&a)?;
    assert_eq!(b.execute("INSERT INTO t VALUES (f())", [])?, 1);
    assert_eq!(calls.try_iter().count(), 1);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_wait_for_the_schema_does_not_mark_it_as_changed() -> Result<()> {
    let (d, mut a, b) = two("schema")?;
    b.execute_batch("BEGIN")?;
    // (the first thing it prepares: it reads the schema and has to wait)
    let n = held(&mut a, "BEGIN EXCLUSIVE", || b.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)))?;
    assert_eq!(n, 2);
    let mut open = b.prepare("SELECT x FROM t")?;
    let mut rows = open.query([])?;
    rows.next()?;
    // a rollback ends only the queries whose schema it changes
    b.execute_batch("ROLLBACK")?;
    assert_eq!(rows.next()?.map(|r| r.get::<_, i64>(0)), Some(Ok(2)));
    assert!(rows.next()?.is_none());
    drop(rows);
    drop(open);
    // and one that does change it ends them still, after a wait too
    let r = held(&mut a, "BEGIN IMMEDIATE", || b.execute_batch("BEGIN; CREATE TABLE u(x)"));
    assert!(r.is_ok(), "{r:?}");
    let mut s = b.prepare("SELECT x FROM t")?;
    let mut rows = s.query([])?;
    rows.next()?;
    b.execute_batch("ROLLBACK")?;
    let e = rows.next().err().unwrap();
    assert!(format!("{e:?}").contains("516"), "{e:?}");
    drop(rows);
    drop(s);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A checkpoint gives its row once, however often it is tried.
#[test]
fn a_checkpoint_that_waits_gives_one_row() -> Result<()> {
    let (d, mut a, mut b) = two("checkpoint")?;
    a.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    let write = |a: &Connection| a.execute("INSERT INTO t VALUES (3)", []);
    let sql = "PRAGMA wal_checkpoint(TRUNCATE)";
    let busy = |b: &Connection| b.query_row(sql, [], |r| r.get::<_, i64>(0));
    write(&a)?;
    // (it reads the schema now, and not when it is traced)
    b.query_row("SELECT count(*) FROM t", [], |_| Ok(()))?;
    let events = events(&mut b)?;
    assert_eq!(held(&mut a, "BEGIN; SELECT count(*) FROM t", || busy(&b))?, 0);
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [&format!("{sql} 0"), "row", "end 1 true"]);
    // (in vain: the row that says so)
    write(&a)?;
    a.execute_batch("BEGIN; SELECT count(*) FROM t")?;
    for wait in [WAIT, Duration::ZERO] {
        b.busy_timeout(wait)?;
        assert_eq!(busy(&b)?, 1);
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [&format!("{sql} 0"), "row", &format!("end 1 {}", wait == WAIT)]);
    }
    a.execute_batch("COMMIT")?;
    assert_eq!(busy(&b)?, 0);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The authorizer is asked once about a statement whose preparing waits.
#[test]
fn a_statement_whose_preparing_waits_is_authorized_once() -> Result<()> {
    use ::ox_rusqlite::hooks::{AuthContext, Authorization};
    let (d, mut a, mut b) = two("authorizer")?;
    let (ask, asked) = channel();
    b.authorizer(Some(move |c: AuthContext<'_>| {
        let _ = ask.send(format!("{:?}", c.action));
        Authorization::Allow
    }))?;
    let name = held(&mut a, "BEGIN EXCLUSIVE", || b.query_row("PRAGMA table_info(t)", [], |r| r.get::<_, String>(1)))?;
    assert_eq!(name, "x");
    let asked: Vec<_> = asked.try_iter().collect();
    assert_eq!(asked.len(), 1, "{asked:?}");
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A virtual table is asked to sync once by a commit that waits.
mod a_table_synced_once {
    use super::*;
    use ::ox_rusqlite::vtab::{
        Context, CreateVTab, Filters, IndexInfo, Inserts, Module, TransactionVTab, UpdateVTab, Updates, VTab, VTabConnection, VTabCursor, VTabKind,
    };
    use ::ox_rusqlite::types::ValueRef;
    use std::borrow::Cow;
    use std::ffi::{c_int, CStr};
    use std::sync::mpsc::Sender;

    struct Log(Sender<&'static str>);
    struct Nothing;

    impl Log {
        fn tell(&mut self, what: &'static str) -> Result<()> {
            let _ = self.0.send(what);
            Ok(())
        }
    }

    impl VTab for Log {
        type Aux = Sender<&'static str>;
        type Cursor = Nothing;
        fn connect(
            _: &mut VTabConnection<'_>,
            aux: Option<&Self::Aux>,
            _: &[u8],
            _: &[u8],
            _: &[u8],
            _: &[&[u8]],
        ) -> Result<(Cow<'static, CStr>, Self)> {
            Ok((c"CREATE TABLE v(x)".into(), Log(aux.unwrap().clone())))
        }
        fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
            Ok(true)
        }
        fn open(&mut self) -> Result<Nothing> {
            Ok(Nothing)
        }
    }

    impl CreateVTab for Log {
        const KIND: VTabKind = VTabKind::Default;
    }

    impl UpdateVTab for Log {
        fn delete(&mut self, _: ValueRef<'_>) -> Result<()> {
            Ok(())
        }
        fn insert(&mut self, _: &Inserts<'_>) -> Result<i64> {
            self.tell("insert").map(|()| 1)
        }
        fn update(&mut self, _: &Updates<'_>) -> Result<()> {
            Ok(())
        }
    }

    impl TransactionVTab for Log {
        fn begin(&mut self) -> Result<()> {
            self.tell("begin")
        }
        fn sync(&mut self) -> Result<()> {
            self.tell("sync")
        }
        fn commit(&mut self) -> Result<()> {
            self.tell("commit")
        }
        fn rollback(&mut self) -> Result<()> {
            self.tell("rollback")
        }
    }

    // (it has no rows)
    impl VTabCursor for Nothing {
        fn filter(&mut self, _: c_int, _: Option<&str>, _: &Filters<'_>) -> Result<()> {
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            Ok(())
        }
        fn eof(&self) -> bool {
            true
        }
        fn column(&self, _: &mut Context<'_>, _: c_int) -> Result<()> {
            Ok(())
        }
        fn rowid(&self) -> Result<i64> {
            Ok(0)
        }
    }

    #[test]
    fn by_a_commit_that_waits() -> Result<()> {
        const MODULE: Module<Log> = Module::update_module_with_tx();
        let (d, mut a, b) = two("sync")?;
        let (tell, told) = channel();
        b.create_module(c"log", &MODULE, Some(tell))?;
        b.execute_batch("CREATE VIRTUAL TABLE v USING log; CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO v VALUES (new.x); END")?;
        let told = || told.try_iter().collect::<Vec<_>>();
        told();
        let once = ["begin", "insert", "sync", "commit"];
        let read = "BEGIN; SELECT count(*) FROM t";
        for _ in 0..2 {
            b.execute_batch("BEGIN; INSERT INTO t VALUES (3)")?;
            held(&mut a, read, || b.execute_batch("COMMIT"))?;
            assert_eq!(told(), once);
            held(&mut a, read, || b.execute("INSERT INTO t VALUES (3)", []))?;
            assert_eq!(told(), once);
            held(&mut a, read, || {
                let mut s = b.prepare("INSERT INTO t VALUES (3) RETURNING x")?;
                s.query([])?.next().map(|_| ())
            })?;
            assert_eq!(told(), once);
            // (a wait for the statement's own lock)
            held(&mut a, "BEGIN IMMEDIATE", || b.execute("INSERT INTO t VALUES (3)", []))?;
            assert_eq!(told(), once);
        }
        // a commit that fails, and is made again after another change
        b.busy_timeout(Duration::from_millis(5))?;
        b.execute_batch("BEGIN; INSERT INTO t VALUES (3)")?;
        a.execute_batch(read)?;
        for _ in 0..2 {
            assert!(b.execute_batch("COMMIT").is_err());
            b.execute_batch("INSERT INTO t VALUES (3)")?;
        }
        a.execute_batch("COMMIT")?;
        b.execute_batch("COMMIT")?;
        assert_eq!(told(), ["begin", "insert", "sync", "insert", "sync", "insert", "sync", "commit"]);
        drop((a, b));
        let _ = std::fs::remove_dir_all(&d);
        Ok(())
    }
}

/// Who holds a lock may be in no instance the connection knows of: a file is
/// also the attached one of another connection. Here every reader ends when
/// the busy handler asks it to, in the wait itself.
mod for_a_stranger {
    use super::*;
    use ::ox_rusqlite::{ffi, Error, MAIN_DB};
    use std::sync::{Arc, Mutex};

    /// A connection to another file, with `w.db` attached.
    fn stranger(d: &std::path::Path) -> Result<Connection> {
        let c = Connection::open(d.join("other.db"))?;
        c.execute_batch(&format!("ATTACH '{}' AS w", d.join("w.db").display()))?;
        Ok(c)
    }

    type Reader = Arc<Mutex<Option<Connection>>>;

    fn read(from: Result<Connection>) -> Option<Connection> {
        let c = from.unwrap();
        c.execute_batch("BEGIN; SELECT count(*) FROM t").unwrap();
        Some(c)
    }

    /// `c` waits by ending the reader; the handler's calls, and whether
    /// there was one to end. With none, or `stay`, it gives up.
    fn ends(c: &mut Connection, stay: bool) -> Result<(Reader, Receiver<i32>)> {
        let reader = Reader::default();
        let (ask, asked) = channel();
        let r = reader.clone();
        c.busy_handler(Some(move |n| {
            let _ = ask.send(n);
            !stay && r.lock().unwrap().take().is_some()
        }))?;
        Ok((reader, asked))
    }

    fn count(c: &Connection) -> Result<i64> {
        c.query_row("SELECT count(*) FROM t", [], |r| r.get(0))
    }

    /// (ox-sqlite issue 129)
    #[test]
    fn a_write_runs_once() -> Result<()> {
        for stay in [false, true] {
            for alone in [true, false] {
                let (d, a, mut b) = two(&format!("stranger-{stay}-{alone}"))?;
                let idle = (!alone).then_some(a);
                b.execute_batch("CREATE TABLE log(x)")?;
                let (reader, asked) = ends(&mut b, stay)?;
                let (call, calls) = channel();
                let (r, path) = (reader.clone(), d.clone());
                // the reader begins while the write runs
                b.create_scalar_function("f", 0, Default::default(), move |_| {
                    r.lock().unwrap().get_or_insert_with(|| read(stranger(&path)).unwrap());
                    Ok(call.send(()).is_ok())
                })?;
                for before in [true, false] {
                    if before {
                        *reader.lock().unwrap() = read(stranger(&d));
                    }
                    let r = b.execute("INSERT INTO t VALUES (f())", []);
                    assert_eq!(calls.try_iter().count(), 1, "{stay} {alone} {before}");
                    assert_eq!(asked.try_iter().collect::<Vec<_>>(), [0]);
                    assert_eq!(reader.lock().unwrap().take().is_some(), stay);
                    match r {
                        Ok(n) => assert!(!stay && n == 1),
                        Err(e) => assert!(stay && e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy), "{e:?}"),
                    }
                }
                assert_eq!(count(&b)?, if stay { 2 } else { 4 });
                assert!(b.is_autocommit());
                drop((idle, b));
                let _ = std::fs::remove_dir_all(&d);
            }
        }
        Ok(())
    }

    /// While it waits for one of this process, or by the program's handler,
    /// the other connections to its file can be used.
    #[test]
    fn a_wait_leaves_the_others_free() -> Result<()> {
        for handler in [true, false] {
            let (d, a, mut b) = two(&format!("free-{handler}"))?;
            let reader = Mutex::new(read(stranger(&d)));
            let (call, calls) = channel();
            b.create_scalar_function("f", 0, Default::default(), move |_| Ok(call.send(()).is_ok()))?;
            // (the reader uses the writer's file before it ends)
            let use_a = move || {
                let r = a.query_row("SELECT 1", [], |r| r.get::<_, i64>(0));
                reader.lock().unwrap().take();
                r
            };
            let r = if handler {
                b.busy_handler(Some(move |n| n == 0 && use_a().is_ok()))?;
                b.execute("INSERT INTO t VALUES (f())", [])
            } else {
                b.busy_timeout(Duration::from_secs(60))?;
                let other = std::thread::spawn(move || {
                    calls.recv().unwrap();
                    let r = use_a();
                    (r, calls)
                });
                let r = b.execute("INSERT INTO t VALUES (f())", []);
                let (one, calls) = other.join().unwrap();
                assert_eq!((one?, calls.try_iter().count()), (1, 0));
                r
            };
            assert_eq!(r?, 1);
            drop(b);
            let _ = std::fs::remove_dir_all(&d);
        }
        Ok(())
    }

    /// What ends a write of a blob, with who reads the file meanwhile: a
    /// stranger, or a connection to the same file (ox-sqlite issue 132).
    #[test]
    fn a_blob_is_written() -> Result<()> {
        for known in [false, true] {
            for (how, stay) in ["close", "drop", "no row", "no blob", "row"].into_iter().flat_map(|h| [(h, false), (h, true)]) {
                let (d, a, mut b) = two(&format!("blob-{known}-{stay}-{}", how.replace(' ', "-")))?;
                drop(a);
                b.execute_batch("INSERT INTO t VALUES (zeroblob(4)), (zeroblob(4))")?;
                let (reader, asked) = ends(&mut b, stay)?;
                let what = format!("{known} {how} {stay}");
                {
                    let mut blob = b.blob_open(MAIN_DB, "t", "x", 3, false)?;
                    blob.write_at(b"data", 0)?;
                    *reader.lock().unwrap() = read(if known { Connection::open(d.join("w.db")) } else { stranger(&d) });
                    let busy = |r: &Result<()>| r.as_ref().is_err_and(|e| e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy));
                    match how {
                        "close" => {
                            let r = blob.close();
                            assert!(if stay { busy(&r) } else { r.is_ok() }, "{what} {r:?}");
                        }
                        "drop" => drop(blob),
                        "row" => {
                            // (it goes on: the end is at the close)
                            blob.reopen(4)?;
                            assert_eq!(asked.try_iter().count(), 0, "{what}");
                            blob.write_at(b"more", 0)?;
                            let r = blob.close();
                            assert!(if stay { busy(&r) } else { r.is_ok() }, "{what} {r:?}");
                        }
                        _ => {
                            let r = blob.reopen(if how == "no row" { 99 } else { 1 });
                            let none = matches!(&r, Err(Error::SqliteFailure(e, Some(_))) if e.extended_code == ffi::SQLITE_ERROR);
                            // (SQLite does not tell that it could not commit then)
                            assert!(if stay && how == "no row" { busy(&r) } else { none }, "{what} {r:?}");
                        }
                    }
                }
                assert_eq!(asked.try_iter().count(), 1, "{what}");
                assert!(b.is_autocommit());
                drop(reader.lock().unwrap().take());
                let x = |k| b.query_row("SELECT x FROM t WHERE rowid = ?", [k], |r| r.get::<_, Vec<u8>>(0));
                assert_eq!(x(3)?, if stay { b"\0\0\0\0" } else { b"data" }, "{what}");
                assert_eq!(x(4)?, if how == "row" && !stay { b"more" } else { b"\0\0\0\0" }, "{what}");
                // nothing is left open
                assert_eq!(b.execute("INSERT INTO t VALUES (1)", [])?, 1);
                drop(b);
                let _ = std::fs::remove_dir_all(&d);
            }
        }
        Ok(())
    }

    /// (ox-sqlite issue 137)
    #[test]
    fn a_cache_flush_waits() -> Result<()> {
        for known in [false, true] {
            let (d, a, mut b) = two(&format!("flush-{known}"))?;
            drop(a);
            let (reader, asked) = ends(&mut b, false)?;
            *reader.lock().unwrap() = read(if known { Connection::open(d.join("w.db")) } else { stranger(&d) });
            b.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (3)")?;
            b.cache_flush()?;
            assert_eq!(asked.try_iter().collect::<Vec<_>>(), [0]);
            b.execute_batch("COMMIT")?;
            assert_eq!(count(&b)?, 3);
            drop(b);
            let _ = std::fs::remove_dir_all(&d);
        }
        Ok(())
    }
}

#[test]
fn a_writer_with_the_file_attached_has_its_turn() -> Result<()> {
    // Its connection is in another library instance than the file's readers.
    // While it waits for one that reads, no other begins (ox-sqlite issue 133),
    // or there may be one at any time.
    use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
    static WRITER: AtomicI32 = AtomicI32::new(0);
    static READER: AtomicI32 = AtomicI32::new(0);
    fn waits(count: &AtomicI32) -> bool {
        count.fetch_add(1, SeqCst);
        std::thread::sleep(Duration::from_millis(1));
        true
    }
    let (d, a, mut b) = two("turn")?;
    let mut w = Connection::open(d.join("other.db"))?;
    w.execute("ATTACH ?1 AS x", [d.join("w.db").to_str().unwrap()])?;
    w.busy_handler(Some(|_| waits(&WRITER)))?;
    b.execute("ATTACH ?1 AS y", [d.join("third.db").to_str().unwrap()])?;
    b.execute_batch("CREATE TABLE y.u(x)")?;
    let count = |c: &Connection, table: &str| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0));
    std::thread::scope(|s| -> Result<()> {
        let mut reads = a.prepare("SELECT x FROM t")?;
        let mut rows = reads.query([])?;
        rows.next()?;
        let writes = s.spawn(move || w.execute("INSERT INTO x.t VALUES (3)", []));
        // (the first time it asked for the lock without a transaction)
        while WRITER.load(SeqCst) < 3 {
            std::thread::yield_now();
        }
        // one that does not wait any longer reads, and one that reads other
        // files does not wait; nor do the ones that read already
        b.busy_timeout(Duration::from_millis(20))?;
        assert_eq!(count(&b, "t")?, 2);
        b.busy_handler(Some(|_| waits(&READER)))?;
        assert_eq!((count(&b, "u")?, count(&a, "t")?, READER.load(SeqCst)), (0, 2, 0));
        let (read, has_read) = channel();
        s.spawn(move || read.send(count(&b, "t")));
        let first = loop {
            match has_read.recv_timeout(Duration::from_millis(1)) {
                Ok(n) => break Some(n),
                Err(_) if READER.load(SeqCst) > 0 => break None,
                Err(_) => {}
            }
        };
        assert_eq!(first, None);
        drop(rows);
        assert_eq!(writes.join().unwrap()?, 1);
        assert_eq!(has_read.recv().unwrap()?, 3);
        Ok(())
    })?;
    drop(a);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// What an old schema has no name for may be in the new one: a prepare waits
/// to see it, and fails only if it is not, or when the time is over.
#[test]
fn a_name_the_old_schema_has_not_is_waited_for() -> Result<()> {
    let (d, mut a, b) = two("old-schema")?;
    let text = |e: ::ox_rusqlite::Error| e.to_string();
    for (ddl, sql) in [
        ("CREATE TABLE u(a)", "SELECT * FROM u"),
        ("ALTER TABLE t ADD COLUMN c", "SELECT c FROM t"),
        ("CREATE INDEX i ON t(x)", "SELECT x FROM t INDEXED BY i"),
        ("CREATE VIEW v AS SELECT 7", "SELECT * FROM v"),
    ] {
        b.query_row("SELECT count(*) FROM t", [], |_| Ok(()))?;
        a.execute_batch(ddl)?;
        a.execute_batch("BEGIN EXCLUSIVE")?;
        b.busy_timeout(Duration::from_millis(20))?;
        let e = b.prepare(sql).map(|_| ()).unwrap_err();
        assert!(text(e).starts_with("no such"), "{sql}");
        a.execute_batch("COMMIT")?;
        b.busy_timeout(Duration::from_secs(20))?;
        held(&mut a, "BEGIN EXCLUSIVE", || b.prepare(sql).map(|_| ()))?;
    }
    let e = held(&mut a, "BEGIN EXCLUSIVE", || b.prepare("SELECT * FROM nowhere").map(|_| ())).unwrap_err();
    let e = text(e);
    assert!(e.starts_with("no such table: nowhere"), "{e}");
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A statement that has nothing to do in the new schema waits for nobody,
/// though in the old one it was a write.
#[test]
fn a_write_of_the_old_schema_only_does_not_wait() -> Result<()> {
    let (d, a, b) = two("nothing-to-do")?;
    b.busy_timeout(Duration::from_millis(20))?;
    for (make, gone) in [
        ("CREATE TABLE u(a)", "DROP TABLE IF EXISTS u"),
        ("CREATE INDEX i ON t(x)", "DROP INDEX IF EXISTS i"),
        ("CREATE VIEW v AS SELECT 1", "DROP VIEW IF EXISTS v"),
        ("CREATE INDEX i ON t(x)", "REINDEX"),
    ] {
        a.execute_batch(make)?;
        b.query_row("SELECT count(*) FROM t", [], |_| Ok(()))?;
        a.execute_batch(if gone == "REINDEX" { "DROP INDEX i" } else { gone })?;
        let mut reads = a.prepare("SELECT x FROM t")?;
        let mut rows = reads.query([])?;
        rows.next()?;
        assert!(b.execute_batch(gone).is_ok(), "{gone}");
        // (one that has something to do does)
        assert_eq!(b.execute("INSERT INTO t VALUES (3)", []).unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{gone}");
        drop(rows);
        assert_eq!(b.execute("INSERT INTO t VALUES (3)", [])?, 1, "{gone}");
    }
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A connection that reads the file and is closed by a function or a hook of
/// a write is gone when that commits: nobody is waited for (ox-sqlite issue
/// 171).
#[test]
fn a_reader_dropped_during_the_write_is_not_waited_for() -> Result<()> {
    use ::ox_rusqlite::functions::FunctionFlags;
    use std::sync::{Arc, Mutex};
    for how in ["f", "hook", "returning", "handler"] {
        let (d, mut a, b) = two(&format!("dropped-{how}"))?;
        a.busy_timeout(Duration::ZERO)?;
        b.execute_batch("BEGIN")?;
        assert_eq!(b.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 2);
        // (it keeps a statement, to be finalized too)
        b.prepare_cached("SELECT x FROM t")?.query_row([], |_| Ok(()))?;
        let reader = Arc::new(Mutex::new(Some(b)));
        let of = reader.clone();
        let mut sql = "INSERT INTO t VALUES (f())";
        match how {
            "hook" => {
                a.update_hook(Some(move |_, _: &str, _: &str, _| drop(of.lock().unwrap().take())))?;
                sql = "INSERT INTO t VALUES (7)";
            }
            _ => a.create_scalar_function("f", 0, FunctionFlags::default(), move |_| {
                drop(of.lock().unwrap().take());
                Ok(7)
            })?,
        }
        match how {
            "returning" => assert_eq!(a.query_row("INSERT INTO t VALUES (f()) RETURNING x", [], |r| r.get::<_, i64>(0))?, 7),
            "handler" => {
                a.busy_handler(Some(|_| panic!("it waits")))?;
                a.execute_batch(sql)?;
            }
            _ => assert_eq!(a.execute(sql, [])?, 1, "{how}"),
        }
        assert!(reader.lock().unwrap().is_none());
        assert!(a.is_autocommit());
        assert_eq!(a.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 3, "{how}");
        drop(a);
        let _ = std::fs::remove_dir_all(&d);
    }
    Ok(())
}

/// A write that finds nobody else at the file does not ask the same ones again
/// (ox-sqlite issue 189), but knows who reads by then, whatever began that: it
/// runs once and waits at its end, with the others free to end theirs.
#[test]
fn a_reader_that_was_idle_at_the_last_write_is_waited_for() -> Result<()> {
    use ::ox_rusqlite::functions::FunctionFlags;
    use std::sync::{Arc, atomic::{AtomicU32, Ordering::SeqCst}};
    let (d, mut a, b) = two("idle")?;
    let runs = Arc::new(AtomicU32::new(0));
    let n = runs.clone();
    b.create_scalar_function("f", 0, FunctionFlags::default(), move |_| Ok(n.fetch_add(1, SeqCst)))?;
    a.execute_batch("ATTACH ':memory:' AS m; CREATE TABLE m.t(x)")?;
    let mut writes = 0;
    let mut write = |b: &Connection| {
        b.execute("INSERT INTO t VALUES (f())", [])?;
        writes += 1;
        assert_eq!(runs.load(SeqCst), writes);
        Ok::<_, Error>(())
    };
    for begin in ["BEGIN; SELECT * FROM t", "BEGIN; INSERT INTO m.t SELECT x FROM t"] {
        // (twice: the first may still ask)
        write(&b)?;
        write(&b)?;
        held(&mut a, begin, || write(&b))?;
    }
    write(&b)?;
    // a statement at a row, begun again
    let rows = |a: &Connection| a.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0));
    b.busy_timeout(Duration::ZERO)?;
    let busy = |r: Result<()>| assert_eq!(r.unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    let mut st = a.prepare("SELECT x FROM t")?;
    let mut at = st.query([])?;
    assert!(at.next()?.is_some());
    let refused = |b: &Connection| b.execute("INSERT INTO t VALUES (0)", []).map(|_| ());
    busy(refused(&b));
    drop(at);
    write(&b)?;
    let before = rows(&a)?;
    write(&b)?;
    let mut at = st.query([])?;
    assert!(at.next()?.is_some());
    busy(refused(&b));
    drop(at);
    drop(st);
    write(&b)?;
    assert_eq!(rows(&a)?, before + 2);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// So is one that reads by its raw handle, in a call of another connection's
/// (ox-sqlite issue 189).
#[test]
fn a_reader_by_a_raw_handle_is_waited_for() -> Result<()> {
    use ::ox_rusqlite::functions::FunctionFlags;
    use std::sync::{Arc, atomic::{AtomicU32, Ordering::SeqCst}};
    let (d, a, b) = two("raw")?;
    let runs = Arc::new(AtomicU32::new(0));
    let n = runs.clone();
    b.create_scalar_function("f", 0, FunctionFlags::default(), move |_| Ok(n.fetch_add(1, SeqCst)))?;
    let raw = a.capi().1;
    for _ in 0..2 {
        b.execute("INSERT INTO t VALUES (f())", [])?;
    }
    let stmt = {
        let (mut l, _) = b.capi();
        let stmt = l.sqlite3_prepare_v2(raw, Some(b"SELECT x FROM t")).unwrap().0.unwrap();
        l.sqlite3_step(stmt).unwrap();
        stmt
    };
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(WAIT);
            a.capi().0.sqlite3_finalize(stmt).unwrap();
        });
        b.execute("INSERT INTO t VALUES (f())", [])
    })?;
    assert_eq!(runs.load(SeqCst), 3);
    drop(b);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
