//! What is told of a statement that waits for a lock: the library starts it
//! once for each time it asks, but its trace events and its counter of runs
//! are those of one start, as in SQLite. And who a write may have to wait for.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::trace::{TraceEvent, TraceEventCodes};
use ::ox_rusqlite::{Connection, ErrorCode, Result, StatementStatus};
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
