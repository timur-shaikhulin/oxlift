//! One process per database file (D40, D50) and one instance per
//! file in a process (D46): another process is refused while a file is
//! open here; the connections of one file share its instance and take
//! turns; a memory database has an instance of its own; a read-only
//! connection on a file the process can write is read-write under the
//! query-only switch, so it never gives up the process's hold on the file.
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::{Connection, ErrorCode, OpenFlags, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ox-sqlite-excl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Run in another process by `probe`: opens the file and reads it.
#[test]
fn child_probe() {
    let Ok(path) = std::env::var("OX_SQLITE_EXCL_PROBE") else {
        return;
    };
    let r = Connection::open(&path).and_then(|db| {
        db.busy_timeout(Duration::ZERO)?;
        db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
    });
    match r {
        Ok(n) => println!("PROBE ok {n}"),
        Err(e) => println!("PROBE err {:?}", e.sqlite_error_code()),
    }
}

/// What another process gets when it reads `path` ("ok N" or "err CODE").
fn probe(path: &Path) -> String {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child_probe", "--exact", "--nocapture", "--test-threads=1"])
        .env("OX_SQLITE_EXCL_PROBE", path)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.lines().find_map(|l| l.split_once("PROBE ").map(|(_, a)| a.trim().to_owned())).unwrap_or_else(|| format!("no answer: {text}"))
}

/// What another process gets once `path` is closed here: `probe`, again
/// while it is refused, for up to five seconds. (A process spawned by a
/// test running beside this one holds a copy of every open file between its
/// fork and its exec; the file's lock lasts until that copy is gone.)
fn probe_released(path: &Path) -> String {
    let start = std::time::Instant::now();
    loop {
        let r = probe(path);
        if r != "err Some(DatabaseBusy)" || start.elapsed() > Duration::from_secs(5) {
            return r;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn another_process_is_refused_while_the_file_is_open() -> Result<()> {
    let d = dir("process");
    for mode in ["WAL", "DELETE"] {
        let path = d.join(format!("{mode}.db"));
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
        assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode}");
        drop(db);
        assert_eq!(probe_released(&path), "ok 2", "{mode}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_connection_keeps_the_hold() -> Result<()> {
    // Read-only at the library's level, its own lock on the file would
    // release the process's (unix-excl) in rollback mode.
    let d = dir("ro-hold");
    let path = d.join("rollback.db");
    let rw = Connection::open(&path)?;
    rw.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(ro.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    assert_eq!(rw.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    assert_eq!(probe(&path), "err Some(DatabaseBusy)");
    drop((ro, rw));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_connection_first_on_a_wal_file() -> Result<()> {
    // Read-only at the library's level and first, it would map the -shm
    // file, which the safe engine cannot.
    let d = dir("ro-first");
    let path = d.join("wal.db");
    {
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    }
    let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(ro.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    let rw = Connection::open(&path)?;
    rw.execute("INSERT INTO t VALUES (2)", [])?;
    assert_eq!(ro.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 2);
    assert_eq!(probe(&path), "err Some(DatabaseBusy)");
    drop((rw, ro));
    assert_eq!(probe_released(&path), "ok 2");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_connection_cannot_write() -> Result<()> {
    let d = dir("ro-write");
    let path = d.join("ro.db");
    Connection::open(&path)?.execute_batch("CREATE TABLE t(x)")?;
    let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert!(ro.is_readonly("main")?);
    let e = ro.execute("INSERT INTO t VALUES (1)", []).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::ReadOnly), "{e}");
    // the switch that keeps it from writing stays on
    assert!(ro.execute_batch("PRAGMA query_only = 0").is_err());
    assert!(ro.execute_batch("PRAGMA main.QUERY_ONLY(false)").is_err());
    assert!(ro.execute("INSERT INTO t VALUES (1)", []).is_err());
    // with an authorizer of the user's too
    let mut ro = ro;
    ro.authorizer(Some(|_: ::ox_rusqlite::hooks::AuthContext<'_>| ::ox_rusqlite::hooks::Authorization::Allow))?;
    assert!(ro.execute_batch("PRAGMA query_only = 0").is_err());
    assert!(ro.execute("INSERT INTO t VALUES (1)", []).is_err());
    assert_eq!(ro.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 0);
    // a read-write connection writes
    let rw = Connection::open(&path)?;
    assert!(!rw.is_readonly("main")?);
    rw.execute("INSERT INTO t VALUES (1)", [])?;
    drop((ro, rw));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_file_it_cannot_write_is_opened_read_only() -> Result<()> {
    let d = dir("ro-perm");
    let path = d.join("perm.db");
    Connection::open(&path)?.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    let mut perm = std::fs::metadata(&path).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&path, perm.clone()).unwrap();
    if std::fs::OpenOptions::new().write(true).open(&path).is_err() {
        // (not as a user who may write any file)
        let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert!(ro.is_readonly("main")?);
        assert_eq!(ro.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    }
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(&path, perm).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn connections_of_a_file_share_its_instance() -> Result<()> {
    let d = dir("share");
    let path = d.join("share.db");
    let a = Connection::open(&path)?;
    let b = Connection::open(&path)?;
    let m = Connection::open_in_memory()?;
    // a memory database has an instance of its own: both held at once
    {
        let _ga = a.capi();
        let _gm = m.capi();
    }
    // the same file's: holding one, the other is refused on this thread
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ga = a.capi();
        let _gb = b.capi();
    }));
    assert!(r.is_err());
    // and both still work
    a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    assert_eq!(b.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    drop((a, b, m));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_shared_memory_database_by_name() -> Result<()> {
    let name = format!("file:ox-excl-{}?mode=memory&cache=shared", std::process::id());
    let a = Connection::open(&name)?;
    let b = Connection::open(&name)?;
    a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (7)")?;
    assert_eq!(b.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0))?, 7);
    // and a plain memory database is its own
    let c = Connection::open_in_memory()?;
    assert!(c.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0)).is_err());
    Ok(())
}

#[test]
fn a_pool_on_threads() -> Result<()> {
    let d = dir("pool");
    let path = d.join("pool.db");
    {
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(k, n)")?;
    }
    let threads: Vec<_> = (0..8)
        .map(|k| {
            let path = path.clone();
            std::thread::spawn(move || -> Result<()> {
                let db = Connection::open(&path)?;
                let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                for n in 0..20 {
                    db.execute("INSERT INTO t VALUES (?1, ?2)", (k, n))?;
                    let c: i64 = ro.query_row("SELECT count(*) FROM t WHERE k = ?1", [k], |r| r.get(0))?;
                    assert_eq!(c, n + 1);
                }
                Ok(())
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap()?;
    }
    let db = Connection::open(&path)?;
    assert_eq!(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 160);
    assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_callback_using_another_connection_of_its_file_fails_and_does_not_hang() -> Result<()> {
    let d = dir("callback");
    let path = d.join("cb.db");
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    let b = std::sync::Mutex::new(Connection::open(&path)?);
    a.create_scalar_function("other", 0, ::ox_rusqlite::functions::FunctionFlags::default(), move |_| {
        let b = b.lock().unwrap();
        b.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
    })?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = a.query_row("SELECT other()", [], |r| r.get::<_, i64>(0));
        tx.send(r.is_err()).unwrap();
    });
    assert!(rx.recv_timeout(Duration::from_secs(60)).expect("no answer: the callback waited for itself"));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_waiting_connection_lets_the_holder_go_on() -> Result<()> {
    // One connection holds a write transaction across calls on one thread;
    // another of the same file writes on another thread with a busy
    // timeout: it waits with the instance free, so the first commits and
    // the second finishes then, not at its timeout (D46).
    let d = dir("busy");
    let path = d.join("busy.db");
    let a = Connection::open(&path)?;
    a.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    a.execute_batch("CREATE TABLE t(x)")?;
    a.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (1)")?;
    let p = path.clone();
    let start = std::time::Instant::now();
    let other = std::thread::spawn(move || -> Result<Duration> {
        let b = Connection::open(&p)?;
        b.busy_timeout(Duration::from_secs(30))?;
        b.execute("INSERT INTO t VALUES (2)", [])?;
        Ok(start.elapsed())
    });
    std::thread::sleep(Duration::from_millis(300));
    a.execute_batch("INSERT INTO t VALUES (3); COMMIT")?;
    let waited = other.join().unwrap()?;
    assert!(waited < Duration::from_secs(10), "waited {waited:?}");
    assert_eq!(a.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    // with no busy timeout, the answer is at once
    let c = Connection::open(&path)?;
    c.busy_timeout(Duration::ZERO)?;
    a.execute_batch("BEGIN IMMEDIATE")?;
    let e = c.execute("INSERT INTO t VALUES (4)", []).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    a.execute_batch("ROLLBACK")?;
    // and a busy handler is called with the count of waits
    let mut c = c;
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let k = calls.clone();
    c.busy_handler(Some(move |n: i32| {
        k.store(n + 1, std::sync::atomic::Ordering::Relaxed);
        n < 3
    }))?;
    a.execute_batch("BEGIN IMMEDIATE")?;
    assert!(c.execute("INSERT INTO t VALUES (4)", []).is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 4);
    a.execute_batch("ROLLBACK")?;
    drop((a, c));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Runs `f` on another thread while `holder` has the transaction that
/// `begin` starts, which commits after 300 ms: what `f` gives. It must have
/// waited for the commit, and not for the end of its timeout.
fn while_held<T: Send + 'static>(holder: &Connection, begin: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    holder.execute_batch(begin).unwrap();
    let start = std::time::Instant::now();
    let other = std::thread::spawn(move || (f(), start.elapsed()));
    std::thread::sleep(Duration::from_millis(300));
    holder.execute_batch("COMMIT").unwrap();
    let (r, waited) = other.join().unwrap();
    assert!(waited >= Duration::from_millis(250) && waited < Duration::from_secs(10), "waited {waited:?}");
    r
}

fn busy_timeout_of(db: &Connection) -> i64 {
    db.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap()
}

#[test]
fn the_busy_timeout_pragma_is_the_connections_timeout() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    assert_eq!(busy_timeout_of(&db), 5000);
    db.busy_timeout(Duration::from_millis(1234))?;
    assert_eq!(busy_timeout_of(&db), 1234);
    assert_eq!(db.query_row("SELECT timeout FROM pragma_busy_timeout", [], |r| r.get::<_, i64>(0))?, 1234);
    // set by SQL, in each of its forms: it gives the new value
    assert_eq!(db.query_row("PRAGMA busy_timeout = 777", [], |r| r.get::<_, i64>(0))?, 777);
    assert_eq!(busy_timeout_of(&db), 777);
    db.execute_batch("SELECT 1; /* a */ pragma main.\"BUSY_TIMEOUT\"(888); SELECT 2")?;
    assert_eq!(busy_timeout_of(&db), 888);
    db.pragma_update(None, "busy_timeout", 999)?;
    assert_eq!(busy_timeout_of(&db), 999);
    db.execute_batch("PRAGMA busy_timeout = -5")?;
    assert_eq!(busy_timeout_of(&db), 0);
    // preparing it is enough, as in SQLite
    drop(db.prepare("PRAGMA busy_timeout = 66")?);
    assert_eq!(busy_timeout_of(&db), 66);
    // a statement used again reads, or sets, again
    {
        let mut read = db.prepare("PRAGMA busy_timeout")?;
        let mut set = db.prepare_cached("PRAGMA busy_timeout = 100")?;
        assert_eq!(read.query_row([], |r| r.get::<_, i64>(0))?, 100);
        db.busy_timeout(Duration::from_millis(200))?;
        assert_eq!(read.query_row([], |r| r.get::<_, i64>(0))?, 200);
        assert_eq!(set.query_row([], |r| r.get::<_, i64>(0))?, 100);
        assert_eq!(busy_timeout_of(&db), 100);
    }
    // a handler reads as 0, and stays when it is read; setting 0 removes it
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let d = dir("pragma-handler");
    let holder = Connection::open(d.join("h.db"))?;
    holder.execute_batch("CREATE TABLE t(x); BEGIN IMMEDIATE")?;
    db = Connection::open(d.join("h.db"))?;
    let k = calls.clone();
    db.busy_handler(Some(move |_| {
        k.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        false
    }))?;
    assert_eq!(busy_timeout_of(&db), 0);
    assert!(db.execute("INSERT INTO t VALUES (1)", []).is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    db.execute_batch("PRAGMA busy_timeout = 0")?;
    assert!(db.execute("INSERT INTO t VALUES (1)", []).is_err());
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    // a timeout set by SQL ends
    db.execute_batch("PRAGMA busy_timeout = 200")?;
    let start = std::time::Instant::now();
    let e = db.execute("INSERT INTO t VALUES (1)", []).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    assert!(start.elapsed() >= Duration::from_millis(200));
    drop((db, holder));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_timeout_set_by_sql_waits_with_the_instance_free() -> Result<()> {
    let d = dir("pragma-wait");
    for (n, mode) in ["WAL", "DELETE"].into_iter().enumerate() {
        let path = d.join(format!("{mode}.db"));
        let a = Connection::open(&path)?;
        a.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        a.execute_batch("CREATE TABLE t(x)")?;
        let b = Connection::open(&path)?;
        b.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 30000; PRAGMA synchronous = NORMAL")?;
        if n == 0 {
            assert_eq!(busy_timeout_of(&b), 30000);
        }
        while_held(&a, "BEGIN IMMEDIATE; INSERT INTO t VALUES (1)", move || b.execute("INSERT INTO t VALUES (2)", []))?;
        assert_eq!(a.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 2);
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn every_call_waits_for_a_lock() -> Result<()> {
    let d = dir("calls");
    let path = d.join("calls.db");
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(k INTEGER PRIMARY KEY, b BLOB); INSERT INTO t VALUES (1, x'0102')")?;
    let exclusive = "BEGIN EXCLUSIVE";
    let open = |p: &Path| {
        let c = Connection::open(p).unwrap();
        c.busy_timeout(Duration::from_secs(30)).unwrap();
        c
    };
    let b = open(&path);
    assert_eq!(while_held(&a, exclusive, move || b.blob_open("main", "t", "b", 1, true).map(|b| b.len()))?, 2);
    let b = open(&path);
    assert!(while_held(&a, exclusive, move || b.column_exists(None, "t", "b"))?);
    let b = open(&path);
    assert!(while_held(&a, exclusive, move || b.column_metadata(None, "t", "k"))?.3);
    let mut b = open(&path);
    assert!(while_held(&a, exclusive, move || b.serialize("main").map(|d| d.len()))? > 0);
    // a backup, its source locked, then its destination
    let b = open(&path);
    let to = d.join("copy.db");
    let copy = to.clone();
    while_held(&a, exclusive, move || b.backup("main", copy, None::<fn(::ox_rusqlite::backup::Progress)>))?;
    let copy = Connection::open(&to)?;
    assert_eq!(copy.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    let b = open(&path);
    b.execute_batch("INSERT INTO t VALUES (2, NULL)")?;
    while_held(&copy, exclusive, move || b.backup("main", to, None::<fn(::ox_rusqlite::backup::Progress)>))?;
    assert_eq!(copy.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 2);
    drop((a, copy));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_checkpoint_waits_for_a_reader() -> Result<()> {
    use ::ox_rusqlite::wal::CheckpointMode;
    let d = dir("checkpoint");
    let path = d.join("wal.db");
    let r = Connection::open(&path)?;
    r.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    r.execute_batch("CREATE TABLE t(x)")?;
    let reading = "BEGIN; SELECT count(*) FROM t";
    let writer = |timeout| {
        let w = Connection::open(&path).unwrap();
        w.busy_timeout(timeout).unwrap();
        w
    };
    let long = Duration::from_secs(30);
    let pragma = |w: &Connection, sql: &str| w.query_row(sql, [], |r| r.get::<_, i64>(0));
    for sql in ["PRAGMA wal_checkpoint(TRUNCATE)", "PRAGMA main.wal_checkpoint = RESTART", "PRAGMA wal_checkpoint(FULL)"] {
        let w = writer(long);
        let busy = while_held(&r, reading, move || {
            w.execute("INSERT INTO t VALUES (1)", [])?;
            pragma(&w, sql)
        })?;
        assert_eq!(busy, 0, "{sql}");
    }
    let w = writer(long);
    while_held(&r, reading, move || {
        w.execute("INSERT INTO t VALUES (1)", [])?;
        w.wal_checkpoint_v2(None::<&str>, CheckpointMode::TRUNCATE)
    })?;
    // the time up: a row that says so, or an error
    r.execute_batch(reading)?;
    let w = writer(Duration::from_millis(100));
    w.execute("INSERT INTO t VALUES (1)", [])?;
    let start = std::time::Instant::now();
    assert_eq!(pragma(&w, "PRAGMA wal_checkpoint(TRUNCATE)")?, 1);
    assert!(start.elapsed() >= Duration::from_millis(100));
    let e = w.wal_checkpoint_v2(None::<&str>, CheckpointMode::TRUNCATE).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    // one that does not wait
    assert_eq!(pragma(&w, "PRAGMA wal_checkpoint")?, 0);
    r.execute_batch("COMMIT")?;
    drop((r, w));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_write_that_gives_rows_is_not_lost_to_a_reader() -> Result<()> {
    // It commits when it ends, which in a rollback journal has to wait for
    // the readers: the library rolls back what it cannot commit.
    let d = dir("returning");
    let path = d.join("r.db");
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b BLOB); INSERT INTO t VALUES (1, x'0102')")?;
    let reading = "BEGIN; SELECT count(*) FROM t";
    let count = |sql: &str| a.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    let b = Connection::open(&path)?;
    assert_eq!(while_held(&a, reading, move || b.query_row("INSERT INTO t(b) VALUES (x'03') RETURNING a", [], |r| r.get::<_, i64>(0)))?, 2);
    assert_eq!(count("SELECT count(*) FROM t"), 2);
    // each row once
    let b = Connection::open(&path)?;
    let rows = while_held(&a, reading, move || {
        let mut s = b.prepare("INSERT INTO t(a) VALUES (?1), (?1 + 1) RETURNING a, b")?;
        s.query_map([10], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)))?.collect::<Result<Vec<_>>>()
    })?;
    assert_eq!(rows, [(10, None), (11, None)]);
    assert_eq!(count("SELECT count(*) FROM t"), 4);
    // executed, it is an error as in rusqlite, and still written
    let b = Connection::open(&path)?;
    assert!(while_held(&a, reading, move || b.execute("DELETE FROM t WHERE a >= 10 RETURNING a", [])).is_err());
    assert_eq!(count("SELECT count(*) FROM t"), 2);
    // a statement kept in the cache, again; and some rows not read
    let b = Connection::open(&path)?;
    for n in [20, 30] {
        let mut s = b.prepare_cached("INSERT INTO t(a) VALUES (?1), (?1 + 1) RETURNING a")?;
        assert_eq!(s.query_row([n], |r| r.get::<_, i64>(0))?, n);
    }
    assert_eq!(count("SELECT count(*) FROM t WHERE a >= 20"), 4);
    // in a transaction it is stepped row by row, and rolls back with it
    b.execute_batch("BEGIN")?;
    b.query_row("INSERT INTO t(a) VALUES (40) RETURNING a", [], |_| Ok(()))?;
    assert!(!b.is_autocommit());
    b.execute_batch("ROLLBACK")?;
    assert_eq!(count("SELECT count(*) FROM t WHERE a = 40"), 0);
    // the time up: the row, then the error
    a.execute_batch(reading)?;
    b.busy_timeout(Duration::from_millis(50))?;
    {
        let mut s = b.prepare("INSERT INTO t(a) VALUES (50) RETURNING a")?;
        let mut rows = s.query([])?;
        assert_eq!(rows.next()?.unwrap().get::<_, i64>(0)?, 50);
        let e = rows.next().map(|_| ()).unwrap_err();
        assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{e}");
        assert!(e.to_string().contains("locked"), "{e}");
    }
    a.execute_batch("COMMIT")?;
    assert_eq!(count("SELECT count(*) FROM t WHERE a = 50"), 0);
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn closing_a_written_blob_waits_for_a_reader() -> Result<()> {
    let d = dir("blob-close");
    let path = d.join("b.db");
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b BLOB); INSERT INTO t VALUES (1, x'0102'), (2, x'0304')")?;
    let reading = "BEGIN; SELECT count(*) FROM t";
    let blob = |n: i64| a.query_row("SELECT hex(b) FROM t WHERE a = ?1", [n], |r| r.get::<_, String>(0)).unwrap();
    let b = Connection::open(&path)?;
    while_held(&a, reading, move || {
        let mut blob = b.blob_open("main", "t", "b", 1, false)?;
        blob.write_at(&[9, 9], 0)?;
        blob.close()?;
        assert!(b.is_autocommit());
        Ok::<_, ::ox_rusqlite::Error>(())
    })?;
    assert_eq!(blob(1), "0909");
    // two at once commit with the last
    let b = Connection::open(&path)?;
    while_held(&a, reading, move || {
        let mut x = b.blob_open("main", "t", "b", 1, false)?;
        let mut y = b.blob_open("main", "t", "b", 2, false)?;
        x.write_at(&[7, 7], 0)?;
        y.write_at(&[8, 8], 0)?;
        x.close()?;
        y.close()
    })?;
    assert_eq!((blob(1), blob(2)), ("0707".to_owned(), "0808".to_owned()));
    // the time up: an error, nothing written, and no transaction left open
    let b = Connection::open(&path)?;
    b.busy_timeout(Duration::from_millis(50))?;
    a.execute_batch(reading)?;
    let mut x = b.blob_open("main", "t", "b", 1, false)?;
    x.write_at(&[1, 1], 0)?;
    let e = x.close().unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{e}");
    assert!(b.is_autocommit());
    a.execute_batch("COMMIT")?;
    assert_eq!(blob(1), "0707");
    // in a transaction, it is the transaction that commits
    b.execute_batch("BEGIN")?;
    let mut x = b.blob_open("main", "t", "b", 1, false)?;
    x.write_at(&[1, 1], 0)?;
    x.close()?;
    assert!(!b.is_autocommit());
    b.execute_batch("ROLLBACK")?;
    assert_eq!(blob(1), "0707");
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
