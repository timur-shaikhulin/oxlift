//! One process per database file (D40, D50) and one instance per
//! file in a process (D46): another process is refused while a file is
//! open here; the connections of one file share its instance and take
//! turns; a memory database has an instance of its own; a read-only
//! connection is SQLite's own, which cannot write the file and never gives
//! up the process's hold on it.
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
    // It takes and releases locks of its own on the file, which must not
    // release the process's (unix-excl).
    let d = dir("ro-hold");
    for mode in ["WAL", "DELETE"] {
        let path = d.join(format!("{mode}.db"));
        let rw = Connection::open(&path)?;
        rw.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        rw.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert_eq!(count(&ro)?, 1);
        assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode}");
        assert_eq!(count(&rw)?, 1);
        assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode}");
        drop(ro);
        assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode}");
        rw.execute("INSERT INTO t VALUES (2)", [])?;
        drop(rw);
        assert_eq!(probe_released(&path), "ok 2", "{mode}");
        // the read-only one first, in a transaction when the other writes
        let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert_eq!(count(&ro)?, 2);
        let rw = Connection::open(&path)?;
        rw.execute("INSERT INTO t VALUES (3)", [])?;
        assert_eq!(count(&ro)?, 3);
        assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode}");
        drop(ro);
        assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode}");
        drop(rw);
        assert_eq!(probe_released(&path), "ok 3", "{mode}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_uri_keeps_the_hold() -> Result<()> {
    // `mode=ro`, a connection's or an attached database's: its unlock after
    // a read must not let another process in (ox-sqlite issue 59).
    let d = dir("ro-uri-hold");
    for mode in ["DELETE", "WAL"] {
        let path = d.join(format!("{mode}.db"));
        let p = path.display().to_string().replace('\\', "/");
        let uri = format!("file:{}{p}?mode=ro", if p.starts_with('/') { "" } else { "/" });
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        for attached in [true, false] {
            let ro = Connection::open(if attached { ":memory:" } else { &uri })?;
            if attached {
                db.execute("ATTACH ?1 AS r", [&uri])?;
                assert_eq!(db.query_row("SELECT count(*) FROM r.t", [], |r| r.get::<_, i64>(0))?, 1);
                db.execute_batch("DETACH r")?;
            } else {
                assert_eq!(count(&ro)?, 1);
            }
            assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode} {attached}");
            db.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (2)")?;
            assert_eq!(probe(&path), "err Some(DatabaseBusy)", "{mode} {attached}, writing");
            db.execute_batch("COMMIT; DELETE FROM t WHERE x = 2")?;
        }
        drop(db);
        assert_eq!(probe_released(&path), "ok 1", "{mode}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_connection_first_on_a_wal_file() -> Result<()> {
    // It is the one that makes the -shm file, which the safe engine has in
    // its own memory: another process is refused while it is open.
    let d = dir("ro-first");
    let path = d.join("wal.db");
    {
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    }
    let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(ro.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    assert_eq!(probe(&path), "err Some(DatabaseBusy)");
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
    // whatever the query-only switch says, which is the user's
    assert_eq!(ro.query_row("PRAGMA query_only", [], |r| r.get::<_, i64>(0))?, 0);
    ro.execute_batch("PRAGMA query_only = 1; PRAGMA query_only = 0")?;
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

/// The rows of the table `t`.
fn count(db: &Connection) -> Result<i64> {
    db.query_row("SELECT count(*) FROM t", [], |r| r.get(0))
}

/// `path` with one of SQLite's suffixes.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

/// The library's result code of an error (0: none).
fn code<T>(r: Result<T>) -> i32 {
    r.err().map_or(0, |e| e.sqlite_error().map_or(-1, |e| e.extended_code))
}

#[test]
fn a_read_only_connection_never_changes_the_file() -> Result<()> {
    let d = dir("ro-unchanged");
    for mode in ["wal", "delete"] {
        let path = d.join(format!("{mode}.db"));
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
        drop(db);
        let before = std::fs::read(&path).unwrap();
        for sql in ["PRAGMA user_version = 7", "PRAGMA application_id = 7", "CREATE TABLE u(x)", "VACUUM", "DELETE FROM t"] {
            let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            assert_eq!(code(ro.execute_batch(sql)), 8, "{mode} {sql}");
        }
        for to in ["wal", "delete", "truncate", "memory", "off"] {
            // (the original's answers: READONLY into WAL, IOERR_LOCK out of it)
            let want = if to == "wal" { 8 } else { 3850 };
            let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let r = ro.query_row(&format!("PRAGMA journal_mode = {to}"), [], |r| r.get::<_, String>(0));
            if (mode == "wal") != (to == "wal") {
                assert_eq!(code(r), want, "{mode} to {to}");
            }
            assert_eq!(count(&ro)?, 2);
        }
        // a backup into it
        let from = Connection::open_in_memory()?;
        from.execute_batch("CREATE TABLE other(y)")?;
        let mut ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        assert_eq!(code(::ox_rusqlite::backup::Backup::new(&from, &mut ro).and_then(|b| b.step(-1))), 8, "{mode}");
        drop(ro);
        assert!(before == std::fs::read(&path).unwrap(), "{mode}: the file has changed");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_connection_leaves_a_crashed_file_as_it_is() -> Result<()> {
    let d = dir("ro-crashed");
    let (live, hot) = (d.join("live.db"), d.join("hot.db"));
    let w = Connection::open(&live)?;
    w.execute_batch(
        "PRAGMA page_size = 1024; CREATE TABLE t(b);
         WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n < 500)
         INSERT INTO t SELECT CAST(printf('%0500d', n) AS BLOB) FROM c;
         PRAGMA cache_size = 10; BEGIN; UPDATE t SET b = zeroblob(500);",
    )?;
    std::fs::copy(&live, &hot).unwrap();
    std::fs::copy(beside(&live, "-journal"), beside(&hot, "-journal")).unwrap();
    drop(w);
    let before = std::fs::read(&hot).unwrap();
    let ro = Connection::open_with_flags(&hot, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(code(count(&ro)), 776); // SQLITE_READONLY_ROLLBACK
    drop(ro);
    assert!(before == std::fs::read(&hot).unwrap() && beside(&hot, "-journal").exists());

    // a log not yet in the file: read, and not put there
    let (live, left) = (d.join("wal.db"), d.join("left.db"));
    let w = Connection::open(&live)?;
    w.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    w.execute_batch("PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
    std::fs::copy(&live, &left).unwrap();
    std::fs::copy(beside(&live, "-wal"), beside(&left, "-wal")).unwrap();
    drop(w);
    let before = (std::fs::read(&left).unwrap(), std::fs::read(beside(&left, "-wal")).unwrap());
    let ro = Connection::open_with_flags(&left, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(count(&ro)?, 2);
    drop(ro);
    assert!(before == (std::fs::read(&left).unwrap(), std::fs::read(beside(&left, "-wal")).unwrap()));
    assert_eq!(count(&Connection::open(&left)?)?, 2);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_read_only_connection_does_what_changes_no_file() -> Result<()> {
    let d = dir("ro-may");
    for mode in ["wal", "delete"] {
        let path = d.join(format!("{mode}.db"));
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
        drop(db);
        let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        ro.execute_batch("CREATE TEMP TABLE tt(x); INSERT INTO tt SELECT x FROM t; INSERT INTO tt VALUES (3)")?;
        assert_eq!(ro.query_row("SELECT count(*) FROM tt", [], |r| r.get::<_, i64>(0))?, 3);
        let copy = d.join(format!("{mode}-copy.db"));
        ro.execute("VACUUM INTO ?1", [copy.to_str().unwrap()])?;
        assert_eq!(count(&Connection::open(&copy)?)?, 2);
        ro.execute_batch("BEGIN IMMEDIATE; SELECT * FROM t; COMMIT")?;
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_wal_file_is_read_however_it_is_opened() -> Result<()> {
    let d = dir("ro-wal-ways");
    let uri = |p: &Path, how: &str| {
        let p = p.display().to_string().replace('\\', "/");
        format!("file:{}{p}?{how}", if p.starts_with('/') { "" } else { "/" })
    };
    for how in ["mode=ro", "vfs=unix", "vfs=unix&mode=ro", "immutable=1"] {
        // written out in full, then with a log and no -shm
        for log in [false, true] {
            let path = d.join(format!("{}{log}.db", how.replace(['=', '&'], "-")));
            let live = d.join("live.db");
            let w = Connection::open(&live)?;
            w.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
            w.execute_batch("PRAGMA wal_autocheckpoint = 0; DROP TABLE IF EXISTS t; CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
            w.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
            if log {
                w.execute("INSERT INTO t VALUES (3)", [])?;
                std::fs::copy(beside(&live, "-wal"), beside(&path, "-wal")).unwrap();
            }
            std::fs::copy(&live, &path).unwrap();
            drop(w);
            // (immutable: the log is not looked at)
            let rows = if log && how != "immutable=1" { 3 } else { 2 };
            let db = Connection::open(uri(&path, how))?;
            assert_eq!(count(&db)?, rows, "{how} {log}");
            if how == "vfs=unix" {
                db.execute("INSERT INTO t VALUES (4)", [])?;
                assert_eq!(count(&Connection::open(uri(&path, how))?)?, rows + 1);
                assert_eq!(probe(&path), "err Some(DatabaseBusy)");
                drop(db);
                assert_eq!(probe_released(&path), format!("ok {}", rows + 1));
            } else {
                assert_eq!(code(db.execute("INSERT INTO t VALUES (4)", [])), 8, "{how}");
                // attached to a database one can write (of another instance:
                // the file must be free)
                drop(db);
                let other = Connection::open_in_memory()?;
                other.execute("ATTACH ?1 AS r", [uri(&path, how)])?;
                assert_eq!(other.query_row("SELECT count(*) FROM r.t", [], |r| r.get::<_, i64>(0))?, rows, "{how} {log}");
            }
        }
    }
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
        // and opened to be written
        let rw = Connection::open(&path)?;
        assert!(rw.is_readonly("main")?);
        assert_eq!(count(&rw)?, 1);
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
fn a_write_that_waits_for_a_reader_runs_once() -> Result<()> {
    use ::ox_rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use ::ox_rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::sync::mpsc::channel;
    let d = dir("once");
    let path = d.join("o.db");
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(x, n)")?;
    let mut b = Connection::open(&path)?;
    b.execute_batch("INSERT INTO t VALUES (0, 0), (0, 0)")?;
    let (event, events) = channel();
    let e = event.clone();
    b.create_scalar_function("f", 0, Default::default(), move |_| Ok(e.send("function").is_ok()))?;
    let e = event.clone();
    b.update_hook(Some(move |_, _: &str, _: &str, _| e.send("update").unwrap()))?;
    let e = event.clone();
    b.commit_hook(Some(move || e.send("commit").is_err()))?;
    let e = event.clone();
    b.rollback_hook(Some(move || e.send("rollback").unwrap()))?;
    let e = event.clone();
    b.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(move |_: TraceEvent<'_>| e.send("statement").unwrap()))?;
    b.authorizer(Some(move |c: AuthContext<'_>| {
        if matches!(c.action, AuthAction::Transaction { .. }) {
            event.send("transaction").unwrap();
        }
        Authorization::Allow
    }))?;
    // it asks here each time it would wait
    let ((ask, asked), (answer, answered)) = (channel(), channel());
    b.busy_handler(Some(move |n: i32| ask.send(n).is_ok() && answered.recv().unwrap_or(false)))?;
    a.execute_batch("BEGIN; SELECT count(*) FROM t")?;
    let h = std::thread::spawn(move || b.execute("INSERT INTO t VALUES (f(), changes())", []));
    let c = Connection::open(&path)?;
    c.busy_timeout(Duration::ZERO)?;
    for n in 0..3 {
        assert_eq!(asked.recv().unwrap(), n);
        // no new reader comes in, and the old one cannot write any more
        assert_eq!(code(count(&c)), 5);
        assert!(a.execute("DELETE FROM t", []).is_err());
        if n == 2 {
            a.execute_batch("COMMIT")?;
        }
        answer.send(true).unwrap();
    }
    assert_eq!(h.join().unwrap()?, 1);
    assert_eq!(events.iter().collect::<Vec<_>>(), ["statement", "function", "update", "commit"]);
    assert_eq!(c.query_row("SELECT max(n) FROM t", [], |r| r.get::<_, i64>(0))?, 2);
    drop((a, c));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_write_that_waits_for_a_reader_ends_as_without_one() -> Result<()> {
    use std::sync::{Arc, atomic::{AtomicI32, Ordering::SeqCst}};
    let d = dir("ends");
    let path = d.join("e.db");
    let a = Connection::open(&path)?;
    a.execute_batch(
        "CREATE TABLE t(x UNIQUE); INSERT INTO t VALUES (1); CREATE TABLE l(x);
         CREATE TABLE p(x INTEGER PRIMARY KEY); CREATE TABLE c(x REFERENCES p DEFERRABLE INITIALLY DEFERRED);
         CREATE VIEW v AS SELECT x FROM t;
         CREATE TRIGGER v1 INSTEAD OF INSERT ON v BEGIN INSERT INTO l VALUES (new.x); SELECT RAISE(FAIL, 'no') WHERE new.x = 1; END",
    )?;
    let mut b = Connection::open(&path)?;
    b.execute_batch("PRAGMA foreign_keys = ON")?;
    let [calls, waits, rollbacks] = [(); 3].map(|()| Arc::new(AtomicI32::new(0)));
    let n = calls.clone();
    b.create_scalar_function("f", 1, Default::default(), move |c| {
        n.fetch_add(1, SeqCst);
        c.get::<i64>(0)
    })?;
    let n = rollbacks.clone();
    b.rollback_hook(Some(move || drop(n.fetch_add(1, SeqCst))))?;
    let reading = "BEGIN; SELECT count(*) FROM t";
    let rows = "SELECT (SELECT group_concat(x) FROM t) || ' ' || (SELECT count(*) FROM l) || ' ' || (SELECT count(*) FROM c)";
    // what it gives, how often it waits when it may three times, and the
    // rows of t, l and c when the reader ends instead
    for (sql, result, waited, after) in [
        ("INSERT INTO t VALUES (f(2))", 0, 3, "1,2 0 0"),
        ("UPDATE t SET x = f(3) WHERE x = 2", 0, 3, "1,3 0 0"),
        // (a change undone has nothing to wait for)
        ("INSERT INTO t VALUES (f(4)), (1)", 2067, 0, ""),
        ("INSERT OR ROLLBACK INTO t VALUES (f(4)), (1)", 2067, 0, ""),
        ("INSERT INTO c VALUES (f(9))", 787, 0, ""),
        // (and one that is not, has)
        ("INSERT OR FAIL INTO t VALUES (f(4)), (1), (5)", 2067, 3, "1,3,4 0 0"),
        ("INSERT INTO v VALUES (f(1))", 1811, 3, "1,3,4 1 0"),
        ("/* it */ VACUUM", 0, 3, "1,3,4 1 0"),
    ] {
        let before = a.query_row(rows, [], |r| r.get::<_, String>(0))?;
        for n in [&calls, &waits, &rollbacks] {
            n.store(0, SeqCst);
        }
        let once = i32::from(sql.contains("f("));
        a.execute_batch(reading)?;
        let n = waits.clone();
        b.busy_handler(Some(move |_: i32| n.fetch_add(1, SeqCst) < 2))?;
        assert_eq!(code(b.execute(sql, [])), if waited > 0 { 5 } else { result }, "{sql}");
        assert_eq!([&calls, &waits, &rollbacks].map(|n| n.load(SeqCst)), [once, waited, once], "{sql}");
        assert!(b.is_autocommit(), "{sql}");
        a.execute_batch("COMMIT")?;
        assert_eq!(a.query_row(rows, [], |r| r.get::<_, String>(0))?, before, "{sql}");
        if waited == 0 {
            continue;
        }
        calls.store(0, SeqCst);
        a.execute_batch(reading)?;
        let (ask, asked) = std::sync::mpsc::channel();
        b.busy_handler(Some(move |_: i32| {
            std::thread::sleep(Duration::from_millis(1));
            ask.send(()).is_ok()
        }))?;
        let h = std::thread::spawn(move || (code(b.execute(sql, [])), b));
        asked.recv().unwrap();
        a.execute_batch("COMMIT")?;
        let r;
        (r, b) = h.join().unwrap();
        assert_eq!((r, calls.load(SeqCst)), (result, once), "{sql}");
        assert_eq!(a.query_row(rows, [], |r| r.get::<_, String>(0))?, after, "{sql}");
    }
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

#[test]
fn a_shared_memory_database_however_it_is_named() -> Result<()> {
    let plain = OpenFlags::default();
    let shared = plain | OpenFlags::SQLITE_OPEN_SHARED_CACHE;
    let id = std::process::id();
    let both = |one: &str, two: &str, flags: OpenFlags| -> Result<bool> {
        let name = |s: &str| format!("file:{}", s.replace('@', &format!("ox-names-{id}")));
        let a = Connection::open_with_flags(name(one), flags)?;
        a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (7)")?;
        let b = Connection::open_with_flags(name(two), flags)?;
        Ok(b.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0)).is_ok_and(|x| x == 7))
    };
    for (one, two, flags) in [
        ("/@1?vfs=memdb", "/@1?vfs=memdb", plain),
        ("@2?mode=memory", "@2?mode=memory", shared),
        ("@3?mode=memory&cache=shared", "@3?cache=shared&mode=memory", plain),
        ("@4?mode=memory&cache=shared", "@4?mode=memory", shared),
        ("@5?mode=memory&cache=shared", "@%35?mode=memory&%63ache=sh%61red#x", plain),
        ("//localhost/@6?mode=memory&cache=shared", "/@6?mode=memory&cache=shared", plain),
    ] {
        assert!(both(one, two, flags)?, "{one} {two}");
    }
    for (one, two, flags) in [
        ("@7?mode=memory", "@7?mode=memory", plain),
        ("@8?mode=memory&cache=private", "@8?mode=memory&cache=private", shared),
        ("@9?mode=memory&cache=shared", "@9x?mode=memory&cache=shared", plain),
        ("/@10?vfs=memdb", "/@10?mode=memory&cache=shared", plain),
    ] {
        assert!(!both(one, two, flags)?, "{one} {two}");
    }
    // the VFS by its argument
    let name = format!("/ox-names-{id}");
    let a = Connection::open_with_flags_and_vfs(&name, plain, "memdb")?;
    a.execute_batch("CREATE TABLE t(x)")?;
    let b = Connection::open(format!("file:{name}?vfs=memdb"))?;
    b.execute("INSERT INTO t VALUES (1)", [])?;
    assert_eq!(a.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf_8_is_no_path() -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let d = dir("bytes");
    let path = d.join(std::ffi::OsStr::from_bytes(b"n\xff.db"));
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(x)")?;
    assert!(path.exists());
    assert_eq!(a.path(), None);
    let b = Connection::open(d.join("n\u{fffd}.db"))?;
    assert!(b.path().is_some_and(|p| Path::new(p).exists()));
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
