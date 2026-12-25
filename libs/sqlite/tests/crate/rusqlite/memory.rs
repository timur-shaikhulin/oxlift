//! What one call may need of a library's memory, which cannot grow during a
//! call. It is all there from the start where that costs addresses only. Where
//! memory counts as used when it is set aside, on Windows, a connection to a file
//! starts with little (`small`: here too); a query that is refused memory is made
//! again with more, if nothing of it can be seen, and a write never.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::functions::FunctionFlags;
use ::ox_rusqlite::trace::TraceEventCodes;
use ::ox_rusqlite::{Connection, ErrorCode, Result, StatementStatus};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const ROWS: i64 = 300;

/// A statement that adds `ROWS` rows of 1 MiB to `table`.
fn adds(table: &str, value: &str) -> String {
    format!("WITH RECURSIVE i(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM i WHERE x < {ROWS}) INSERT INTO {table} SELECT {value} FROM i")
}

const MIB: &str = "zeroblob(1 << 20)";

fn count(c: &Connection, table: &str) -> i64 {
    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn a_statement_adds_much_to_a_database_in_memory() -> Result<()> {
    let _alone = alone();
    let shared = format!("file:/ox-memory-{}?vfs=memdb", std::process::id());
    // (the first name does not say so at once)
    for name in ["file:x?mode=%6demory", ":memory:", &shared] {
        let c = Connection::open(name)?;
        c.execute_batch("CREATE TABLE t(x)")?;
        // (Windows has less for one of several connections)
        if cfg!(windows) {
            let _ = c.execute(&adds("t", MIB), []).and_then(|_| c.execute("DELETE FROM t", []));
        }
        assert_eq!(c.execute(&adds("t", MIB), [])?, ROWS as usize, "{name}");
        assert_eq!(count(&c, "t"), ROWS);
    }
    Ok(())
}

/// One test at a time, and no memory that a connection has left, maybe a large
/// one, for the next: this one has it, as long as it is there.
struct Alone(Option<Connection>, std::path::PathBuf, #[expect(dead_code)] MutexGuard<'static, ()>);

fn alone() -> Alone {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    ox_sqlite::Library::count_memory(false);
    let p = std::env::temp_dir().join(format!("ox-memory-none-{}.db", std::process::id()));
    Alone(Some(Connection::open(&p).unwrap()), p, one)
}

/// `alone`, on a system where memory counts.
fn small() -> Alone {
    let alone = alone();
    ox_sqlite::Library::count_memory(true);
    alone
}

impl Drop for Alone {
    fn drop(&mut self) {
        // (what it leaves is there for the next)
        self.0.take();
        let _ = std::fs::remove_file(&self.1);
    }
}

/// What a query is refused ends an open transaction, as in SQLite, and what is
/// written after that stands alone. A connection beside others has as much for
/// one call as one that has the process to itself.
#[test]
#[cfg(not(windows))]
fn a_large_read_leaves_the_transaction_open() -> Result<()> {
    let _alone = alone();
    let p = std::env::temp_dir().join(format!("ox-memory-tx-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let others: Vec<_> = (0..20).map(|_| Connection::open(&p)).collect::<Result<_>>()?;
    others[0].execute_batch("CREATE TABLE a(x); CREATE TABLE big(b); INSERT INTO big VALUES (zeroblob(90000000))")?;
    let mut c = Connection::open(&p)?;
    let tx = c.transaction()?;
    tx.execute("INSERT INTO a VALUES ('first')", [])?;
    assert_eq!(tx.query_row("SELECT length(hex(b)) FROM big", [], |r| r.get::<_, i64>(0))?, 180_000_000);
    tx.execute("INSERT INTO a VALUES ('second')", [])?;
    tx.commit()?;
    assert_eq!(count(&others[1], "a"), 2);
    drop((c, others));
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// A connection to a new file, with a database in memory beside it.
fn beside(name: &str) -> Result<(std::path::PathBuf, Connection)> {
    let p = std::env::temp_dir().join(format!("ox-memory-{name}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let c = Connection::open(&p)?;
    c.execute_batch("CREATE TABLE f(x); INSERT INTO f VALUES (1); ATTACH ':memory:' AS m; CREATE TABLE m.t(x)")?;
    Ok((p, c))
}

fn refused<T: std::fmt::Debug>(r: Result<T>) {
    assert_eq!(r.unwrap_err().sqlite_error_code(), Some(ErrorCode::OutOfMemory));
}

/// A query whose one row needs more than a file's connection starts with: the
/// length of a text.
const LENGTH: i64 = ROWS * ((2 << 20) + 1) - 1;

fn long(of: &str) -> String {
    format!("WITH RECURSIVE i(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM i WHERE x < {ROWS}) SELECT length(group_concat(hex({of}))) FROM i JOIN f ON f.x = 1")
}

/// What a program can ask of the last writes.
fn counts(c: &Connection) -> (u64, u64, i64) {
    (c.changes(), c.total_changes(), c.last_insert_rowid())
}

#[test]
fn a_query_refused_memory_is_made_again_unseen() -> Result<()> {
    let _alone = small();
    let (p, c) = beside("again")?;
    c.execute_batch("INSERT INTO f VALUES (2), (3); INSERT INTO f(rowid, x) VALUES (777, 7), (778, 8); UPDATE f SET x = x WHERE x > 1")?;
    let before = counts(&c);
    assert_eq!((before.0, before.2), (4, 778));
    {
        let mut s = c.prepare(&long(MIB))?;
        assert_eq!(s.query_row([], |r| r.get::<_, i64>(0))?, LENGTH);
        assert_eq!(s.get_status(StatementStatus::Run), 1);
    }
    assert_eq!((counts(&c), c.is_autocommit()), (before, true));
    // a prepare too
    let (q, c) = beside("prepare")?;
    let list = "1,".repeat(3_000_000);
    c.set_limit(::ox_rusqlite::limits::Limit::SQLITE_LIMIT_SQL_LENGTH, 100_000_000)?;
    let before = counts(&c);
    assert_eq!(c.query_row(&format!("SELECT count(*) FROM f WHERE x IN ({list}1)"), [], |r| r.get::<_, i64>(0))?, 1);
    assert_eq!(counts(&c), before);
    drop(c);
    let _ = (std::fs::remove_file(p), std::fs::remove_file(q));
    Ok(())
}

/// Not where it has ended the caller's transaction, or would call something of
/// the program's twice, or be told of twice.
#[test]
fn a_query_that_did_something_is_not_made_again() -> Result<()> {
    let _alone = small();
    let (p, c) = beside("transaction")?;
    c.execute_batch("BEGIN; INSERT INTO f VALUES (2)")?;
    let length = |c: &Connection| c.query_row(&long(MIB), [], |r| r.get::<_, i64>(0));
    refused(length(&c));
    assert_eq!((c.is_autocommit(), count(&c, "f")), (true, 1));
    // (there is more memory for it now)
    assert_eq!(length(&c)?, LENGTH);
    let _ = std::fs::remove_file(p);

    let (p, c) = beside("function")?;
    let calls = Arc::new(AtomicU32::new(0));
    let n = calls.clone();
    c.create_scalar_function("g", 1, FunctionFlags::default(), move |x| {
        n.fetch_add((x.get::<i64>(0)? == 1) as u32, SeqCst);
        Ok(1i64)
    })?;
    refused(c.query_row(&long("zeroblob(g(i.x) << 20)"), [], |r| r.get::<_, i64>(0)));
    assert_eq!(calls.load(SeqCst), 1);
    let _ = std::fs::remove_file(p);

    let (p, mut c) = beside("trace")?;
    let n = calls.clone();
    c.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(move |_: ::ox_rusqlite::trace::TraceEvent<'_>| assert!(n.fetch_add(1, SeqCst) < 9)))?;
    refused(length(&c));
    assert_eq!(calls.load(SeqCst), 2);
    drop(c);
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// A write never is, whatever is known of it: it could use what it left itself.
#[test]
fn a_write_refused_memory_is_not_made_again() -> Result<()> {
    let _alone = small();
    let mut kept = Vec::new();
    for (n, value) in ["1", "changes()", "last_insert_rowid()", "total_changes()"].into_iter().enumerate() {
        let (p, c) = beside(&format!("write-{n}"))?;
        c.execute_batch("CREATE TABLE m.n(v, x); INSERT INTO f(rowid, x) VALUES (777, 7)")?;
        let write = adds("m.n", &format!("{value}, {MIB}"));
        refused(c.execute(&write, []));
        assert_eq!((count(&c, "m.n"), c.is_autocommit()), (0, true), "{value}");
        // (there is more memory for it each time, and the program knows)
        let written = (0..4).find_map(|_| c.execute(&write, []).ok());
        assert_eq!(written, Some(ROWS as usize), "{value}");
        assert_eq!(count(&c, "m.n"), ROWS);
        let _ = std::fs::remove_file(p);
        kept.push(c);
    }
    // in a transaction it alone is undone
    let (p, c) = beside("write-open")?;
    c.execute_batch("BEGIN; INSERT INTO f VALUES (2); SAVEPOINT s; INSERT INTO f VALUES (3)")?;
    refused(c.execute(&adds("m.t", MIB), []));
    assert_eq!((c.is_autocommit(), count(&c, "f"), count(&c, "m.t")), (false, 3, 0));
    c.execute_batch("ROLLBACK TO s; RELEASE s; COMMIT")?;
    assert_eq!(count(&c, "f"), 2);
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// A text of a UTF-16 database is converted when it is asked for, which needs
/// more than its row did: it is right or there is an error, never what it is
/// made from.
#[test]
fn a_text_there_was_no_room_to_convert_is_never_given_as_it_is() -> Result<()> {
    let _alone = small();
    let p = std::env::temp_dir().join(format!("ox-memory-utf16-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    Connection::open(&p)?.execute_batch("PRAGMA encoding = 'UTF-16'; CREATE TABLE t(x)")?;
    for mib in [6, 25, 60] {
        let text = "y".repeat(mib << 20);
        let writes = Connection::open(&p)?;
        // (a write that is refused memory has more the next time)
        assert!((0..6).any(|_| writes.execute_batch("DELETE FROM t").and_then(|()| writes.execute("INSERT INTO t VALUES (?1)", [&text])).is_ok()), "{mib}");
        drop(writes);
        assert!(Connection::open(&p)?.query_row("SELECT x FROM t", [], |r| r.get::<_, String>(0))? == text, "{mib}");
        // (one after the other: small ones are read ahead)
        let c = Connection::open(&p)?;
        let mut s = c.prepare("SELECT 'a' UNION ALL SELECT x FROM t")?;
        let mut rows = s.query([])?;
        assert_eq!(rows.next()?.unwrap().get::<_, String>(0)?, "a");
        assert!(rows.next()?.unwrap().get::<_, String>(0)? == text, "{mib}");
        // that it was refused at first is nothing to the next row, nor to a
        // transaction (which is over if the row itself was refused)
        for begin in ["", "BEGIN; CREATE TABLE other(x)"] {
            let c = Connection::open(&p)?;
            c.execute_batch(begin)?;
            let mut s = c.prepare("SELECT x FROM t UNION ALL SELECT 'b'")?;
            let mut rows = s.query([])?;
            match rows.next() {
                Err(_) if !begin.is_empty() => assert!(c.is_autocommit()),
                row => {
                    assert!(row?.unwrap().get::<_, String>(0)? == text, "{mib}");
                    assert_eq!(rows.next()?.unwrap().get::<_, String>(0)?, "b", "{mib}");
                    assert!(rows.next()?.is_none());
                    assert_eq!(c.is_autocommit(), begin.is_empty());
                }
            }
        }
        // in a call nothing can grow
        let c = Connection::open(&p)?;
        c.create_scalar_function("is_text", 1, FunctionFlags::default(), |f| Ok(f.get_raw(0).as_str()?.bytes().all(|b| b == b'y')))?;
        if let Ok(right) = c.query_row("SELECT is_text(x) FROM t", [], |r| r.get::<_, bool>(0)) {
            assert!(right, "{mib}");
        }
    }
    let _ = std::fs::remove_file(&p);
    Ok(())
}

/// A function is not given an empty blob for one there is no memory for: the
/// query fails.
#[test]
fn a_blob_there_is_no_room_for_is_not_given_as_empty() -> Result<()> {
    let _alone = small();
    let p = std::env::temp_dir().join(format!("ox-memory-zeroblob-{}.db", std::process::id()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    // (the first cannot have so much in a call; one that has it is right)
    for n in [0, 5, 400_000_000] {
        let c = Connection::open(&p)?;
        let s = seen.clone();
        c.create_scalar_function("seen", 1, FunctionFlags::default(), move |f| {
            let n = f.get_raw(0).as_blob()?.len();
            s.lock().unwrap().push(n);
            Ok(1)
        })?;
        let r = c.query_row(&format!("SELECT seen(zeroblob({n}))"), [], |r| r.get::<_, i64>(0));
        let seen = std::mem::take(&mut *seen.lock().unwrap());
        assert!(seen.iter().all(|s| *s == n), "{n}: {seen:?}");
        assert_eq!(r.is_ok(), seen.len() == 1, "{n}: {r:?}");
        assert!(n > 5 || r.is_ok());
    }
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// Where memory counts, many connections do not set gigabytes aside: those to one
/// file share a library after the first ones, and all of them work.
#[cfg(target_os = "linux")]
#[test]
fn many_connections_set_little_aside() -> Result<()> {
    let _alone = small();
    let p = std::env::temp_dir().join(format!("ox-memory-aside-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let size = || {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        status.split("VmSize:").nth(1).unwrap().split_whitespace().next().unwrap().parse::<u64>().unwrap() >> 10
    };
    let before = size();
    // (each has 32 MiB at least where it has its own)
    let all: Vec<_> = (0..300).map(|_| Connection::open(&p)).collect::<Result<_>>()?;
    assert!(size() < before + 7000, "{} MiB, then {}", before, size());
    all[0].execute_batch("PRAGMA synchronous = OFF; CREATE TABLE t(x)")?;
    for (i, c) in all.iter().enumerate() {
        c.execute_batch("PRAGMA synchronous = OFF")?;
        c.execute("INSERT INTO t VALUES (?1)", [i as i64])?;
        assert_eq!(count(c, "t"), i as i64 + 1);
    }
    drop(all);
    let _ = std::fs::remove_file(p);
    Ok(())
}
