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
