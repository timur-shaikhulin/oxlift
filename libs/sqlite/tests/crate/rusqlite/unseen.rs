//! The transactions, waits and statements of our own that are not the
//! caller's: a write that cannot commit leaves what SQLite's own leaves, and
//! the caller's callbacks are told of none of ours.
#![forbid(unsafe_code)]

use ::ox_rusqlite::backup::Backup;
use ::ox_rusqlite::functions::FunctionFlags;
use ::ox_rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use ::ox_rusqlite::trace::{TraceEvent, TraceEventCodes};
use ::ox_rusqlite::{Connection, Error, ErrorCode, MAIN_DB, Result, StatementStatus};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("ox-sqlite-unseen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    /// A connection that does not wait.
    fn open(&self, name: &str) -> Connection {
        let c = Connection::open(self.0.join(name)).unwrap();
        c.busy_timeout(Duration::ZERO).unwrap();
        c
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn int(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> i32 {
    r.unwrap_err().sqlite_extended_error_code().unwrap()
}

fn run(c: &Connection, sql: &str) -> Result<()> {
    let mut st = c.prepare(sql)?;
    let mut rows = st.raw_query();
    while rows.next()?.is_some() {}
    Ok(())
}

const TABLE: &str = "CREATE TABLE t(id INTEGER PRIMARY KEY, x); INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c');
    CREATE TABLE log(x); CREATE TABLE f(p REFERENCES t(id) DEFERRABLE INITIALLY DEFERRED)";
const READ: &str = "BEGIN; SELECT count(*) FROM t";
const BUSY: i32 = 5;

#[test]
fn a_write_that_cannot_commit_counts_no_rows() -> Result<()> {
    let d = Dir::new("counts");
    // (setup, the write, its error, the rows its triggers count)
    for (i, (setup, sql, error, others)) in [
        ("", "INSERT INTO t(x) VALUES ('p'), ('q')", BUSY, 0),
        ("", "INSERT INTO t(x) VALUES ('p'), ('q') RETURNING id", BUSY, 0),
        ("", "UPDATE t SET x = 'z'", BUSY, 0),
        ("", "DELETE FROM t WHERE id > 1", BUSY, 0),
        ("", "DELETE FROM t", BUSY, 0),
        ("", "REPLACE INTO t VALUES (1, 'n')", BUSY, 0),
        ("", "INSERT INTO f VALUES (98), (99)", 787, 0),
        // (a trigger's rows are counted as it ends: they stay)
        ("CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO log VALUES (new.x), (1); END", "INSERT INTO t(x) VALUES ('p'), ('q')", BUSY, 4),
    ]
    .into_iter()
    .enumerate()
    {
        let (a, b) = (d.open(&format!("{i}.db")), d.open(&format!("{i}.db")));
        a.execute_batch(TABLE)?;
        a.execute_batch(setup)?;
        b.execute_batch("PRAGMA foreign_keys = ON")?;
        assert_eq!(b.execute("INSERT INTO log VALUES (0)", [])?, 1);
        a.execute_batch(READ)?;
        for _ in 0..2 {
            let before = b.total_changes();
            assert_eq!(code(run(&b, sql)), error, "{sql}");
            assert_eq!((b.changes(), b.total_changes() - before), (0, others), "{sql}");
            assert!(b.is_autocommit());
        }
        // (a write that counts no rows leaves what the last one counted)
        a.execute_batch("COMMIT")?;
        assert_eq!(b.execute("INSERT INTO log VALUES (1), (2)", [])?, 2);
        a.execute_batch(READ)?;
        let before = b.total_changes();
        assert_eq!(code(b.execute_batch("CREATE TABLE u(y)")), BUSY);
        assert_eq!((b.changes(), b.total_changes()), (2, before));
        a.execute_batch("COMMIT")?;
        assert_eq!((int(&a, "SELECT count(*) FROM t"), int(&a, "SELECT count(*) FROM log")), (3, 3), "{sql}");
        // ... and with the reader gone it is done
        if error == BUSY {
            run(&b, sql)?;
            assert!(b.changes() > 0, "{sql}");
        }
    }
    Ok(())
}

/// A full-text table writes its index at the COMMIT, by statements that count
/// rows of their own (ox-sqlite issue 186).
#[test]
fn a_write_to_a_full_text_table_counts_its_own_rows() -> Result<()> {
    let d = Dir::new("fts");
    for mode in ["delete", "wal"] {
        let c = d.open(&format!("{mode}.db"));
        let _: String = c.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |r| r.get(0))?;
        c.execute_batch("CREATE VIRTUAL TABLE f USING fts5(t)")?;
        c.busy_timeout(Duration::from_secs(5))?;
        for (sql, n) in [
            ("INSERT INTO f VALUES ('a'), ('b'), ('c'), ('d'), ('e')", 5),
            ("UPDATE f SET t = 'z' WHERE rowid < 4", 3),
            ("DELETE FROM f WHERE rowid > 1", 4),
            ("DELETE FROM f WHERE rowid > 1", 0),
        ] {
            assert_eq!((c.execute(sql, [])?, c.changes()), (n, n as u64), "{mode}: {sql}");
        }
    }
    Ok(())
}

/// The rows a DROP deletes for a foreign key's sake are not counted if the
/// key then refuses it (ox-sqlite issue 188).
#[test]
fn a_refused_drop_counts_no_rows() -> Result<()> {
    let d = Dir::new("drop");
    for defer in ["", "DEFERRABLE INITIALLY DEFERRED"] {
        let c = d.open(&format!("{}.db", defer.len()));
        c.execute_batch(&format!(
            "PRAGMA foreign_keys = ON; CREATE TABLE par(id INTEGER PRIMARY KEY); CREATE TABLE kid(p REFERENCES par {defer});
             INSERT INTO par VALUES (1), (2), (3); INSERT INTO kid VALUES (1)"
        ))?;
        c.busy_timeout(Duration::from_secs(5))?;
        let before = (c.changes(), c.total_changes());
        assert!(c.execute_batch("DROP TABLE par").is_err());
        assert_eq!(c.total_changes(), before.1, "{defer}");
        assert_eq!(int(&c, "SELECT count(*) FROM par"), 3);
    }
    Ok(())
}

/// A write that cannot begin, as another connection has changed the schema,
/// leaves the counts of the write before it.
#[test]
fn a_write_that_could_not_begin_leaves_the_counts() -> Result<()> {
    let d = Dir::new("begin");
    for (i, how) in ["alone", "a reader", "a handler", "attached"].iter().enumerate() {
        for (change, sql, said) in [
            ("DROP TABLE t", "INSERT INTO t(y) VALUES (1)", "no such table"),
            ("ALTER TABLE t DROP COLUMN y", "UPDATE t SET y = 2", "no such column"),
        ] {
            let name = format!("{i}-{}.db", change.len());
            let (a, r) = (d.open(&name), d.open(&name));
            a.execute_batch("CREATE TABLE t(x, y); CREATE TABLE kept(x)")?;
            let mut b = if *how == "attached" { d.open(&format!("own-{name}")) } else { d.open(&name) };
            match *how {
                "attached" => drop(b.execute("ATTACH ?1 AS a", [d.0.join(&name).to_str()])?),
                "a handler" => b.busy_handler(Some(|n| n < 3))?,
                _ => {}
            }
            assert_eq!(b.execute("INSERT INTO kept VALUES (1), (2), (3)", [])?, 3);
            a.execute_batch(change)?;
            if *how == "a reader" {
                r.execute_batch("BEGIN; SELECT * FROM kept")?;
            }
            let e = b.execute(sql, []).unwrap_err().to_string();
            assert!(e.contains(said), "{how}: {e}");
            assert_eq!((b.changes(), b.total_changes()), (3, 3), "{how}: {change}");
        }
    }
    Ok(())
}

#[test]
fn a_commit_hook_that_refuses_beside_a_reader() -> Result<()> {
    let d = Dir::new("hook");
    let (a, mut b) = (d.open("t.db"), d.open("t.db"));
    a.execute_batch(TABLE)?;
    // (the mode changes behind `b`: it takes the write for one that waits)
    assert_eq!(b.execute("INSERT INTO log VALUES (1)", [])?, 1);
    a.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    a.execute_batch(READ)?;
    b.commit_hook(Some(|| true))?;
    let before = b.total_changes();
    assert_eq!(code(b.execute("INSERT INTO t(x) VALUES ('p'), ('q')", [])), 531);
    assert_eq!((b.changes(), b.total_changes() - before), (0, 0));
    b.commit_hook(None::<fn() -> bool>)?;
    assert_eq!(b.execute("INSERT INTO t(x) VALUES ('p'), ('q')", [])?, 2);
    Ok(())
}

#[test]
fn a_write_that_cannot_commit_leaves_the_open_queries() -> Result<()> {
    let d = Dir::new("open");
    let (a, b) = (d.open("t.db"), d.open("t.db"));
    a.execute_batch(TABLE)?;
    let mut st = b.prepare("SELECT id FROM t")?;
    for sql in ["CREATE TABLE u(y)", "CREATE INDEX i ON log(x)", "ALTER TABLE log RENAME TO l", "INSERT INTO t VALUES (9, 'n')"] {
        let mut rows = st.query([])?;
        let mut ids = vec![rows.next()?.unwrap().get::<_, i64>(0)?];
        a.execute_batch(READ)?;
        assert_eq!(code(b.execute_batch(sql)), BUSY, "{sql}");
        while let Some(r) = rows.next()? {
            ids.push(r.get(0)?);
        }
        assert_eq!(ids, [1, 2, 3], "{sql}");
        a.execute_batch("COMMIT")?;
        assert_eq!(int(&a, "SELECT count(*) FROM log"), 0);
        // (nothing of it is left: neither a lock nor a change)
        a.execute_batch("BEGIN EXCLUSIVE; COMMIT")?;
    }
    assert_eq!(b.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
    Ok(())
}

type Seen = Arc<Mutex<Vec<String>>>;

fn take(s: &Seen) -> Vec<String> {
    std::mem::take(&mut s.lock().unwrap())
}

fn traced(c: &mut Connection) -> Result<Seen> {
    let seen = Seen::default();
    let s = seen.clone();
    c.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(move |e: TraceEvent<'_>| {
            s.lock().unwrap().push(match e {
                TraceEvent::Stmt(_, sql) => sql.to_string(),
                TraceEvent::Profile(..) => "end".to_string(),
                _ => return,
            });
        }),
    )?;
    Ok(seen)
}

/// Every pragma and transaction it is asked for; it answers `with`.
fn asked(c: &mut Connection, with: Authorization) -> Result<Seen> {
    let seen = Seen::default();
    let s = seen.clone();
    c.authorizer(Some(move |x: AuthContext<'_>| match x.action {
        AuthAction::Pragma { pragma_name, pragma_value } => {
            s.lock().unwrap().push(format!("{pragma_name} {pragma_value:?}"));
            with
        }
        AuthAction::Transaction { .. } => {
            s.lock().unwrap().push("transaction".to_string());
            with
        }
        _ => Authorization::Allow,
    }))?;
    Ok(seen)
}

#[test]
fn a_blob_beside_another_connection_is_not_traced() -> Result<()> {
    let d = Dir::new("blob");
    let (a, mut b) = (d.open("t.db"), d.open("t.db"));
    a.execute_batch(TABLE)?;
    let (t, u) = (traced(&mut b)?, asked(&mut b, Authorization::Deny)?);
    for i in 1..3 {
        let mut blob = b.blob_open(MAIN_DB, "t", "x", 1, false)?;
        blob.write_at(&[b'0' + i], 0)?;
        blob.close()?;
        assert_eq!((take(&t), take(&u)), (vec![], vec![]));
        assert_eq!(a.query_row("SELECT x FROM t WHERE id = 1", [], |r| r.get::<_, String>(0))?, i.to_string());
    }
    Ok(())
}

#[test]
fn a_backup_is_not_traced() -> Result<()> {
    let d = Dir::new("backup");
    let (mut from, mut to) = (d.open("a.db"), d.open("b.db"));
    from.execute_batch(TABLE)?;
    let (t, u) = (traced(&mut from)?, asked(&mut from, Authorization::Deny)?);
    let v = traced(&mut to)?;
    {
        let b = Backup::new(&from, &mut to)?;
        b.step(1)?;
        b.step(-1)?;
    }
    assert_eq!((take(&t), take(&u), take(&v)), (vec![], vec![], vec![]));
    assert_eq!(int(&to, "SELECT count(*) FROM t"), 3);
    Ok(())
}

#[test]
fn the_busy_timeout_pragma_is_seen_once() -> Result<()> {
    let d = Dir::new("pragma");
    let mut c = d.open("t.db");
    let t = traced(&mut c)?;
    c.execute_batch("PRAGMA busy_timeout = 1234")?;
    assert_eq!(take(&t), ["PRAGMA busy_timeout = 1234", "end"]);
    assert_eq!(int(&c, "PRAGMA busy_timeout"), 1234);
    assert_eq!(take(&t), ["PRAGMA busy_timeout", "end"]);
    let u = asked(&mut c, Authorization::Allow)?;
    assert_eq!(int(&c, "PRAGMA busy_timeout = 77"), 77);
    assert_eq!(take(&u), [r#"busy_timeout Some("77")"#]);
    assert_eq!(int(&c, "PRAGMA busy_timeout"), 77);
    assert_eq!(take(&u), ["busy_timeout None"]);
    // refused, or left out: the timeout stays
    asked(&mut c, Authorization::Deny)?;
    let e = c.execute_batch("PRAGMA busy_timeout = 5").unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::AuthorizationForStatementDenied));
    asked(&mut c, Authorization::Ignore)?;
    c.execute_batch("PRAGMA busy_timeout = 6")?;
    assert!(matches!(c.query_row("PRAGMA busy_timeout", [], |_| Ok(())), Err(Error::QueryReturnedNoRows)));
    c.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    assert_eq!(int(&c, "PRAGMA busy_timeout"), 77);
    Ok(())
}

/// A blob that a ROLLBACK has left open: the library counts it as a write,
/// and commits nothing while it is one.
#[test]
fn a_write_beside_a_blob_that_was_rolled_back() -> Result<()> {
    let d = Dir::new("left");
    let (a, b) = (d.open("t.db"), d.open("t.db"));
    a.execute_batch(TABLE)?;
    b.execute_batch("BEGIN")?;
    let blob = b.blob_open(MAIN_DB, "t", "x", 1, false)?;
    b.execute_batch("ROLLBACK")?;
    a.execute_batch(READ)?;
    assert_eq!(b.execute("INSERT INTO log VALUES (1)", [])?, 1);
    assert!(b.is_autocommit());
    a.execute_batch("COMMIT")?;
    assert_eq!(int(&a, "SELECT count(*) FROM log"), 0);
    blob.close()?;
    assert!(b.is_autocommit());
    assert_eq!((int(&a, "SELECT count(*) FROM log"), int(&b, "SELECT count(*) FROM log")), (1, 1));
    Ok(())
}

/// A statement that names the busy timeout's pragma, or only seems to, calls
/// its functions once (ox-sqlite issue 117).
#[test]
fn what_names_the_busy_timeout_runs_once() -> Result<()> {
    let d = Dir::new("names");
    let (mut c, mut other) = (d.open("t.db"), d.open("t.db"));
    c.execute_batch(TABLE)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let k = calls.clone();
    c.busy_timeout(Duration::from_secs(5))?;
    c.create_scalar_function("f", 0, FunctionFlags::SQLITE_UTF8, move |_| {
        k.fetch_add(1, SeqCst);
        Ok(1)
    })?;
    for handler in [false, true] {
        if handler {
            c.busy_handler(Some(|_| false))?;
        }
        let timeout = if handler { 0 } else { 5000 };
        for (sql, n) in [
            ("SELECT f() * timeout FROM pragma_busy_timeout", timeout),
            ("SELECT f() * timeout FROM \"PRAGMA_busy_timeout\", t", timeout),
            ("SELECT f(), 'pragma busy_timeout'", 1),
            ("SELECT f(), 'pragma_busy_timeout'", 1),
            ("SELECT f(), 'pragma wal_checkpoint'", 1),
            ("SELECT f() -- PRAGMA busy_timeout", 1),
            ("/* PRAGMA busy_timeout = 7 */ SELECT f()", 1),
        ] {
            assert_eq!((int(&c, sql), calls.swap(0, SeqCst)), (n, 1), "{sql}");
        }
        // (at each of its rows)
        let mut s = c.prepare("SELECT timeout FROM pragma_busy_timeout, t")?;
        assert_eq!(s.query_map([], |r| r.get::<_, i64>(0))?.collect::<Result<Vec<_>>>()?, [timeout; 3]);
        // (the pragma itself, each time it is run)
        let mut s = c.prepare("/* a */ PRAGMA main . [busy_timeout] -- b")?;
        for n in 1..4 {
            assert_eq!(s.query_row([], |r| r.get::<_, i64>(0))?, timeout);
            assert_eq!(s.get_status(StatementStatus::Run), n);
        }
    }
    // a write is not run again as it waits for a reader
    c.busy_timeout(Duration::from_secs(20))?;
    for sql in ["CREATE TABLE u AS SELECT f() a, 'pragma busy_timeout' b", "CREATE TABLE w AS SELECT f() a -- PRAGMA wal_checkpoint"] {
        other.execute_batch("BEGIN; SELECT count(*) FROM t")?;
        std::thread::scope(|s| {
            let other = &mut other;
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                other.execute_batch("COMMIT").unwrap();
            });
            c.execute_batch(sql)
        })?;
        assert_eq!(calls.swap(0, SeqCst), 1, "{sql}");
    }
    Ok(())
}

/// A query that reads the timeout from its table waits for its lock with the
/// instance free, and then reads the connection's.
#[test]
fn a_query_of_the_busy_timeout_waits_for_its_lock() -> Result<()> {
    let d = Dir::new("table");
    let (a, b) = (d.open("t.db"), d.open("t.db"));
    a.execute_batch(TABLE)?;
    b.busy_timeout(Duration::from_secs(5))?;
    let mut s = b.prepare("SELECT timeout + count(*) FROM pragma_busy_timeout, t")?;
    a.execute_batch("BEGIN EXCLUSIVE; DELETE FROM t WHERE id = 1")?;
    let n = std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            a.execute_batch("COMMIT").unwrap();
        });
        s.query_row([], |r| r.get::<_, i64>(0))
    })?;
    assert_eq!(n, 5002);
    assert_eq!(s.get_status(StatementStatus::Run), 1);
    Ok(())
}

/// An SQL function's name is the authorizer's second argument, with no first.
#[test]
fn the_authorizer_is_asked_about_functions() -> Result<()> {
    let mut c = Connection::open_in_memory()?;
    let seen = Seen::default();
    let s = seen.clone();
    c.authorizer(Some(move |x: AuthContext<'_>| match x.action {
        AuthAction::Function { function_name } => {
            s.lock().unwrap().push(function_name.to_string());
            if function_name == "upper" { Authorization::Deny } else { Authorization::Allow }
        }
        AuthAction::Unknown { code, .. } => panic!("action {code}"),
        _ => Authorization::Allow,
    }))?;
    assert_eq!(int(&c, "SELECT abs(-3)"), 3);
    let e = c.query_row("SELECT upper('a')", [], |_| Ok(())).unwrap_err();
    assert!(e.to_string().contains("not authorized to use function: upper"), "{e}");
    assert_eq!(take(&seen), ["abs", "upper"]);
    Ok(())
}

/// A wait for a shared cache's table that would never end: `SQLITE_LOCKED`.
#[cfg(feature = "unlock_notify")]
#[test]
fn a_shared_caches_deadlock_is_told() -> Result<()> {
    let open = || Connection::open("file:ox-sqlite-unseen-deadlock?mode=memory&cache=shared");
    let (a, b) = (open()?, open()?);
    a.execute_batch("CREATE TABLE t(x); CREATE TABLE u(x); INSERT INTO t VALUES (1); INSERT INTO u VALUES (1); BEGIN; SELECT * FROM t")?;
    b.execute_batch("BEGIN; SELECT * FROM u")?;
    let waits = std::thread::spawn(move || {
        let r = a.execute("INSERT INTO u VALUES (2)", []);
        (a, r)
    });
    let e = loop {
        // (a waits, or will)
        std::thread::sleep(std::time::Duration::from_millis(50));
        match b.execute("INSERT INTO t VALUES (2)", []) {
            Err(e) => break e,
            Ok(_) => panic!("t is read"),
        }
    };
    assert_eq!(e.sqlite_error().map(|e| e.extended_code.get()), Some(6), "{e}");
    assert_eq!(e.to_string(), "database table is locked");
    b.execute_batch("ROLLBACK")?;
    let (a, r) = waits.join().unwrap();
    assert_eq!(r, Ok(1));
    a.execute_batch("COMMIT")
}
