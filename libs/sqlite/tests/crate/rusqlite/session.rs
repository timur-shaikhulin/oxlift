//! Changesets beside other connections: a session's calls wait for a lock as
//! statements do, and `apply` asks the caller once about a table and once
//! about a conflict, however often it waits. Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use ::ox_rusqlite::session::{Changeset, ConflictAction, ConflictType, Session};
use ::ox_rusqlite::{Connection, ErrorCode, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_millis(200);
const TABLES: &str = "CREATE TABLE t(id INTEGER PRIMARY KEY, x); CREATE TABLE u(id INTEGER PRIMARY KEY, x)";

/// Changes of `t` and `u`: a row of each.
fn changes() -> Result<Changeset> {
    let c = Connection::open_in_memory()?;
    c.execute_batch(TABLES)?;
    let mut s = Session::new(&c)?;
    s.attach(None::<&str>)?;
    c.execute_batch("INSERT INTO t VALUES (1, 'new'); INSERT INTO u VALUES (1, 'new')")?;
    s.changeset()
}

/// Two connections of a new file with the tables.
fn two(name: &str) -> Result<(PathBuf, Connection, Connection)> {
    let d = std::env::temp_dir().join(format!("ox-sqlite-session-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let a = Connection::open(d.join("s.db"))?;
    a.execute_batch(&format!("{TABLES}; INSERT INTO u VALUES (1, 'old')"))?;
    let b = Connection::open(d.join("s.db"))?;
    b.busy_timeout(Duration::from_secs(20))?;
    Ok((d, a, b))
}

/// Applies `changes` to `b`; how often it asked about a table and a conflict.
fn apply(b: &Connection) -> (Result<()>, u32, u32) {
    let (tables, conflicts) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let (t, c) = (tables.clone(), conflicts.clone());
    let cs = changes().unwrap();
    let r = b.apply(
        &cs,
        Some(move |_: &str| {
            t.fetch_add(1, SeqCst);
            true
        }),
        move |kind, _| {
            assert_eq!(kind, ConflictType::SQLITE_CHANGESET_CONFLICT);
            c.fetch_add(1, SeqCst);
            ConflictAction::SQLITE_CHANGESET_REPLACE
        },
    );
    (r, tables.load(SeqCst), conflicts.load(SeqCst))
}

fn rows(c: &Connection) -> Result<String> {
    c.query_row("SELECT group_concat(x) FROM (SELECT x FROM t UNION ALL SELECT x FROM u)", [], |r| r.get(0))
}

/// `f` while `a` is in the transaction `begin`, for a time.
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

/// For one that has the file for itself, and at its commit for a reader
/// (rollback journal). As in SQLite it does not wait for another writer: it
/// has read the schema in its transaction by then.
#[test]
fn apply_waits() -> Result<()> {
    for begin in ["BEGIN EXCLUSIVE", "BEGIN; SELECT * FROM t"] {
        let (d, mut a, b) = two("apply")?;
        let start = Instant::now();
        let (r, tables, conflicts) = held(&mut a, begin, || apply(&b));
        assert_eq!((r, tables, conflicts), (Ok(()), 2, 1), "{begin}");
        assert!(start.elapsed() >= WAIT / 2);
        assert_eq!(rows(&a)?, "new,new", "{begin}");
        assert!(b.is_autocommit());
        drop((a, b));
        let _ = std::fs::remove_dir_all(&d);
    }
    Ok(())
}

/// When the time is up nothing is applied, and no transaction is left (SQLite
/// leaves one if it was the commit that waited); in a transaction of the caller's
/// the rest of it stays.
#[test]
fn apply_gives_up() -> Result<()> {
    for begin in ["BEGIN IMMEDIATE", "BEGIN; SELECT * FROM t"] {
        let (d, a, b) = two("up")?;
        b.busy_timeout(Duration::from_millis(30))?;
        a.execute_batch(begin)?;
        let (r, ..) = apply(&b);
        assert_eq!(r.unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{begin}");
        a.execute_batch("COMMIT")?;
        assert_eq!(rows(&b)?, "old");
        assert!(b.is_autocommit());
        b.execute_batch("BEGIN; INSERT INTO t VALUES (9, 'mine')")?;
        assert_eq!(apply(&b).0, Ok(()));
        assert!(!b.is_autocommit());
        b.execute_batch("COMMIT")?;
        assert_eq!(rows(&a)?, "new,mine,new");
        drop((a, b));
        let _ = std::fs::remove_dir_all(&d);
    }
    Ok(())
}

/// A changeset is made, and differences are found, once a lock lets it read;
/// one that waited too long can be made later.
#[test]
fn a_session_waits_to_read() -> Result<()> {
    let (d, mut a, b) = two("read")?;
    let mut s = Session::new(&b)?;
    s.attach(None::<&str>)?;
    b.execute_batch("INSERT INTO t VALUES (5, 'five')")?;
    b.busy_timeout(Duration::from_millis(30))?;
    a.execute_batch("BEGIN EXCLUSIVE")?;
    assert_eq!(s.changeset().err().and_then(|e| e.sqlite_error_code()), Some(ErrorCode::DatabaseBusy));
    a.execute_batch("COMMIT")?;
    b.busy_timeout(Duration::from_secs(20))?;
    let cs = held(&mut a, "BEGIN EXCLUSIVE", || s.changeset()).expect("changeset");
    assert_eq!(held(&mut a, "BEGIN EXCLUSIVE", || s.patchset()).expect("patchset").iter()?.count()?, 1);
    assert_eq!(cs.iter()?.count()?, 1);
    drop(s);
    b.execute_batch("ATTACH ':memory:' AS m; CREATE TABLE m.t(id INTEGER PRIMARY KEY, x)")?;
    let mut s = Session::new(&b)?;
    held(&mut a, "BEGIN EXCLUSIVE", || s.diff("m", "t")).expect("diff");
    assert_eq!(s.changeset()?.iter()?.count()?, 1);
    drop(s);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
