//! Changesets beside other connections: a session's calls wait for a lock as
//! statements do, and `apply` asks the caller once about a table and once
//! about a conflict, however often it waits. Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
use ::ox_rusqlite::session::{Changeset, ConflictAction, ConflictType, Session};
use ::ox_rusqlite::{Connection, ErrorCode, InterruptHandle, Result, TransactionState, MAIN_DB};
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

/// Rows enough for the library to look for an interrupt.
const MANY: &str = "INSERT INTO t WITH RECURSIVE n(i) AS (SELECT 10 UNION ALL SELECT i + 1 FROM n WHERE i < 3000) SELECT i, i FROM n";

fn interrupted<T>(r: Result<T>) -> bool {
    r.err().and_then(|e| e.sqlite_error_code()) == Some(ErrorCode::OperationInterrupted)
}

/// An interrupt that comes while nothing runs stops nothing, a session's call
/// as little as a statement (ox-sqlite issue 173).
#[test]
fn an_interrupt_before_the_call_is_not_for_it() -> Result<()> {
    let (d, a, b) = two("idle")?;
    let handle = b.get_interrupt_handle();
    b.execute_batch("ATTACH ':memory:' AS m; CREATE TABLE m.t(id INTEGER PRIMARY KEY, x)")?;
    for begin in ["", "BEGIN"] {
        b.execute_batch(begin)?;
        let mut s = Session::new(&b)?;
        s.attach(None::<&str>)?;
        b.execute_batch(MANY)?;
        handle.interrupt();
        assert_eq!(s.changeset()?.iter()?.count()?, 2991, "{begin}");
        handle.interrupt();
        let cs = s.patchset()?;
        assert_eq!(cs.iter()?.count()?, 2991, "{begin}");
        drop(s);
        let mut s = Session::new(&b)?;
        handle.interrupt();
        s.diff("m", "t")?;
        assert_eq!(s.changeset()?.iter()?.count()?, 2991, "{begin}");
        drop(s);
        b.execute_batch("DELETE FROM t")?;
        handle.interrupt();
        b.apply(&cs, None::<fn(&str) -> bool>, |_, _| ConflictAction::SQLITE_CHANGESET_ABORT)?;
        assert_eq!(b.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 2991, "{begin}");
        b.execute_batch("DELETE FROM t")?;
    }
    b.execute_batch("COMMIT")?;
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

thread_local! {
    // (rusqlite's `busy_handler` takes a plain function)
    static OTHER: std::cell::RefCell<Option<(InterruptHandle, Connection)>> = const { std::cell::RefCell::new(None) };
}

fn interrupts(n: i32) -> bool {
    if let Some((handle, other)) = OTHER.take() {
        handle.interrupt();
        other.execute_batch("COMMIT").unwrap();
    }
    n < 5
}

/// `f` while another connection of `d` has the database for itself, which
/// interrupts `b` and lets go as it is waited for (`interrupts`).
fn interrupted_as_it_waits<R>(d: &std::path::Path, b: &Connection, f: impl FnOnce() -> R) -> R {
    let other = Connection::open(d.join("s.db")).unwrap();
    other.execute_batch("BEGIN EXCLUSIVE").unwrap();
    OTHER.set(Some((b.get_interrupt_handle(), other)));
    let r = f();
    assert!(OTHER.take().is_none(), "it did not wait");
    r
}

/// One that comes while the call waits ends it, however little it has to do,
/// and nothing after it; the session is of no use any more, as in SQLite
/// (ox-sqlite issue 173).
#[test]
fn an_interrupt_ends_a_waiting_call() -> Result<()> {
    let (d, a, mut b) = two("intr")?;
    b.busy_handler(Some(interrupts))?;
    b.execute_batch("ATTACH ':memory:' AS m; CREATE TABLE m.t(id INTEGER PRIMARY KEY, x)")?;
    let works = |begin: &str| -> Result<()> {
        assert_eq!(b.is_autocommit(), begin.is_empty());
        assert_eq!(rows(&b)?, "five,old", "{begin}");
        b.execute_batch(if begin.is_empty() { "" } else { "COMMIT" })
    };
    b.execute_batch("INSERT INTO t VALUES (5, 'five')")?;
    for begin in ["", "BEGIN"] {
        for patch in [false, true] {
            let mut s = Session::new(&b)?;
            s.attach(None::<&str>)?;
            b.execute_batch("UPDATE t SET x = 5; UPDATE t SET x = 'five'; UPDATE u SET x = 'old'")?;
            b.execute_batch(begin)?;
            let mut make = || if patch { s.patchset() } else { s.changeset() };
            assert!(interrupted(interrupted_as_it_waits(&d, &b, &mut make)), "{begin} {patch}");
            assert!(interrupted(make()), "{begin} {patch}");
            drop(s);
            works(begin)?;
        }
        let mut s = Session::new(&b)?;
        b.execute_batch(begin)?;
        assert!(interrupted(interrupted_as_it_waits(&d, &b, || s.diff("m", "t"))), "{begin}");
        works(begin)?;
        b.execute_batch(begin)?;
        let r = interrupted_as_it_waits(&d, &b, || apply(&b).0);
        assert!(interrupted(r), "{begin}");
        works(begin)?;
        // (the session is made anew, the interrupt gone)
        drop(s);
        let mut s = Session::new(&b)?;
        s.diff("m", "t")?;
        assert_eq!(s.changeset()?.iter()?.count()?, 1);
    }
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A reader that the filter closes is not waited for (ox-sqlite issue 171).
#[test]
fn apply_does_not_wait_for_a_reader_its_filter_drops() -> Result<()> {
    let (d, a, b) = two("dropped")?;
    b.busy_timeout(Duration::ZERO)?;
    a.execute_batch("BEGIN; SELECT * FROM t")?;
    assert_eq!(rows(&a)?, "old");
    let reader = std::sync::Mutex::new(Some(a));
    let filter = move |_: &str| {
        drop(reader.lock().unwrap().take());
        true
    };
    b.apply(&changes()?, Some(filter), |_, _| ConflictAction::SQLITE_CHANGESET_REPLACE)?;
    assert_eq!(rows(&b)?, "new,new");
    drop(b);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A change's values are asked of the library when the program asks: in any
/// order, more than once, and the same as in a conflict handler, which has
/// them all (ox-sqlite issue 203).
#[test]
fn the_values_of_a_change() -> Result<()> {
    use ::ox_rusqlite::hooks::Action;
    use ::ox_rusqlite::types::ValueRef;
    use ::ox_rusqlite::Error;
    let c = Connection::open_in_memory()?;
    c.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, x, y); INSERT INTO t VALUES (1, 'old', 2.5), (2, x'00ff', NULL)")?;
    let mut s = Session::new(&c)?;
    s.attach(None::<&str>)?;
    c.execute_batch("UPDATE t SET x = 'new' WHERE id = 1; DELETE FROM t WHERE id = 2")?;
    let all = s.changeset()?;
    let code = |r: Result<ValueRef<'_>>| match r {
        Err(Error::SqliteFailure(e, _)) => e.extended_code.get(),
        r => panic!("{r:?}"),
    };
    let (mut seen, mut changes) = (Vec::new(), all.iter()?);
    while let Some(i) = changes.next()? {
        seen.push(i.op()?.code());
        assert_eq!((i.op()?.table_name(), i.op()?.number_of_columns()), ("t", 3));
        assert_eq!((code(i.conflict(1)), code(i.conflict(3)), code(i.old_value(3)), code(i.old_value(usize::MAX))), (21, 21, 25, 25));
        assert!(i.fk_conflicts().is_err());
        if i.op()?.code() == Action::SQLITE_UPDATE {
            assert_eq!(i.new_value(1)?, ValueRef::Text(b"new"));
            assert_eq!((i.old_value(1)?, i.old_value(0)?), (ValueRef::Text(b"old"), ValueRef::Integer(1)));
            assert_eq!(i.new_value(1)?, ValueRef::Text(b"new"));
            assert!(matches!(i.new_value(2), Err(Error::InvalidColumnIndex(2))), "it is not changed");
            assert_eq!(code(i.new_value(3)), 25);
        } else {
            assert_eq!((i.old_value(2)?, i.old_value(1)?), (ValueRef::Null, ValueRef::Blob(&[0, 255])));
            assert_eq!((code(i.new_value(1)), code(i.new_value(3))), (21, 21), "a deleted row has none");
        }
        assert_eq!(i.pk()?, [1, 0, 0]);
    }
    seen.sort_by_key(|a| *a as i32);
    assert_eq!(seen, [Action::SQLITE_DELETE, Action::SQLITE_UPDATE]);

    let other = Connection::open_in_memory()?;
    other.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, x, y); INSERT INTO t VALUES (1, 'its own', 2.5), (2, x'00ff', NULL)")?;
    let conflicts = Arc::new(AtomicU32::new(0));
    let count = conflicts.clone();
    other.apply(&all, None::<fn(&str) -> bool>, move |kind, i| {
        assert!(matches!(kind, ConflictType::SQLITE_CHANGESET_DATA));
        let values = (i.conflict(1).unwrap(), i.old_value(1).unwrap(), i.new_value(1).unwrap());
        assert_eq!(values, (ValueRef::Text(b"its own"), ValueRef::Text(b"old"), ValueRef::Text(b"new")));
        assert_eq!(i.pk().unwrap(), [1, 0, 0]);
        count.fetch_add(1, SeqCst);
        ConflictAction::SQLITE_CHANGESET_REPLACE
    })?;
    assert_eq!(conflicts.load(SeqCst), 1);
    assert_eq!(other.query_row("SELECT group_concat(id || x) FROM t", [], |r| r.get::<_, String>(0))?, "1new");
    Ok(())
}

/// An iterator reads its changeset in pieces: changes across their ends,
/// values larger than a piece, iterators side by side, and one left half way.
#[test]
fn a_changeset_is_read_in_pieces() -> Result<()> {
    use ::ox_rusqlite::types::ValueRef;
    let c = Connection::open_in_memory()?;
    c.execute_batch(TABLES)?;
    let mut s = Session::new(&c)?;
    s.attach(None::<&str>)?;
    let size = |i: i64| if i % 50 == 0 { 300_000 } else { (i * i % 3001) as usize };
    for i in 1..=200 {
        let table = if i % 2 == 0 { "t" } else { "u" };
        c.execute(&format!("INSERT INTO {table} VALUES (?1, ?2)"), (i, vec![i as u8; size(i)]))?;
    }
    let all = s.changeset()?;
    let mut half = all.iter()?;
    for _ in 0..77 {
        assert!(half.next()?.is_some());
    }
    let read = |cs: &Changeset| -> Result<Vec<i64>> {
        let (mut ids, mut changes) = (Vec::new(), cs.iter()?);
        while let Some(i) = changes.next()? {
            let ValueRef::Integer(id) = i.new_value(0)? else { panic!("no id") };
            assert_eq!(i.op()?.table_name(), if id % 2 == 0 { "t" } else { "u" });
            assert!(i.new_value(1)? == ValueRef::Blob(&vec![id as u8; size(id)]), "row {id}");
            ids.push(id);
        }
        assert!(changes.next()?.is_none(), "it stays at its end");
        ids.sort_unstable();
        Ok(ids)
    };
    assert_eq!(read(&all)?, (1..=200).collect::<Vec<_>>());
    assert_eq!(read(&all.clone())?.len(), 200);
    let mut n = 77;
    while half.next()?.is_some() {
        n += 1;
    }
    assert_eq!(n, 200);
    assert_eq!(Session::new(&c)?.changeset()?.iter()?.next()?.map(|_| ()), None, "no change at all");
    Ok(())
}

/// A changeset about as large as the memory a connection starts with where
/// memory counts (the first one has 256 MiB) is made and applied at the first
/// try, also in a transaction.
#[test]
fn a_large_changeset_needs_no_second_try() -> Result<()> {
    ox_sqlite::Library::count_memory(true);
    let (d, a, b) = two("large")?;
    let mut s = Session::new(&a)?;
    s.attach(Some("t"))?;
    for i in 0..3 {
        a.execute("INSERT INTO t VALUES (?1, ?2)", (i, vec![7u8; 85_000_000]))?;
    }
    a.execute_batch("BEGIN; INSERT INTO t VALUES (3, 'last')")?;
    let all = s.changeset()?;
    assert!(!a.is_autocommit());
    a.execute_batch("COMMIT")?;
    let applied = |c: &Connection| {
        let sums = c.query_row("SELECT count(*), sum(length(x)) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)));
        assert_eq!(sums.unwrap(), (4, 255_000_004));
    };
    let c = Connection::open(d.join("c.db"))?;
    c.execute_batch(TABLES)?;
    c.apply(&all, None::<fn(&str) -> bool>, |_, _| ConflictAction::SQLITE_CHANGESET_ABORT)?;
    applied(&c);
    drop((all, b));
    let c = Connection::open(d.join("d.db"))?;
    c.execute_batch(TABLES)?;
    let mut streamed = Vec::new();
    s.changeset_strm(&mut streamed)?;
    c.apply_strm(&mut &streamed[..], None::<fn(&str) -> bool>, |_, _| ConflictAction::SQLITE_CHANGESET_ABORT)?;
    applied(&c);
    drop(s);
    drop((a, c));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The changeset of a session without changes reads nothing: in a transaction
/// that has read nothing either, others can write after it, and then this one.
#[test]
fn no_change_locks_nothing() -> Result<()> {
    for journal in ["DELETE", "WAL"] {
        let (d, a, b) = two("none")?;
        a.execute_batch(&format!("PRAGMA journal_mode={journal}; BEGIN"))?;
        let mut s = Session::new(&a)?;
        s.attach(Some("t"))?;
        let mut streamed = vec![];
        s.changeset_strm(&mut streamed)?;
        s.patchset_strm(&mut streamed)?;
        assert!(streamed.is_empty());
        assert!(s.changeset()?.iter()?.next()?.is_none());
        s.patchset()?;
        assert_eq!(a.transaction_state(Some(MAIN_DB))?, TransactionState::None, "{journal}");
        b.execute_batch("INSERT INTO t VALUES (1, 'b')")?;
        a.execute_batch("INSERT INTO t VALUES (2, 'a')")?;
        s.changeset_strm(&mut streamed)?;
        assert!(!streamed.is_empty());
        a.execute_batch("COMMIT")?;
        drop(s);
        drop((a, b));
        let _ = std::fs::remove_dir_all(&d);
    }
    Ok(())
}

/// A session whose table is gone gives no changeset any more, as in SQLite,
/// and in a transaction that has read nothing locks nothing.
#[test]
fn a_session_that_ended_locks_nothing() -> Result<()> {
    let (d, a, b) = two("ended")?;
    a.execute_batch("CREATE TABLE gone(x PRIMARY KEY)")?;
    let mut s = Session::new(&a)?;
    s.attach(None::<&str>)?;
    a.execute_batch("INSERT INTO gone VALUES (1); DROP TABLE gone")?;
    assert!(s.changeset().is_err());
    a.execute_batch("BEGIN")?;
    assert!(s.changeset().is_err());
    assert!(s.patchset().is_err());
    assert!(s.diff(MAIN_DB, "t").is_err());
    assert_eq!(a.transaction_state(Some(MAIN_DB))?, TransactionState::None);
    b.execute_batch("INSERT INTO t VALUES (1, 'b')")?;
    a.execute_batch("COMMIT")?;
    drop(s);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
