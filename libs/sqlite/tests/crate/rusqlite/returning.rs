//! A write with RETURNING between its rows: it is not committed before it
//! ends, and is what SQLite says of it.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::trace::{TraceEvent, TraceEventCodes};
use ::ox_rusqlite::{Connection, ErrorCode, Result};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INSERT: &str = "INSERT INTO t(x) VALUES('p'),('q') RETURNING id";

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ox-sqlite-returning-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn open(&self) -> Result<Connection> {
        let c = Connection::open(self.0.join("r.db"))?;
        c.busy_timeout(Duration::ZERO)?;
        Ok(c)
    }

    fn filled(&self) -> Result<Connection> {
        let c = self.open()?;
        c.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, x); INSERT INTO t VALUES(1,'a'),(2,'b'),(3,'c')")?;
        Ok(c)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn count(c: &Connection) -> Result<i64> {
    c.query_row("SELECT count(*) FROM t", [], |r| r.get(0))
}

#[test]
fn it_is_not_committed_between_its_rows() -> Result<()> {
    for journal in ["delete", "wal"] {
        let d = Dir::new(journal);
        let a = d.filled()?;
        a.pragma_update_and_check(None, "journal_mode", journal, |_| Ok(()))?;
        let b = d.open()?;
        let mut s = b.prepare(INSERT)?;
        let mut rows = s.query([])?;
        for id in [4, 5] {
            assert_eq!(rows.next()?.unwrap().get::<_, i64>(0)?, id);
            assert!(b.is_busy() && b.is_autocommit());
            assert_eq!((b.changes(), b.total_changes(), count(&a)?, count(&b)?), (0, 0, 3, 5));
            assert_eq!(a.execute("INSERT INTO t(x) VALUES('n')", []).unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
        }
        assert!(rows.next()?.is_none());
        assert!(!b.is_busy());
        assert_eq!((b.changes(), b.total_changes(), count(&a)?), (2, 2, 5));
    }
    Ok(())
}

#[test]
fn an_interrupt_between_its_rows_undoes_it() -> Result<()> {
    let d = Dir::new("interrupt");
    let c = d.filled()?;
    let mut s = c.prepare(INSERT)?;
    let mut rows = s.query([])?;
    rows.next()?;
    c.get_interrupt_handle().interrupt();
    assert_eq!(rows.next().unwrap_err().sqlite_error_code(), Some(ErrorCode::OperationInterrupted));
    drop(rows);
    assert_eq!((c.is_autocommit(), count(&c)?, c.changes(), c.total_changes()), (true, 3, 0, 3));
    Ok(())
}

/// The write ends (`end`: after its last row; else it is dropped at its
/// first one) while another connection reads, which it waits for.
fn ends_beside_a_reader(end: bool, reader_ends: bool) -> Result<()> {
    let d = Dir::new(&format!("reader-{end}-{reader_ends}"));
    let mut b = d.filled()?;
    let told = Arc::new(Mutex::new(Vec::new()));
    let t = told.clone();
    b.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(move |e: TraceEvent<'_>| {
            t.lock().unwrap().push(match e {
                TraceEvent::Stmt(_, sql) => sql.to_owned(),
                TraceEvent::Profile(_, _) => "end".to_owned(),
                _ => "other".to_owned(),
            });
        }),
    )?;
    let c = d.open()?;
    b.busy_timeout(Duration::from_millis(if reader_ends { 20_000 } else { 100 }))?;
    let mut s = b.prepare(INSERT)?;
    let mut rows = s.query([])?;
    rows.next()?;
    c.execute_batch("BEGIN; SELECT * FROM t")?;
    assert_eq!(count(&c)?, 3);
    let reader = std::thread::spawn(move || {
        if reader_ends {
            std::thread::sleep(Duration::from_millis(150));
            c.execute_batch("COMMIT").unwrap();
        }
        c
    });
    let start = Instant::now();
    if end {
        rows.next()?;
        let r = rows.next().map(|r| r.is_some());
        if reader_ends {
            assert!(!r?);
        } else {
            assert_eq!(r.unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
        }
    }
    drop(rows);
    let c = reader.join().unwrap();
    assert!(start.elapsed() >= Duration::from_millis(95));
    let (all, n) = if reader_ends { (5, 2) } else { (3, 0) };
    assert_eq!((count(&c)?, b.is_autocommit(), b.is_busy(), b.changes(), b.total_changes()), (all, true, false, n, 3 + n));
    assert_eq!(*told.lock().unwrap(), [INSERT, "end"]);
    c.execute_batch(if reader_ends { "" } else { "COMMIT" })?;
    // (the statement and the connection can be used on)
    assert_eq!(s.query_row([], |r| r.get::<_, i64>(0))?, all + 1);
    assert_eq!(count(&c)?, all + 2);
    Ok(())
}

#[test]
fn its_last_step_waits_for_a_reader() -> Result<()> {
    ends_beside_a_reader(true, true)
}

#[test]
fn its_last_step_fails_beside_a_reader_that_stays() -> Result<()> {
    ends_beside_a_reader(true, false)
}

#[test]
fn dropped_at_a_row_it_waits_for_a_reader() -> Result<()> {
    ends_beside_a_reader(false, true)
}

#[test]
fn dropped_at_a_row_it_is_undone_beside_a_reader_that_stays() -> Result<()> {
    ends_beside_a_reader(false, false)
}

/// So does one whose statement is finalized at a row, or dropped there by
/// `execute_batch`, which steps it once (ox-sqlite issue 116: it was undone,
/// and `execute_batch` said nothing).
#[test]
fn finalized_at_a_row_it_waits_for_a_reader() -> Result<()> {
    let d = Dir::new("finalized");
    let b = d.filled()?;
    b.busy_timeout(Duration::from_secs(20))?;
    let beside_a_reader = |run: &dyn Fn() -> Result<()>| -> Result<()> {
        let c = d.open()?;
        c.execute_batch("BEGIN; SELECT * FROM t")?;
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            c.execute_batch("COMMIT")
        });
        run()?;
        assert!(b.is_autocommit() && !b.is_busy());
        reader.join().unwrap()
    };
    beside_a_reader(&|| b.execute_batch("INSERT INTO t(x) VALUES('n') RETURNING id"))?;
    assert_eq!(count(&d.open()?)?, 4);
    beside_a_reader(&|| b.execute_batch("INSERT INTO t(x) VALUES('n') RETURNING id; INSERT INTO t(x) VALUES('m')"))?;
    assert_eq!(count(&d.open()?)?, 6);
    beside_a_reader(&|| b.execute_batch("UPDATE t SET x='z' RETURNING id"))?;
    assert_eq!(d.open()?.query_row("SELECT count(*) FROM t WHERE x='z'", [], |r| r.get::<_, i64>(0))?, 6);
    let finalize = || {
        let mut s = b.prepare(INSERT)?;
        let mut rows = s.query([])?;
        rows.next()?;
        std::mem::forget(rows);
        s.finalize()
    };
    beside_a_reader(&finalize)?;
    assert_eq!(count(&d.open()?)?, 8);
    // a reader that stays: the error, and the write is undone
    b.busy_timeout(Duration::from_millis(20))?;
    let c = d.open()?;
    c.execute_batch("BEGIN; SELECT * FROM t")?;
    assert_eq!(finalize().unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    c.execute_batch("COMMIT")?;
    assert_eq!((count(&c)?, b.is_autocommit()), (8, true));
    Ok(())
}

/// Threads that write so while others read: no row is lost.
#[test]
fn batches_beside_readers_lose_nothing() -> Result<()> {
    let d = Dir::new("batches");
    d.filled()?;
    std::thread::scope(|s| {
        for i in 0..6 {
            let c = d.open().unwrap();
            c.busy_timeout(Duration::from_secs(60)).unwrap();
            s.spawn(move || {
                for _ in 0..25 {
                    if i % 2 == 0 {
                        c.execute_batch("INSERT INTO t(x) VALUES('n') RETURNING id").unwrap();
                    } else {
                        c.execute_batch("BEGIN; SELECT count(*) FROM t").unwrap();
                        std::thread::sleep(Duration::from_millis(1));
                        c.execute_batch("COMMIT").unwrap();
                    }
                }
            });
        }
    });
    assert_eq!(count(&d.open()?)?, 3 + 75);
    Ok(())
}

#[test]
fn other_statements_run_between_its_rows() -> Result<()> {
    let d = Dir::new("others");
    let a = d.filled()?;
    let b = d.open()?;
    let (mut s, mut s2) = (b.prepare(INSERT)?, b.prepare(INSERT)?);
    let mut rows = s.query([])?;
    rows.next()?;
    assert_eq!(b.execute("INSERT INTO t(x) VALUES('m')", [])?, 1);
    let mut rows2 = s2.query([])?;
    rows2.next()?;
    assert_eq!(count(&a)?, 3);
    while rows.next()?.is_some() {}
    // (the other write goes on: nothing is committed)
    assert_eq!((count(&a)?, b.changes()), (3, 2));
    drop(rows2);
    assert_eq!(count(&a)?, 8);
    // (a transaction begun between the rows is the caller's)
    drop(rows);
    let mut rows = s.query([])?;
    rows.next()?;
    b.execute_batch("BEGIN")?;
    drop(rows);
    assert!(!b.is_autocommit());
    assert_eq!((count(&a)?, count(&b)?), (8, 10));
    b.execute_batch("ROLLBACK")?;
    assert_eq!(count(&b)?, 8);
    Ok(())
}

#[test]
fn another_file_written_between_its_rows_is_waited_for() -> Result<()> {
    let (d, e) = (Dir::new("main"), Dir::new("attached"));
    drop(e.filled()?);
    let a = d.filled()?;
    a.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(()))?;
    let b = d.open()?;
    for c in [&a, &b] {
        c.execute("ATTACH ? AS other", [e.0.join("r.db").to_str()])?;
    }
    a.busy_timeout(Duration::from_secs(20))?;
    let mut s = a.prepare("INSERT INTO main.t(x) VALUES('p'),('q') RETURNING id")?;
    let mut rows = s.query([])?;
    rows.next()?;
    rows.next()?;
    a.execute("INSERT INTO other.t(x) VALUES('o')", [])?;
    let n = |c: &Connection| c.query_row("SELECT count(*) FROM other.t", [], |r| r.get::<_, i64>(0));
    b.execute_batch("BEGIN")?;
    assert_eq!(n(&b)?, 3);
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        b.execute_batch("COMMIT").unwrap();
        b
    });
    assert!(rows.next()?.is_none());
    assert_eq!((count(&a)?, n(&reader.join().unwrap())?), (5, 4));
    Ok(())
}

#[cfg(feature = "blob")]
#[test]
fn a_blob_is_closed_between_its_rows() -> Result<()> {
    let d = Dir::new("blob");
    let (b, a) = (d.filled()?, d.open()?);
    // (one that can be written still, and one whose row has changed)
    for changed in [false, true] {
        let blob = b.blob_open("main", "t", "x", 1, false)?;
        let mut s = b.prepare(INSERT)?;
        let mut rows = s.query([])?;
        rows.next()?;
        if changed {
            b.execute("UPDATE t SET x = 'A'", [])?;
        }
        let before = count(&a)?;
        blob.close()?;
        assert!(b.is_autocommit() && b.is_busy());
        assert_eq!(count(&a)?, before);
        while rows.next()?.is_some() {}
        assert_eq!(count(&a)?, before + 2);
    }
    Ok(())
}

#[test]
fn a_refused_commit_undoes_it() -> Result<()> {
    let d = Dir::new("refused");
    let mut c = d.filled()?;
    c.execute_batch("PRAGMA foreign_keys=1; CREATE TABLE k(y REFERENCES t(id) DEFERRABLE INITIALLY DEFERRED)")?;
    let mut s = c.prepare("INSERT INTO k VALUES(1),(77) RETURNING y")?;
    let mut rows = s.query([])?;
    rows.next()?;
    rows.next()?;
    assert_eq!(rows.next().unwrap_err().to_string(), "FOREIGN KEY constraint failed");
    drop(rows);
    drop(s);
    let n = |c: &Connection| c.query_row("SELECT count(*) FROM k", [], |r| r.get::<_, i64>(0));
    assert_eq!((n(&c)?, c.is_autocommit(), c.changes()), (0, true, 0));
    c.commit_hook(Some(|| true))?;
    let mut s = c.prepare(INSERT)?;
    let mut rows = s.query([])?;
    rows.next()?;
    drop(rows);
    drop(s);
    c.commit_hook(None::<fn() -> bool>)?;
    assert_eq!((count(&c)?, c.is_autocommit()), (3, true));
    Ok(())
}
