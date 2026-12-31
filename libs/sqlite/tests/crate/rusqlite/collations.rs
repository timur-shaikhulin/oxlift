//! The function for a collation no one added: it is given the connection
//! itself, once for each collation, whatever is in memory.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use ::ox_rusqlite::{Connection, Result};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn reversed(a: &str, b: &str) -> std::cmp::Ordering {
    b.cmp(a)
}

/// Adds the collation, and what it saw to the table `log`.
fn add(c: &Connection, name: &str) -> Result<()> {
    let seen = format!("{name} {} {}", c.path().is_some_and(|p| p.ends_with("c.db")), c.last_insert_rowid());
    c.execute("INSERT INTO log VALUES (?)", [seen])?;
    if name.starts_with("no") {
        return Err(::ox_rusqlite::Error::InvalidQuery);
    }
    // (a statement of its own that needs another one)
    if name == "outside" {
        c.query_row("SELECT 'a' < 'b' COLLATE inside", [], |r| r.get::<_, bool>(0))?;
    }
    c.create_collation(name, reversed)
}

#[test]
fn a_collation_is_asked_for_once_with_the_connection_itself() -> Result<()> {
    let d = std::env::temp_dir().join(format!("ox-sqlite-collations-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut c = Connection::open(d.join("c.db"))?;
    c.execute_batch("CREATE TABLE log(x); CREATE TABLE t(x, y); INSERT INTO t VALUES ('a', 'b'), ('c', 'd')")?;
    c.collation_needed(add)?;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    c.authorizer(Some(move |x: AuthContext<'_>| {
        if let AuthAction::Read { table_name: "t", column_name } = x.action {
            a.lock().unwrap().push(column_name.to_owned());
        }
        Authorization::Allow
    }))?;
    let sql = "SELECT group_concat(x, '') FROM (SELECT x FROM t WHERE x < 'b' COLLATE one OR y < 'z' COLLATE two ORDER BY y COLLATE one)";
    assert_eq!(c.query_row(sql, [], |r| r.get::<_, String>(0))?, "c");
    // (none is told twice)
    let first = std::mem::take(&mut *asked.lock().unwrap());
    assert_eq!(c.query_row(sql, [], |r| r.get::<_, String>(0))?, "c");
    assert_eq!(*asked.lock().unwrap(), first);
    assert!(c.query_row("SELECT 'a' < 'b' COLLATE outside", [], |r| r.get::<_, i64>(0))? == 0);
    for n in 0..2 {
        let e = c.prepare("SELECT 1; SELECT 'a' < 'b' COLLATE nosuch").map(|_| ()).err();
        let e = e.or(c.prepare("SELECT 'a' < 'b' COLLATE nosuch, 1 COLLATE another").map(|_| ()).err()).unwrap();
        assert!(e.to_string().contains("no such collation sequence: nosuch"), "{n}: {e}");
    }
    let log = c.prepare("SELECT x FROM log")?.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>>>()?;
    assert_eq!(log, LOG);
    drop(c);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

const LOG: [&str; 8] = ["one true 2", "two true 1", "outside true 2", "inside true 3", "nosuch true 4", "nosuch true 5", "nosuch true 6", "nosuch true 7"];

#[test]
fn asking_for_a_collation_does_not_take_longer_with_more_in_memory() -> Result<()> {
    let c = Connection::open_in_memory()?;
    c.execute_batch("CREATE TABLE t(x)")?;
    // (in steps: on Windows one call cannot use 100 MB of a new instance)
    for _ in 0..10 {
        c.execute("INSERT INTO t VALUES (zeroblob(10000000))", [])?;
    }
    c.collation_needed(|_, _| Ok(()))?;
    let start = Instant::now();
    for _ in 0..200 {
        assert!(c.prepare("SELECT 'a' = 'b' COLLATE nosuch").is_err());
    }
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    Ok(())
}

/// A collation that panics has given no order: its statement fails and writes
/// nothing. With any order in its place a duplicate came into a primary key, an
/// index missed rows, and a DELETE did not find its row.
#[test]
fn a_collation_that_panics_fails_its_statement() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let d = std::env::temp_dir().join(format!("ox-sqlite-collation-panics-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let writes = [
        "INSERT INTO t VALUES ('a', 9)",
        "INSERT OR REPLACE INTO t VALUES ('b', 9)",
        "INSERT INTO t VALUES ('a', 9) RETURNING v",
        "INSERT INTO t SELECT k || 'x', 1 FROM u ORDER BY k",
        "UPDATE t SET k = 'a' WHERE v = 2",
        "DELETE FROM t WHERE k = 'b'",
        "CREATE INDEX i ON u(k)",
        "SELECT k FROM u ORDER BY k",
        "SELECT 'a' < 'b' COLLATE c",
    ];
    for (n, mode) in ["memory", "delete", "wal"].into_iter().enumerate() {
        let c = if n == 0 { Connection::open_in_memory()? } else { Connection::open(d.join(mode))? };
        c.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |_| Ok(()))?;
        let bad = Arc::new(AtomicBool::new(false));
        let b = bad.clone();
        c.create_collation("c", move |x: &str, y: &str| if b.load(SeqCst) { panic!("no order") } else { x.cmp(y) })?;
        c.execute_batch(
            "CREATE TABLE t(k TEXT PRIMARY KEY COLLATE c, v); INSERT INTO t VALUES ('a', 1), ('b', 2), ('c', 3);
             CREATE TABLE u(k TEXT COLLATE c); INSERT INTO u VALUES ('c'), ('a'), ('b')",
        )?;
        let state = || -> Result<(String, i64, String)> {
            let of = |sql: &str| c.query_row(sql, [], |r| r.get::<_, String>(0));
            Ok((of("SELECT group_concat(k || v) FROM t NOT INDEXED")?, c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?, of("PRAGMA integrity_check")?))
        };
        let had = state()?;
        assert_eq!((had.0.as_str(), had.2.as_str()), ("a1,b2,c3", "ok"));
        for sql in writes {
            for tx in [false, true] {
                if tx {
                    c.execute_batch("BEGIN")?;
                }
                // (a query that is open goes on)
                let mut open = c.prepare("SELECT v FROM t NOT INDEXED")?;
                let mut rows = open.query([])?;
                assert!(rows.next()?.is_some());
                bad.store(true, SeqCst);
                let r = c.execute_batch(sql);
                bad.store(false, SeqCst);
                assert_eq!(r, Err(::ox_rusqlite::Error::UnwindingPanic), "{mode}, {tx}: {sql}");
                if !tx {
                    assert!(rows.next()?.is_some(), "{mode}: {sql}");
                }
                drop(rows);
                drop(open);
                // (as when there is no memory, the transaction may have ended)
                if !c.is_autocommit() {
                    c.execute_batch("COMMIT")?;
                }
                assert_eq!(state()?, had, "{mode}, {tx}: {sql}");
            }
        }
        // the same statement, once there is an order
        let mut s = c.prepare("INSERT INTO t VALUES (?1, 4)")?;
        bad.store(true, SeqCst);
        assert_eq!(s.execute(["d"]), Err(::ox_rusqlite::Error::UnwindingPanic));
        bad.store(false, SeqCst);
        assert_eq!(s.execute(["d"])?, 1);
        assert!(s.execute(["a"]).unwrap_err().to_string().contains("UNIQUE constraint failed"));
    }
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}
