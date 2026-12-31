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

type Two = fn(&str) -> Result<(std::path::PathBuf, Connection, Connection)>;

/// `two`, of a memory database that they share, and so an instance of the
/// library: a wait is made with that free then.
fn two_sharing(name: &str) -> Result<(std::path::PathBuf, Connection, Connection)> {
    let (d, ..) = two(name)?;
    let open = || Connection::open(format!("file:/ox-sqlite-waits-{name}-{}?vfs=memdb", std::process::id()));
    let (a, b) = (open()?, open()?);
    a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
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
    a_statement_that_waits_in_vain_is_traced_once_by(two)?;
    a_statement_that_waits_in_vain_is_traced_once_by(two_sharing)
}

fn a_statement_that_waits_in_vain_is_traced_once_by(two: Two) -> Result<()> {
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
    a_statement_that_waits_runs_once_by(two)?;
    a_statement_that_waits_runs_once_by(two_sharing)
}

fn a_statement_that_waits_runs_once_by(two: Two) -> Result<()> {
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
    a_statement_whose_preparing_waits_is_authorized_once_by(two)?;
    a_statement_whose_preparing_waits_is_authorized_once_by(two_sharing)
}

fn a_statement_whose_preparing_waits_is_authorized_once_by(two: Two) -> Result<()> {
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
        type Cursor<'a> = Nothing;
        fn connect(
            _: &mut VTabConnection<'_>,
            aux: Option<&Self::Aux>,
            _: &str,
            _: &str,
            _: &str,
            _: &[&str],
        ) -> Result<(Cow<'static, CStr>, Self)> {
            Ok((c"CREATE TABLE v(x)".into(), Log(aux.unwrap().clone())))
        }
        fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
            Ok(true)
        }
        fn open(&self) -> Result<Nothing> {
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
        fn filter(&mut self, _: c_int, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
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
                            let none = matches!(&r, Err(Error::SqliteFailure(e, Some(_))) if e.extended_code.get() == ffi::SQLITE_ERROR);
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

    /// Whether the end of a blob may have to wait is asked once, and again when
    /// the connection has written something else, which ends with it.
    #[test]
    fn a_blob_ends_another_write() -> Result<()> {
        for stay in [false, true] {
            let (d, a, mut b) = two(&format!("blob-other-{stay}"))?;
            drop(a);
            b.execute_batch("CREATE TEMP TABLE v(x); INSERT INTO v VALUES (zeroblob(4)), (zeroblob(4))")?;
            let (reader, asked) = ends(&mut b, stay)?;
            let mut blob = b.blob_open("temp", "v", "x", 1, false)?;
            blob.write_at(b"data", 0)?;
            blob.reopen(2)?;
            assert_eq!(b.execute("INSERT INTO t VALUES (3)", [])?, 1);
            blob.reopen(1)?;
            *reader.lock().unwrap() = read(stranger(&d));
            let r = blob.close();
            assert_eq!(r.is_ok(), !stay, "{r:?}");
            assert_eq!(asked.try_iter().count(), 1);
            drop(reader.lock().unwrap().take());
            assert_eq!(count(&b)?, if stay { 2 } else { 3 });
            assert_eq!(b.execute("INSERT INTO t VALUES (4)", [])?, 1);
            drop(b);
            let _ = std::fs::remove_dir_all(&d);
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

/// Also where the connections of a file share a library (`memory_limit.rs`), so
/// that the readers have one lock.
#[cfg(target_os = "linux")]
#[test]
fn a_writer_has_its_turn_where_memory_is_limited() {
    let out = std::process::Command::new("sh")
        .args(["-c", "ulimit -v 7000000 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "a_writer_with_the_file_attached_has_its_turn", "--test-threads=1"])
        .env("OX_WAITS_SHARED", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}

#[test]
fn a_writer_with_the_file_attached_has_its_turn() -> Result<()> {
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
        // one that does not wait any longer is refused, as in SQLite (or reads by
        // the lock of the library it shares), and one
        // that reads other files does not wait; nor do the ones that read already
        b.busy_timeout(Duration::from_millis(20))?;
        match count(&b, "t") {
            Ok(n) => assert!(n == 2 && std::env::var_os("OX_WAITS_SHARED").is_some()),
            Err(e) => assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy)),
        }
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

/// In WAL mode a writer and those who read, with a while between their queries, in
/// which there are commits: nobody is refused, and each query sees one state. (How
/// seldom the writer waits for them hangs on the machine. What it hangs on besides,
/// crt's tests see: a call begins with the log's index as it is.)
#[test]
fn a_writer_beside_readers_that_pause() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let (d, w, c) = two("pause")?;
    w.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    c.execute_batch("PRAGMA synchronous = OFF")?;
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let r = Connection::open(d.join("w.db")).unwrap();
                let mut q = r.prepare("SELECT max(x) - min(x) FROM t").unwrap();
                while !stop.load(SeqCst) {
                    assert_eq!(q.query_row([], |r| r.get::<_, i64>(0)).unwrap(), 1);
                    let start = std::time::Instant::now();
                    while start.elapsed() < Duration::from_micros(5) {
                        std::hint::spin_loop();
                    }
                }
            });
        }
        let r = (0..2000).try_for_each(|_| c.execute("UPDATE t SET x = x + 1", []).map(|_| ()));
        stop.store(true, SeqCst);
        r
    })?;
    assert_eq!(w.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 4003);
    drop((w, c));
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
    a_reader_dropped_during_the_write_is_not_waited_for_by(two)?;
    a_reader_dropped_during_the_write_is_not_waited_for_by(two_sharing)
}

fn a_reader_dropped_during_the_write_is_not_waited_for_by(two: Two) -> Result<()> {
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
    a_reader_that_was_idle_at_the_last_write_is_waited_for_by(two)?;
    a_reader_that_was_idle_at_the_last_write_is_waited_for_by(two_sharing)
}

fn a_reader_that_was_idle_at_the_last_write_is_waited_for_by(two: Two) -> Result<()> {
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

/// So is one that reads by its raw handle, in a call of another connection that
/// shares its instance (ox-sqlite issue 189).
#[test]
fn a_reader_by_a_raw_handle_is_waited_for() -> Result<()> {
    use ::ox_rusqlite::functions::FunctionFlags;
    use std::sync::{Arc, atomic::{AtomicU32, Ordering::SeqCst}};
    let (d, a, b) = two_sharing("raw")?;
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

/// A statement that asks for a lock when it has begun to work.
mod midway {
    use super::*;
    use std::sync::Mutex;

    /// Says of row 2 and the next ones what `b.db` must be read for.
    const PAGES: &str = "(SELECT page_count > 0 FROM pragma_page_count(CASE WHEN t.rowid > 1 THEN 'b' ELSE 'main' END))";

    /// A connection to `w.db`, with `b.db` attached, that tells what it calls:
    /// `f` (the number of its call), its handler, its update hook. The handler
    /// lets `holder`, which has `b.db` for itself, end, or says yes a few times
    /// if there is none.
    fn telling(d: &std::path::Path, holder: Option<Connection>) -> Result<(Connection, Receiver<String>)> {
        let mut c = Connection::open(d.join("w.db"))?;
        c.execute("ATTACH ? AS b", [d.join("b.db").to_str().unwrap()])?;
        c.query_row("SELECT count(*) FROM b.t", [], |_| Ok(()))?;
        let (tell, told) = channel();
        let (f, waits, calls) = (tell.clone(), tell.clone(), Mutex::new(0));
        c.create_scalar_function("f", 0, Default::default(), move |_| {
            let _ = f.send("f".to_owned());
            let mut n = calls.lock().unwrap();
            *n += 1;
            Ok(*n)
        })?;
        if let Some(h) = &holder {
            h.execute_batch("BEGIN EXCLUSIVE")?;
        }
        let mut holder = holder;
        let few = if holder.is_some() { 0 } else { 3 };
        c.busy_handler(Some(move |n| {
            let _ = waits.send(format!("wait {n}"));
            n < few || holder.take().is_some_and(|h| h.execute_batch("ROLLBACK").is_ok())
        }))?;
        c.update_hook(Some(move |_, _: &str, _: &str, row| drop(tell.send(format!("row {row}")))))?;
        Ok((c, told))
    }

    fn files(name: &str) -> Result<std::path::PathBuf> {
        let (d, a, b) = two(name)?;
        a.execute_batch("INSERT INTO t VALUES (3)")?;
        drop((a, b));
        std::fs::copy(d.join("w.db"), d.join("b.db")).unwrap();
        Ok(d)
    }

    /// The rows of `sql`, up to an error (or some: there may be no end if they
    /// are given again).
    fn all(c: &Connection, sql: &str) -> (Vec<String>, Option<ErrorCode>) {
        let mut all = Vec::new();
        let mut each = || -> Result<()> {
            let mut s = c.prepare(sql)?;
            let mut rows = s.query([])?;
            while let Some(r) = rows.next()?.filter(|_| all.len() < 9) {
                all.push(format!("{:?}", r.get::<_, ::ox_rusqlite::types::Value>(0)?));
            }
            Ok(())
        };
        let e = each().err().map(|e| e.sqlite_error_code().expect("a code"));
        (all.into_iter().map(|v| v.replace("Integer(", "").replace("Text(\"", "").replace("\")", "").replace(')', "")).collect(), e)
    }

    /// (ox-sqlite issue 164)
    #[test]
    fn it_goes_on() -> Result<()> {
        for (i, (sql, gives, calls, stored)) in [
            (format!("SELECT rowid, {PAGES} FROM t"), "1 2 3", "wait 0", "1 2 3"),
            (format!("SELECT f(), {PAGES} FROM t"), "1 2 3", "f f wait 0 f", "1 2 3"),
            (format!("INSERT INTO t SELECT f() || '-' || {PAGES} FROM t"), "", "f f wait 0 f row 4 row 5 row 6", "1 2 3 1-1 2-1 3-1"),
            (format!("INSERT INTO u SELECT x + {PAGES} FROM t"), "", "row 1 wait 0 row 2 row 3", "1 2 3"),
            (format!("UPDATE t SET x = f() || '-' || {PAGES}"), "", "f row 1 f wait 0 row 2 f row 3", "1-1 2-1 3-1"),
            (format!("CREATE TABLE n AS SELECT f() AS v, {PAGES} FROM t"), "", "f f wait 0 f", "1 2 3"),
        ]
        .into_iter()
        .enumerate()
        {
            for begun in [false, true] {
                let d = files(&format!("midway-{i}-{begun}"))?;
                Connection::open(d.join("w.db"))?.execute_batch("CREATE TABLE u(x)")?;
                let (c, told) = telling(&d, Some(Connection::open(d.join("b.db"))?))?;
                if begun {
                    c.execute_batch("BEGIN; INSERT INTO u VALUES (9); DELETE FROM u")?;
                    told.try_iter().count();
                }
                let (rows, e) = all(&c, &sql);
                assert_eq!((rows.join(" ").as_str(), e), (gives, None), "{sql} {begun}");
                assert_eq!(told.try_iter().collect::<Vec<_>>().join(" "), calls, "{sql} {begun}");
                assert_eq!(c.is_autocommit(), !begun);
                assert_eq!(all(&c, "SELECT x FROM t").0.join(" "), stored, "{sql} {begun}");
                assert_eq!(all(&c, "SELECT x FROM u").0.join(" "), if sql.contains(" u ") { "2 3 4" } else { "" }, "{sql} {begun}");
                drop(c);
                let _ = std::fs::remove_dir_all(&d);
            }
        }
        Ok(())
    }

    /// The lock is one of a connection to the same file, which could not end
    /// while this one waits in its call: refused, not begun again.
    #[test]
    fn it_is_refused_for_one_of_its_own_file() -> Result<()> {
        for (i, (sql, gives, calls)) in [
            (format!("SELECT rowid, {PAGES} FROM t"), "1", ""),
            (format!("SELECT f(), {PAGES} FROM t"), "1", "f f"),
            (format!("INSERT INTO t SELECT f() || '-' || {PAGES} FROM t"), "", "f f"),
            (format!("UPDATE t SET x = f() || '-' || {PAGES}"), "", "f row 1 f"),
        ]
        .into_iter()
        .enumerate()
        {
            for begun in [false, true] {
                let d = files(&format!("own-{i}-{begun}"))?;
                let (c, told) = telling(&d, None)?;
                let holder = Connection::open(d.join("w.db"))?;
                holder.execute("ATTACH ? AS b", [d.join("b.db").to_str().unwrap()])?;
                holder.execute_batch("BEGIN; INSERT INTO b.t VALUES (4)")?;
                // (which keeps readers out)
                holder.busy_timeout(Duration::ZERO)?;
                let reader = Connection::open(d.join("b.db"))?;
                reader.execute_batch("BEGIN; SELECT * FROM t")?;
                assert!(holder.execute_batch("COMMIT").is_err());
                if begun {
                    c.execute_batch("BEGIN")?;
                }
                let (rows, e) = all(&c, &sql);
                assert_eq!((rows.join(" ").as_str(), e), (gives, Some(ErrorCode::DatabaseBusy)), "{sql} {begun}");
                // (whether it asks its handler or not)
                assert_eq!(told.try_iter().filter(|c| !c.starts_with("wait")).collect::<Vec<_>>().join(" "), calls, "{sql} {begun}");
                assert_eq!(c.is_autocommit(), !begun);
                assert_eq!(all(&c, "SELECT x FROM t").0.join(" "), "1 2 3", "{sql} {begun}");
                drop((c, holder, reader));
                let _ = std::fs::remove_dir_all(&d);
            }
        }
        Ok(())
    }
}

/// A call that needs the file for itself, and has a lock on it only while it is
/// made, waits for a reader: no other gets in before it (ox-sqlite issue 166).
mod for_itself {
    use super::*;
    use ::ox_rusqlite::backup::{Backup, StepResult};
    use ::ox_rusqlite::{ffi, Error, MAIN_DB};

    fn count(c: &Connection) -> Result<i64> {
        c.query_row("SELECT count(*) FROM t", [], |r| r.get(0))
    }

    fn open(d: &std::path::Path, attached: bool) -> Result<Connection> {
        if !attached {
            return Connection::open(d.join("w.db"));
        }
        let c = Connection::open(d.join("other.db"))?;
        c.execute("ATTACH ? AS w", [d.join("w.db").to_str().unwrap()])?;
        Ok(c)
    }

    const CALLS: [&str; 6] = ["BEGIN EXCLUSIVE; COMMIT", "VACUUM", "PRAGMA journal_mode=WAL", "backup", "restore", "INSERT INTO t VALUES (3)"];

    fn make(call: &str, d: &std::path::Path, w: &mut Connection) -> Result<()> {
        match call {
            "backup" => {
                let from = Connection::open(d.join("from.db"))?;
                let r = Backup::new(&from, w)?.step(-1)?;
                if r == StepResult::Done { Ok(()) } else { Err(Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_BUSY), None)) }
            }
            "restore" => w.restore(MAIN_DB, d.join("from.db"), None::<fn(_)>),
            _ => w.execute_batch(call),
        }
    }

    fn busy<T: std::fmt::Debug>(r: Result<T>) -> bool {
        let e = r.unwrap_err();
        assert!(e.to_string().contains("locked"), "{e}");
        e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
    }

    #[test]
    fn it_has_its_turn() -> Result<()> {
        for call in CALLS {
            for attached in [false, true] {
                let (d, reader, mut w) = two(&format!("itself-{attached}-{}", call.replace([' ', ';', '='], "")))?;
                Connection::open(d.join("from.db"))?.execute_batch("CREATE TABLE t(x)")?;
                drop(reader);
                let [reader, other] = [(); 2].map(|()| open(&d, attached).unwrap());
                other.busy_timeout(Duration::ZERO)?;
                count(&other)?;
                reader.execute_batch("BEGIN; SELECT * FROM t")?;
                // (it reads already: it goes on)
                let mut reads = Some(reader);
                w.busy_handler(Some(move |n| {
                    if n == 0 {
                        // (one whose file it is not to its library is let in when it does not wait: ox-sqlite issue 133)
                        assert!(call.starts_with("INSERT") && attached || busy(count(&other)), "{call} {attached}");
                        assert!(busy(other.execute_batch("BEGIN IMMEDIATE")));
                        assert!(busy(other.execute("INSERT INTO t VALUES (4)", [])));
                        assert!(other.is_autocommit());
                        assert_eq!(count(reads.as_ref().unwrap()).unwrap(), 2);
                    }
                    reads.take().is_some()
                }))?;
                make(call, &d, &mut w)?;
                let other = open(&d, attached)?;
                assert_eq!(count(&other)?, match call { "backup" | "restore" => 0, "INSERT INTO t VALUES (3)" => 3, _ => 2 });
                other.execute("INSERT INTO t VALUES (4)", [])?;
                drop((w, other));
                let _ = std::fs::remove_dir_all(&d);
            }
        }
        Ok(())
    }

    /// Readers that overlap: there is one at any time.
    #[test]
    fn beside_readers() -> Result<()> {
        use std::sync::{Condvar, Mutex};
        for call in &CALLS[..5] {
            let (d, a, mut w) = two(&format!("beside-{}", call.replace([' ', ';', '='], "")))?;
            Connection::open(d.join("from.db"))?.execute_batch("CREATE TABLE t(x)")?;
            drop(a);
            // (the reads begun and ended; each ends when another has begun, or
            // the call is over)
            let (reads, changed) = (Mutex::new((0, false)), Condvar::new());
            std::thread::scope(|s| -> Result<()> {
                for i in 0..2 {
                    let (d, reads, changed) = (&d, &reads, &changed);
                    s.spawn(move || {
                        let c = Connection::open(d.join("w.db")).unwrap();
                        let mut s = c.prepare("SELECT x FROM t UNION ALL SELECT 1").unwrap();
                        while !reads.lock().unwrap().1 {
                            let mut rows = s.query([]).unwrap();
                            rows.next().unwrap();
                            let mut g = reads.lock().unwrap();
                            g.0 += 1;
                            changed.notify_all();
                            let n = g.0;
                            // (it cannot begin while the call waits: this one must end then)
                            drop(changed.wait_timeout_while(g, Duration::from_millis(50), |g| g.0 == n && !g.1).unwrap());
                        }
                        i
                    });
                }
                let g = reads.lock().unwrap();
                drop(changed.wait_while(g, |g| g.0 < 4).unwrap());
                let r = make(call, &d, &mut w);
                reads.lock().unwrap().1 = true;
                changed.notify_all();
                r
            })?;
            drop(w);
            let _ = std::fs::remove_dir_all(&d);
        }
        Ok(())
    }
}

/// After a refusal the next steps are refused at once, until the timeout or the
/// handler is set anew (ox-sqlite issue 165).
#[test]
fn a_new_timeout_is_waited_for() -> Result<()> {
    use ::ox_rusqlite::backup::{Backup, StepResult};
    let (d, a, mut b) = two("anew")?;
    let mut other = Connection::open(d.join("other.db"))?;
    let step = |from: &Connection, to: &mut Connection| -> Result<Duration> {
        let start = std::time::Instant::now();
        assert_eq!(Backup::new(from, to)?.step(-1)?, StepResult::Busy);
        Ok(start.elapsed())
    };
    for (into, begin) in [(true, "BEGIN; SELECT * FROM t"), (false, "BEGIN EXCLUSIVE")] {
        a.execute_batch(begin)?;
        let mut refused = |b: &mut Connection| if into { step(&other, b) } else { step(b, &mut other) };
        let (ask, asked) = channel();
        let handler = |b: &mut Connection| {
            let ask = ask.clone();
            b.busy_handler(Some(move |n| ask.send(n).is_ok() && n < 2))
        };
        handler(&mut b)?;
        refused(&mut b)?;
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [0, 1, 2]);
        refused(&mut b)?;
        assert_eq!(asked.try_iter().count(), 0);
        handler(&mut b)?;
        refused(&mut b)?;
        assert_eq!(asked.try_iter().collect::<Vec<_>>(), [0, 1, 2]);
        b.busy_timeout(WAIT)?;
        assert!(refused(&mut b)? >= WAIT);
        a.execute_batch("COMMIT")?;
    }
    drop((a, b, other));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// (ox-sqlite issue 168)
#[test]
fn a_handler_that_has_said_no_is_not_asked_again() -> Result<()> {
    let (d, a, mut w) = two("no")?;
    let mut b = Connection::open(d.join("other.db"))?;
    b.execute("ATTACH ? AS x", [d.join("w.db").to_str().unwrap()])?;
    b.query_row("SELECT count(*) FROM x.t", [], |_| Ok(()))?;
    let (ask, asked) = channel();
    b.busy_handler(Some(move |n| ask.send(n).is_ok() && n < 2))?;
    a.execute_batch("BEGIN; SELECT * FROM t")?;
    // (the writer waits with the lock that lets no reader in)
    let mut reader = Some(a);
    w.busy_handler(Some(move |n| {
        if n == 0 {
            let e = b.query_row("SELECT count(*) FROM x.t", [], |_| Ok(())).unwrap_err();
            assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
        }
        reader.take().is_some()
    }))?;
    assert_eq!(w.execute("INSERT INTO t VALUES (3)", [])?, 1);
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), [0, 1, 2]);
    drop(w);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A table of a shared cache that is being written: a call that is no prepare
/// or step does not wait for it (ox-sqlite issue 169).
#[cfg(feature = "unlock_notify")]
#[test]
fn a_blob_is_not_waited_for() -> Result<()> {
    use ::ox_rusqlite::{ffi, Error, OpenFlags, MAIN_DB};
    let flags = OpenFlags::default() | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_SHARED_CACHE;
    let open = || Connection::open_with_flags("file:unlock-waits?mode=memory&cache=shared", flags);
    let w = open()?;
    w.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES ('a')")?;
    let (fresh, reads) = (open()?, open()?);
    reads.query_row("SELECT x FROM t", [], |_| Ok(()))?;
    w.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES ('b')")?;
    let locked = |c: Connection, call: fn(Connection) -> Result<()>| {
        let (done, ended) = channel();
        std::thread::spawn(move || done.send(call(c)));
        let r = ended.recv_timeout(Duration::from_secs(20)).expect("it does not wait");
        assert!(matches!(&r, Err(Error::SqliteFailure(e, _)) if e.extended_code.get() == ffi::SQLITE_LOCKED_SHAREDCACHE), "{r:?}");
    };
    locked(reads, |c| c.blob_open(MAIN_DB, "t", "x", 1, true).map(|_| ()));
    w.execute_batch("CREATE TABLE u(x)")?;
    locked(fresh, |c| c.table_exists(Some("main"), "t").map(|_| ()));
    Ok(())
}

/// A trigger's `RAISE(ABORT)`, beside one with `RAISE(FAIL)`, leaves nothing to
/// be committed, and so to wait for (ox-sqlite issue 187).
#[test]
fn what_is_aborted_does_not_wait() -> Result<()> {
    let (d, a, mut b) = two("abort")?;
    let (ask, asked) = channel();
    b.busy_handler(Some(move |n| ask.send(n).is_ok() && n < 2))?;
    b.execute_batch(
        "CREATE TABLE log(x);
         CREATE TRIGGER low BEFORE INSERT ON t WHEN new.x < 0 BEGIN INSERT INTO log VALUES (new.x); SELECT RAISE(ABORT, 'low'); END;
         CREATE TRIGGER high BEFORE INSERT ON t WHEN new.x > 9 BEGIN INSERT INTO log VALUES (new.x); SELECT RAISE(FAIL, 'high'); END;
         CREATE TABLE u(x);
         CREATE TRIGGER made BEFORE INSERT ON u BEGIN INSERT INTO log VALUES (new.x); SELECT RAISE(FAIL, 'no ' || new.x); END",
    )?;
    let left = |b: &Connection| b.query_row("SELECT (SELECT count(*) FROM t), (SELECT count(*) FROM log)", [], |r| Ok((r.get(0)?, r.get(1)?)));
    a.execute_batch("BEGIN; SELECT * FROM t")?;
    let r = b.execute("INSERT INTO t VALUES (-1)", []).unwrap_err();
    assert_eq!((r.to_string().as_str(), r.sqlite_error_code()), ("low", Some(ErrorCode::ConstraintViolation)));
    assert_eq!((asked.try_iter().count(), left(&b)?), (0, (2, 0)));
    // (this one leaves what it has written)
    for (to, says) in [("t", "high"), ("u", "no 10")] {
        let r = b.execute(&format!("INSERT INTO {to} VALUES (10)"), []).unwrap_err();
        assert_eq!((r.to_string().as_str(), r.sqlite_error_code()), (says, Some(ErrorCode::DatabaseBusy)));
        assert_eq!((asked.try_iter().collect::<Vec<_>>(), left(&b)?), (vec![0, 1, 2], (2, 0)));
    }
    a.execute_batch("COMMIT; BEGIN; SELECT * FROM t; COMMIT")?;
    let r = b.execute("INSERT INTO t VALUES (10)", []).unwrap_err();
    assert_eq!((r.to_string().as_str(), left(&b)?), ("high", (2, 1)));
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A busy timeout is the time spent waiting, not that since the first wait: a
/// statement that waited a moment at its start, and works longer than the timeout,
/// still waits for a reader at its commit.
#[test]
fn a_long_write_that_has_waited_waits_at_its_commit() -> Result<()> {
    let p = std::env::temp_dir().join(format!("ox-waits-long-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let (a, b) = (Connection::open(&p)?, Connection::open(&p)?);
    // (a busy machine may stop the reader for a moment)
    a.busy_timeout(Duration::from_millis(2000))?;
    a.execute_batch("CREATE TABLE t(x)")?;
    let (work, begin) = std::sync::mpsc::channel::<()>();
    let (reads, read) = std::sync::mpsc::channel::<()>();
    a.create_scalar_function("work", 0, ::ox_rusqlite::functions::FunctionFlags::SQLITE_UTF8, move |_| {
        std::thread::sleep(Duration::from_millis(2200));
        work.send(()).unwrap();
        read.recv().unwrap();
        Ok(1)
    })?;
    b.execute_batch("BEGIN IMMEDIATE")?;
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            b.execute_batch("COMMIT").unwrap();
            begin.recv().unwrap();
            b.execute_batch("BEGIN; SELECT * FROM t").unwrap();
            reads.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            b.execute_batch("COMMIT").unwrap();
        });
        assert_eq!(a.execute("INSERT INTO t SELECT work()", []), Ok(1));
    });
    drop(a);
    let _ = std::fs::remove_file(p);
    Ok(())
}
