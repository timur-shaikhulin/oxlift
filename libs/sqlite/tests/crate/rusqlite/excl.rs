//! One process per database file (D40, D50) and one instance of the
//! library per connection: another process is refused while a file is
//! open here; connections that share a memory database or a cache share an
//! instance and take turns; a read-only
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

/// So is one that may only read the index: it is told that the file is in
/// use, not of an I/O error (ox-sqlite issue 170).
#[test]
fn another_process_that_cannot_write_is_refused_as_busy() -> Result<()> {
    let d = dir("process-ro");
    let path = d.join("a.db");
    let db = Connection::open_with_flags_and_vfs(&path, OpenFlags::default(), "unix")?;
    db.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
    let read_only = PathBuf::from(uri(&path) + "&readonly_shm=1");
    for n in 2..4 {
        assert_eq!(probe(&read_only), "err Some(DatabaseBusy)");
        assert_eq!(count(&db)?, n);
        db.execute("INSERT INTO t VALUES (3)", [])?;
    }
    drop(db);
    assert_eq!(probe_released(&path), "ok 4");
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
    r.err().map_or(0, |e| e.sqlite_error().map_or(-1, |e| e.extended_code.get()))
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

/// Where the journal of a database is now: on Linux, while the database is
/// used, its name is a folder that keeps other programs out, and the journal is
/// in that, if there is one.
#[cfg(any(not(windows), feature = "byte_range_locks"))]
fn journal_of(db: &std::path::Path) -> std::path::PathBuf {
    let at = std::path::PathBuf::from(format!("{}-journal", db.display()));
    match std::fs::read_dir(&at) {
        Ok(mut all) => all.next().map_or(at.join("none"), |e| e.unwrap().path()),
        Err(_) => at,
    }
}

// (Windows lets nobody copy a file that is locked whole)
#[cfg(any(not(windows), feature = "byte_range_locks"))]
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
    std::fs::copy(journal_of(&live), beside(&hot, "-journal")).unwrap();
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

// (Windows lets nobody copy a file that is locked whole)
#[cfg(any(not(windows), feature = "byte_range_locks"))]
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
        // made writable meanwhile, it can be written by who opens it now
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&path, perm.clone()).unwrap();
        let new = Connection::open(&path)?;
        assert_eq!(count(&new)?, 1);
        new.execute("INSERT INTO t VALUES (2)", [])?;
        for c in [&ro, &rw, &new] {
            assert_eq!(count(c)?, 2);
        }
    }
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(&path, perm).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A WAL file in use is attached where its index may only be read (ox-sqlite
/// issue 114): the files lost their write permission, or `readonly_shm`.
#[test]
fn a_wal_file_in_use_is_read_by_who_cannot_write_its_index() -> Result<()> {
    let d = dir("ro-shm");
    for how in ["vfs=unix-excl", "readonly_shm=1"] {
        let path = d.join(format!("{}.db", how.replace('=', "-")));
        let a = Connection::open(&path)?;
        a.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
        let files = ["", "-wal", "-shm"].map(|s| beside(&path, s));
        let writable = |on: bool| {
            for f in &files {
                let mut perm = std::fs::metadata(f).unwrap().permissions();
                perm.set_readonly(!on);
                std::fs::set_permissions(f, perm).unwrap();
            }
        };
        let lost = how != "readonly_shm=1";
        if lost {
            // (a user who may write any file writes these too)
            writable(false);
        }
        let b = Connection::open_in_memory()?;
        let uri = uri(&path).replace("vfs=unix", how);
        let attached = b.execute("ATTACH ?1 AS x", [uri]);
        if lost {
            writable(true);
        }
        attached?;
        let read = || b.query_row("SELECT count(*) FROM x.t", [], |r| r.get::<_, i64>(0));
        assert_eq!(read()?, 2, "{how}");
        // it sees what the other one writes, and keeps its snapshot
        a.execute("INSERT INTO t VALUES (3)", [])?;
        b.execute_batch("BEGIN")?;
        assert_eq!(read()?, 3, "{how}");
        a.execute_batch("INSERT INTO t VALUES (4); PRAGMA wal_checkpoint; INSERT INTO t VALUES (5)")?;
        assert_eq!(read()?, 3, "{how}");
        b.execute_batch("COMMIT")?;
        assert_eq!(read()?, 5, "{how}");
        // the log begins again, and goes on without the one that wrote it
        a.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        a.execute("INSERT INTO t VALUES (6)", [])?;
        assert_eq!(read()?, 6, "{how}");
        drop(a);
        assert_eq!(read()?, 6, "{how}");
        Connection::open(&path)?.execute("INSERT INTO t VALUES (7)", [])?;
        assert_eq!(read()?, 7, "{how}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn connections_that_share_nothing_have_an_instance_each() -> Result<()> {
    let d = dir("share");
    let path = d.join("share.db");
    let shared = sharing(&path);
    let memory = format!("file:/ox-excl-held-{}?vfs=memdb", std::process::id());
    let both = |a: &Connection, b: &Connection| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ga = a.capi();
            let _gb = b.capi();
        }))
        .is_ok()
    };
    let a = Connection::open(&path)?;
    a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    assert!(both(&a, &Connection::open_in_memory()?));
    // the same file's: both held at once, but where they share a cache
    // (holding one, the other is refused on this thread)
    let b = Connection::open(&path)?;
    assert!(both(&a, &b));
    let (c, e) = (Connection::open(&shared)?, Connection::open(&shared)?);
    assert!(both(&a, &c) && !both(&c, &e));
    let (m, n) = (Connection::open(&memory)?, Connection::open(&memory)?);
    assert!(!both(&m, &n));
    // and all still work
    m.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    for x in [&a, &b, &c, &e, &m, &n] {
        assert_eq!(count(x)?, 1);
    }
    drop((a, b, c, e, m, n));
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
fn a_callback_uses_another_connection_and_does_not_hang() -> Result<()> {
    let d = dir("callback");
    let path = d.join("cb.db");
    // (one that shares its instance would wait for itself: it fails)
    let shared = PathBuf::from(format!("file:/ox-excl-callback-{}?vfs=memdb", std::process::id()));
    for (path, works) in [(path, true), (shared, false)] {
        let a = Connection::open(&path)?;
        a.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        let b = std::sync::Mutex::new(Connection::open(&path)?);
        a.create_scalar_function("other", 0, ::ox_rusqlite::functions::FunctionFlags::default(), move |_| {
            let b = b.lock().unwrap();
            b.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))
        })?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let r = a.query_row("SELECT other() FROM t", [], |r| r.get::<_, i64>(0));
            tx.send(r.ok()).unwrap();
        });
        let r = rx.recv_timeout(Duration::from_secs(60)).expect("no answer: the callback waited for itself");
        assert_eq!(r, works.then_some(1));
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// What opens `path` with a shared cache.
fn sharing(path: &Path) -> PathBuf {
    uri(path).replace("vfs=unix", "cache=shared").into()
}

/// A WAL database with one row, and a connection to it that keeps a
/// prepared statement.
fn wal_with_kept(path: &Path) -> Result<Connection> {
    let c = Connection::open(path)?;
    c.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS t(x); DELETE FROM t; INSERT INTO t VALUES (1)")?;
    c.prepare_cached("SELECT x FROM t")?.query_row([], |r| r.get::<_, i64>(0))?;
    Ok(c)
}

#[test]
fn a_closure_dropped_by_the_library_closes_the_connection_it_owns() -> Result<()> {
    // The library drops it in the middle of a call, of the same instance where
    // they share a cache (ox-sqlite issue 135).
    use ::ox_rusqlite::functions::FunctionFlags;
    let d = dir("owned");
    for (how, shared) in ["close", "drop", "replace", "remove"].into_iter().flat_map(|how| [(how, false), (how, true)]) {
        let path = d.join(format!("{how}-{shared}.db"));
        let wal_with_kept = |path: &Path| if shared { wal_with_kept(&sharing(path)) } else { wal_with_kept(path) };
        let mut outer = Some(Connection::open(if shared { sharing(&path) } else { path.clone() })?);
        let a = outer.as_ref().unwrap();
        // (one that owns another in the same way)
        let (inner, innermost) = (wal_with_kept(&path)?, wal_with_kept(&path)?);
        inner.create_scalar_function("f", 0, FunctionFlags::default(), move |_| Ok(innermost.path().is_some()))?;
        let beside = Connection::open(&path)?;
        let own = std::sync::Arc::new(());
        let held = std::sync::Arc::downgrade(&own);
        a.create_scalar_function("f", 0, FunctionFlags::default(), move |_| {
            let _own = &own;
            Ok(inner.path().is_some())
        })?;
        assert!(a.query_row("SELECT f()", [], |r| r.get::<_, bool>(0))?);
        match how {
            "replace" => a.create_scalar_function("f", 0, FunctionFlags::default(), |_| Ok(7))?,
            "remove" => a.remove_function("f", 0)?,
            "close" => outer.take().unwrap().close().map_err(|(_, e)| e)?,
            _ => outer = None,
        }
        assert!(held.upgrade().is_none(), "{how}");
        // the others go on, and those two are closed: the last of the others
        // is the last of the file, and removes the log
        assert_eq!(count(&beside)?, 1, "{how}");
        beside.execute("INSERT INTO t VALUES (2)", [])?;
        drop((beside, outer));
        assert!(!beside_exists(&path, "-wal"), "{how}");
        assert_eq!(probe_released(&path), "ok 2", "{how}");
    }
    // the inner one is the last of its file
    let path = d.join("last.db");
    let (a, inner) = (Connection::open(&path)?, wal_with_kept(&path)?);
    a.create_scalar_function("f", 0, FunctionFlags::default(), move |_| Ok(inner.path().is_some()))?;
    assert!(beside_exists(&path, "-wal"));
    drop(a);
    assert!(!beside_exists(&path, "-wal"));
    assert_eq!(probe_released(&path), "ok 1");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Whether the file `path` with one of SQLite's suffixes is there.
fn beside_exists(path: &Path, suffix: &str) -> bool {
    beside(path, suffix).exists()
}

#[test]
fn a_connection_closed_in_a_callback_is_closed() -> Result<()> {
    use ::ox_rusqlite::functions::FunctionFlags;
    let d = dir("closed-in-callback");
    for shared in [false, true] {
        let path = d.join(format!("{shared}.db"));
        let wal_with_kept = |path: &Path| if shared { wal_with_kept(&sharing(path)) } else { wal_with_kept(path) };
        let a = wal_with_kept(&path)?;
        let given = std::sync::Arc::new(std::sync::Mutex::new(None));
        let g = given.clone();
        a.create_scalar_function("f", 1, FunctionFlags::default(), move |ctx| {
            let c: Connection = g.lock().unwrap().take().unwrap();
            match ctx.get::<i64>(0)? {
                0 => drop(c),
                1 => c.close().map_err(|(_, e)| e)?,
                // (an error, as every call here where they share an instance: the
                // connection is dropped as the panic goes out)
                _ => return count(&c),
            }
            Ok(0)
        })?;
        for way in 0..3 {
            *given.lock().unwrap() = Some(wal_with_kept(&path)?);
            let r = a.query_row("SELECT f(?)", [way], |r| r.get::<_, i64>(0));
            assert_eq!(r.is_ok(), way < 2 || !shared, "{way}: {r:?}");
            assert_eq!(count(&a)?, 1);
        }
        drop(a);
        assert!(!beside_exists(&path, "-wal"));
        assert_eq!(probe_released(&path), "ok 1");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_waiting_thread_gets_its_turn() -> Result<()> {
    // Beside threads that call without a pause, a call waits for a few of
    // theirs, not for hundreds, where they share an instance (ox-sqlite issue
    // 138). Counted, not timed.
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    let path = format!("file:/ox-excl-turns-{}?vfs=memdb", std::process::id());
    let c = Connection::open(&path)?;
    c.execute_batch("CREATE TABLE t(x)")?;
    let (calls, stop) = (AtomicU64::new(0), AtomicBool::new(false));
    let waited = std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| {
                let c = Connection::open(&path).unwrap();
                let mut q = c.prepare("WITH RECURSIVE i(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM i WHERE x < 3000) SELECT count(*) FROM i").unwrap();
                while !stop.load(SeqCst) {
                    q.query_row([], |r| r.get::<_, i64>(0)).unwrap();
                    calls.fetch_add(1, SeqCst);
                }
            });
        }
        while calls.load(SeqCst) < 10 {
            std::thread::yield_now();
        }
        let waits: Vec<u64> = (0..50)
            .map(|_| {
                let before = calls.load(SeqCst);
                assert!(c.is_autocommit());
                let waited = calls.load(SeqCst) - before;
                std::thread::sleep(Duration::from_millis(1));
                waited
            })
            .collect();
        stop.store(true, SeqCst);
        waits
    });
    // (some 3 for each, in the middle)
    assert!(waited.iter().sum::<u64>() < 50 * 20, "{waited:?}");
    Ok(())
}

#[test]
fn a_waiting_connection_lets_the_holder_go_on() -> Result<()> {
    // One connection holds a write transaction across calls on one thread;
    // another of the same file writes on another thread with a busy
    // timeout: the first commits and the second finishes then, not at its
    // timeout.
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
fn a_timeout_set_by_sql_waits_for_the_holder() -> Result<()> {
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
    b.rollback_hook(Some(move || { n.fetch_add(1, SeqCst); }))?;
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

#[test]
fn a_file_attached_and_open_in_two_instances() -> Result<()> {
    // One connection's main file is another's attached one: their instances
    // lock it as two processes do, and in WAL mode share its index (D31).
    let d = dir("attach");
    for mode in ["WAL", "DELETE"] {
        let count = |c: &Connection, t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0));
        let (pa, pb) = (d.join(format!("a-{mode}.db")), d.join(format!("b-{mode}.db")));
        let make = |p: &Path| -> Result<Connection> {
            let c = Connection::open(p)?;
            c.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
            c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2), (3)")?;
            Ok(c)
        };
        let (a, b) = (make(&pa)?, make(&pb)?);
        // attached while it is open, then opened again while it is attached
        b.execute("ATTACH ?1 AS x", [pa.to_str().unwrap()])?;
        assert_eq!(count(&b, "x.t")?, 3, "{mode}");
        b.execute("INSERT INTO x.t VALUES (4)", [])?;
        a.execute("INSERT INTO t VALUES (5)", [])?;
        assert_eq!((count(&a, "t")?, count(&b, "x.t")?), (5, 5), "{mode}");
        drop(a);
        let a = Connection::open(&pa)?;
        a.execute("INSERT INTO t VALUES (6)", [])?;
        assert_eq!((count(&a, "t")?, count(&b, "x.t")?), (6, 6), "{mode}");
        // a memory database's connection attaches both
        let m = Connection::open_in_memory()?;
        m.execute("ATTACH ?1 AS x", [pa.to_str().unwrap()])?;
        m.execute("ATTACH ?1 AS y", [pb.to_str().unwrap()])?;
        assert_eq!(count(&m, "x.t JOIN y.t USING (x)")?, 3, "{mode}");
        drop(m);
        // a write transaction on it is waited for, with the instances free
        while_held(&a, "BEGIN IMMEDIATE; INSERT INTO t VALUES (7)", move || b.execute("INSERT INTO x.t VALUES (8)", []))?;
        assert_eq!(count(&a, "t")?, 8, "{mode}");
        // only attached, the file is kept from another process too
        drop(a);
        let b = Connection::open(&pb)?;
        b.execute("ATTACH ?1 AS x", [pa.to_str().unwrap()])?;
        assert_eq!(count(&b, "x.t")?, 8);
        assert_eq!(probe(&pa), "err Some(DatabaseBusy)", "{mode}");
        b.execute_batch("DETACH x")?;
        assert_eq!(probe_released(&pa), "ok 8", "{mode}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_wal_read_in_one_instance_and_written_in_another() -> Result<()> {
    let d = dir("attach-wal");
    let pa = d.join("a.db");
    let a = Connection::open(&pa)?;
    a.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    a.execute_batch("PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(x)")?;
    let b = Connection::open(d.join("b.db"))?;
    b.busy_timeout(Duration::ZERO)?;
    b.execute("ATTACH ?1 AS x", [pa.to_str().unwrap()])?;
    b.execute_batch("PRAGMA wal_autocheckpoint = 0")?;
    let count = |c: &Connection, t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0));
    let checkpoint = |c: &Connection, sql: &str| c.query_row(sql, [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)));
    // more frames than one part of the index has, from both sides
    let fill = |t: &str| {
        format!("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000) INSERT INTO {t} SELECT zeroblob(3000) FROM n")
    };
    a.execute(&fill("t"), [])?;
    b.execute(&fill("x.t"), [])?;
    assert_eq!((count(&a, "t")?, count(&b, "x.t")?), (6000, 6000));
    // a reader keeps its snapshot, and the checkpoint from its frames
    a.execute_batch("BEGIN")?;
    assert_eq!(count(&a, "t")?, 6000);
    b.execute("INSERT INTO x.t VALUES (1)", [])?;
    assert_eq!((count(&a, "t")?, count(&b, "x.t")?), (6000, 6001));
    assert_eq!(checkpoint(&b, "PRAGMA x.wal_checkpoint(TRUNCATE)")?.0, 1);
    assert_eq!(count(&a, "t")?, 6000);
    let e = a.execute("INSERT INTO t VALUES (2)", []).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy)); // its snapshot is old
    a.execute_batch("COMMIT")?;
    assert_eq!(count(&a, "t")?, 6001);
    // the WAL starts again, and both go on
    assert_eq!(checkpoint(&b, "PRAGMA x.wal_checkpoint(TRUNCATE)")?, (0, 0));
    a.execute("INSERT INTO t VALUES (2)", [])?;
    b.execute("INSERT INTO x.t VALUES (3)", [])?;
    assert_eq!((count(&a, "t")?, count(&b, "x.t")?), (6003, 6003));
    assert_eq!(b.query_row("PRAGMA x.integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn threads_that_own_and_attach_one_file() -> Result<()> {
    let d = dir("attach-pool");
    for mode in ["WAL", "DELETE"] {
        let path = d.join(format!("{mode}.db"));
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(k, n)")?;
        drop(db);
        let threads: Vec<_> = (0..6)
            .map(|k| {
                let (path, own) = (path.clone(), d.join(format!("{mode}-{k}.db")));
                std::thread::spawn(move || -> Result<()> {
                    let (db, t) = if k % 2 == 0 {
                        (Connection::open(&path)?, "main.t")
                    } else {
                        let db = Connection::open(own)?;
                        db.execute("ATTACH ?1 AS x", [path.to_str().unwrap()])?;
                        (db, "x.t")
                    };
                    db.busy_timeout(Duration::from_secs(60))?;
                    for n in 0..30 {
                        db.execute(&format!("INSERT INTO {t} VALUES (?1, ?2)"), (k, n))?;
                        let c: i64 = db.query_row(&format!("SELECT count(*) FROM {t} WHERE k = ?1"), [k], |r| r.get(0))?;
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
        assert_eq!(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 180);
        assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The name by which a connection opens a file by the `unix` VFS.
fn uri(p: &Path) -> String {
    let p = p.display().to_string().replace('\\', "/");
    format!("file:{}{p}?vfs=unix", if p.starts_with('/') { "" } else { "/" })
}

#[test]
fn a_file_opened_by_the_unix_vfs_is_shared_with_other_processes() -> Result<()> {
    // By `vfs=unix` a file has SQLite's own locks and nothing more, unless it
    // is in WAL mode, whose index is this process's memory (D50).
    let d = dir("unix-vfs");
    let count = |c: &Connection, t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0));
    let busy = "err Some(DatabaseBusy)";
    for mode in ["DELETE", "WAL"] {
        for by in ["uri", "argument", "attach"] {
            let path = d.join(format!("{mode}-{by}.db"));
            let make = Connection::open(&path)?;
            make.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
            make.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
            drop(make);
            let db = match by {
                "uri" => Connection::open(uri(&path))?,
                "argument" => Connection::open_with_flags_and_vfs(&path, OpenFlags::default(), "unix")?,
                _ => {
                    let db = Connection::open_in_memory()?;
                    db.execute("ATTACH ?1 AS x", [uri(&path)])?;
                    db
                }
            };
            let t = if by == "attach" { "x.t" } else { "main.t" };
            let shared = |n: i64| if mode == "WAL" { busy.to_owned() } else { format!("ok {n}") };
            assert_eq!(count(&db, t)?, 1);
            db.execute(&format!("INSERT INTO {t} VALUES (2)"), [])?;
            assert_eq!(probe(&path), shared(2), "{mode} {by}");
            // (another process that shares it too reads until the writer needs
            // the file for itself; without `byte_range_locks` a lock is the whole file's)
            if cfg!(all(target_os = "linux", feature = "byte_range_locks")) {
                db.execute_batch(&format!("BEGIN; INSERT INTO {t} VALUES (3)"))?;
                assert_eq!(probe(Path::new(&uri(&path))), shared(2), "{mode} {by}");
                assert_eq!(probe(&path), busy, "{mode} {by}"); // (it would keep the file)
                db.execute_batch("ROLLBACK; BEGIN EXCLUSIVE")?;
                assert_eq!(probe(Path::new(&uri(&path))), busy, "{mode} {by}");
                db.execute_batch("COMMIT")?;
                assert_eq!(probe(&path), shared(2), "{mode} {by}");
            }
            // opened by the default VFS too: it is this process's then, until
            // that connection is closed
            for other in ["main", "attached"] {
                let plain = if other == "main" { Connection::open(&path)? } else { Connection::open_in_memory()? };
                if other == "attached" {
                    plain.execute("ATTACH ?1 AS x", [path.to_str().unwrap()])?;
                }
                assert_eq!(count(&plain, "t")?, 2);
                assert_eq!(probe(&path), busy, "{mode} {by} {other}");
                assert_eq!(count(&db, t)?, 2);
                drop(plain);
                assert_eq!(probe(&path), shared(2), "{mode} {by} {other}");
            }
            drop(db);
            assert_eq!(probe_released(&path), "ok 2", "{mode} {by}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Run in another process by `a_refused_connection_leaves_nothing_behind`:
/// reads a file that it shares, and writes it when it is told to.
#[test]
fn child_reader() {
    let Ok(path) = std::env::var("OX_SQLITE_EXCL_READER") else {
        return;
    };
    let db = Connection::open(path).unwrap();
    db.busy_timeout(Duration::ZERO).unwrap();
    db.execute_batch("BEGIN; SELECT count(*) FROM t").unwrap();
    println!("READER reads");
    std::io::stdin().read_line(&mut String::new()).unwrap();
    db.execute_batch("COMMIT").unwrap();
    println!("READER wrote {:?}", db.execute("INSERT INTO t VALUES (2)", []).map_err(|e| e.sqlite_error_code()));
}

/// Run in another process by `processes_that_share_a_file_lose_nothing`: two
/// threads, each with connections of its own, which are closed again after a
/// few rows. Says how many rows of each are committed.
#[test]
fn child_writer() {
    let Ok(arg) = std::env::var("OX_SQLITE_EXCL_WRITER") else {
        return;
    };
    let (process, path) = arg.split_once(' ').unwrap();
    let process: u64 = process.parse().unwrap();
    let end = std::time::Instant::now() + writers_time();
    let writer = move |id: u64, path: &str| {
        let mut x = (id + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut rnd = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) % n
        };
        let mut rows = 0i64;
        // (what else than a wait for the other ones goes wrong is an error)
        let waits = |r: Result<()>| match r {
            Err(e) if matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)) => false,
            r => r.map(|()| true).unwrap(),
        };
        // (each gets its turn, if only when the others have ended)
        let late = end + Duration::from_secs(60);
        while std::time::Instant::now() < if rows == 0 { late } else { end } {
            let mut few = || -> Result<()> {
                let db = Connection::open(path)?;
                db.busy_timeout(Duration::from_millis([0, 5, 2000][rnd(3) as usize]))?;
                for _ in 0..=rnd(4) {
                    let n: i64 = db.query_row("SELECT count(*) FROM t WHERE w = ?1", [id as i64], |r| r.get(0))?;
                    assert_eq!(n, rows, "rows of writer {id}");
                    db.execute("INSERT INTO t VALUES (?1, ?2, zeroblob(?3))", [id as i64, rows, rnd(3000) as i64])?;
                    rows += 1;
                }
                Ok(())
            };
            if !waits(few()) {
                std::thread::sleep(Duration::from_micros(rnd(500)));
            }
        }
        println!("WRITER {id} {rows}");
    };
    std::thread::scope(|s| {
        for t in 0..2 {
            s.spawn(move || writer(2 * process + t, path));
        }
    });
}

/// How long the processes write: `OX_SQLITE_EXCL_SECS`, or two seconds, in
/// each journal mode.
fn writers_time() -> Duration {
    Duration::from_secs(std::env::var("OX_SQLITE_EXCL_SECS").map_or(2, |s| s.parse().unwrap()))
}

#[test]
fn processes_that_share_a_file_lose_nothing() -> Result<()> {
    // Opened by `vfs=unix`, a database in WAL mode is one process's at a
    // time, until its connections are closed. Whoever closes the last one
    // copies the log into the database and removes it, which nobody else may
    // be in the middle of using.
    for mode in ["WAL", "DELETE"] {
        writers(mode)?;
    }
    Ok(())
}

fn writers(mode: &str) -> Result<()> {
    let d = dir(&format!("writers-{mode}"));
    let path = d.join("a.db");
    let db = Connection::open(&path)?;
    db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
    db.execute_batch("CREATE TABLE t(w, n, pad); CREATE INDEX i ON t(w, n)")?;
    drop(db);
    let children: Vec<_> = (0..2)
        .map(|process| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["child_writer", "--exact", "--nocapture", "--test-threads=1"])
                .env("OX_SQLITE_EXCL_WRITER", format!("{process} {}", uri(&path)))
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut said = Vec::new();
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{:?}", out.status);
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((_, l)) = l.split_once("WRITER ") {
                said.push(l.split(' ').map(|n| n.trim().parse().unwrap()).collect::<Vec<i64>>());
            }
        }
    }
    said.sort();
    let db = Connection::open(&path)?;
    assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
    println!("{mode}: rows of each writer: {said:?}");
    assert!(said.len() == 4 && said.iter().all(|w| w[1] > 0), "{mode} {said:?}");
    for w in said {
        let (n, last) = db.query_row("SELECT count(*), max(n) FROM t WHERE w = ?1", [w[0]], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)))?;
        assert_eq!((n, last.map_or(0, |n| n + 1)), (w[1], w[1]), "{mode} writer {}", w[0]);
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Closing the last connection, SQLite goes from reading the file to having it
/// alone, copies the log into it and removes that. Nobody else may have the
/// file in between: the log would be taken from under them. (With `byte_range_locks`
/// the locks of these handles are others than SQLite's.)
#[cfg(not(all(target_os = "linux", feature = "byte_range_locks")))]
#[test]
fn nobody_has_the_file_as_its_log_is_closed() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let d = dir("closing");
    let path = d.join("a.db");
    let make = Connection::open(&path)?;
    make.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    make.execute_batch("CREATE TABLE t(x)")?;
    drop(make);
    let (stop, had) = (AtomicBool::new(false), AtomicBool::new(false));
    let (closed, failed) = std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                let file = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
                while !stop.load(SeqCst) {
                    if file.try_lock().is_ok() {
                        // a log is there from when the file is read until it is
                        // copied and removed, with the file locked all the time
                        if beside(&path, "-wal").exists() {
                            had.store(true, SeqCst);
                        }
                        let _ = file.unlock();
                        // (nobody has it: time for the connection, which asks only
                        // now and then, to get it)
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    std::thread::yield_now();
                }
            });
        }
        let start = std::time::Instant::now();
        let (mut closed, mut failed) = (0, None);
        while start.elapsed() < Duration::from_secs(3) && !had.load(SeqCst) {
            let row = Connection::open(uri(&path)).and_then(|db| {
                db.busy_timeout(Duration::from_secs(5))?;
                db.execute("INSERT INTO t VALUES (1)", [])
            });
            closed += row.is_ok() as u32;
            failed = row.err().or(failed);
        }
        stop.store(true, SeqCst);
        (closed, failed)
    });
    assert!(!had.load(SeqCst), "the file was somebody else's while it had a log, after {closed} rows");
    assert!(closed > 0, "{failed:?}");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A connection that would keep the file is refused while another process reads
/// it, also beside one of this process that shares it and reads on; then it has
/// the file, and leaves the others reading when it is closed.
/// (On Linux and Windows without `byte_range_locks` who can write has the file
/// for itself.)
#[cfg(any(not(any(target_os = "linux", windows)), feature = "byte_range_locks"))]
#[test]
fn a_connection_that_would_keep_the_file_beside_other_readers() -> Result<()> {
    use std::io::{BufRead, Write};
    let d = dir("reads-on");
    let path = d.join("a.db");
    let make = Connection::open(&path)?;
    make.execute_batch(
        "CREATE TABLE t(x); WITH n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO t SELECT zeroblob(100) FROM n",
    )?;
    drop(make);
    let shares = Connection::open(uri(&path))?;
    shares.execute_batch("BEGIN")?;
    assert_eq!(count(&shares)?, 3000);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child_reader", "--exact", "--nocapture", "--test-threads=1"])
        .env("OX_SQLITE_EXCL_READER", uri(&path))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines().map(|l| l.unwrap());
    assert!(lines.any(|l| l.contains("READER reads")));
    let db = Connection::open(&path)?;
    db.busy_timeout(Duration::ZERO)?;
    for sql in ["BEGIN IMMEDIATE", "SELECT x FROM t"] {
        assert_eq!(code(db.execute_batch(sql)) & 0xff, 5, "{sql}");
        assert!(db.is_autocommit());
        assert_eq!(count(&shares)?, 3000);
    }
    child.stdin.take().unwrap().write_all(b"go\n").unwrap();
    assert!(child.wait().unwrap().success());
    // its next own read keeps the file from others, until it is closed: then
    // they read again, though a library of this process still does
    let apart = Connection::open_in_memory()?;
    apart.execute("ATTACH ?1 AS x", [uri(&path)])?;
    apart.execute_batch("BEGIN")?;
    assert_eq!(count(&apart)?, 3000);
    shares.execute_batch("COMMIT")?;
    assert_eq!(count(&db)?, 3000);
    assert_eq!(probe(Path::new(&uri(&path))), "err Some(DatabaseBusy)");
    drop((db, shares));
    assert_eq!(probe(Path::new(&uri(&path))), "ok 3000");
    assert_eq!(count(&apart)?, 3000);
    drop(apart);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_refused_connection_leaves_nothing_behind() -> Result<()> {
    // A connection that would keep the file and does not get it, because
    // another process reads it, is not in that one's way while it stays open.
    use std::io::{BufRead, Write};
    let d = dir("refused");
    for mode in ["DELETE", "WAL"] {
        let path = d.join(format!("{mode}.db"));
        let db = Connection::open(&path)?;
        db.pragma_update_and_check(None, "journal_mode", mode, |r| r.get::<_, String>(0))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        drop(db);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["child_reader", "--exact", "--nocapture", "--test-threads=1"])
            .env("OX_SQLITE_EXCL_READER", uri(&path))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines().map(|l| l.unwrap());
        let mut says = || lines.find_map(|l| l.split_once("READER ").map(|(_, a)| a.trim().to_owned())).unwrap_or_default();
        assert_eq!(says(), "reads", "{mode}");
        let (db, other) = (Connection::open(&path)?, Connection::open_in_memory()?);
        db.busy_timeout(Duration::ZERO)?;
        other.busy_timeout(Duration::ZERO)?;
        let refused = |r: Result<i64>| assert_eq!(r.unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{mode}");
        refused(count(&db));
        let attach = || other.execute("ATTACH ?1 AS x", [path.to_str().unwrap()]).map(|n| n as i64);
        refused(attach());
        refused(db.execute("INSERT INTO t VALUES (3)", []).map(|n| n as i64));
        child.stdin.take().unwrap().write_all(b"go\n").unwrap();
        assert_eq!(says(), "wrote Ok(1)", "{mode}");
        assert!(child.wait().unwrap().success());
        // nor in a third one's
        assert_eq!(probe(Path::new(&uri(&path))), "ok 2", "{mode}");
        // now it gets the file, and keeps it
        attach()?;
        assert_eq!((count(&db)?, count(&other)?), (2, 2), "{mode}");
        assert_eq!(probe(Path::new(&uri(&path))), "err Some(DatabaseBusy)", "{mode}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn what_is_committed_in_exclusive_locking_mode_is_everyones() -> Result<()> {
    // SQLite takes no locks on the WAL's index then: whichever way it leaves
    // the mode, the next connection finds what was committed in it.
    let d = dir("locking-mode");
    for way in ["read", "commit", "restart", "truncate", "refused", "journal", "vacuum", "detach", "close"] {
        let path = d.join(format!("{way}.db"));
        let attached = |own: &str| -> Result<Connection> {
            let c = Connection::open(d.join(format!("{way}-{own}.db")))?;
            c.busy_timeout(Duration::ZERO)?;
            c.execute("ATTACH ?1 AS x", [path.to_str().unwrap()])?;
            Ok(c)
        };
        let insert = |c: &Connection| c.execute("INSERT INTO x.t VALUES (1)", []);
        let mode = |c: &Connection, m: &str| c.query_row(&format!("PRAGMA x.locking_mode={m}"), [], |r| r.get::<_, String>(0));
        let a = attached("a")?;
        a.pragma_update_and_check(Some("x"), "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        a.execute_batch("PRAGMA x.wal_autocheckpoint=0; CREATE TABLE x.t(v); INSERT INTO x.t VALUES (0)")?;
        assert_eq!(mode(&a, "exclusive")?, "exclusive");
        for _ in 0..4 {
            insert(&a)?;
        }
        // (to attach a file is to read it)
        assert_eq!(attached("b").unwrap_err().sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{way}");
        let checkpoint = |how: &str| a.query_row(&format!("PRAGMA x.wal_checkpoint({how})"), [], |r| r.get::<_, i64>(0));
        match way {
            "restart" | "truncate" => {
                assert_eq!(checkpoint(way)?, 0, "{way}");
                insert(&a)?;
            }
            "vacuum" => a.execute_batch("VACUUM x; INSERT INTO x.t VALUES (1)")?,
            "journal" => {
                for m in ["delete", "wal"] {
                    assert_eq!(a.query_row(&format!("PRAGMA x.journal_mode={m}"), [], |r| r.get::<_, String>(0))?, m);
                }
                insert(&a)?;
            }
            _ => insert(&a).map(drop)?,
        }
        let mut a = Some(a);
        let c = a.as_ref().unwrap();
        match way {
            "detach" => c.execute_batch("DETACH x")?,
            "close" => a = None,
            // (a log begun in the mode has its index in the connection's own
            // memory, and SQLite keeps the mode until that is closed)
            "journal" => {
                assert_eq!((mode(c, "normal")?.as_str(), count(c)?), ("exclusive", 6));
                a = None;
            }
            _ => {
                assert_eq!(mode(c, "normal")?, "normal");
                match way {
                    // (the statement that would leave the mode fails)
                    "refused" => assert!(c.execute_batch("INSERT INTO x.t VALUES (1), (abs(-9223372036854775808))").is_err()),
                    "commit" => insert(c).map(drop)?,
                    _ => assert_eq!(count(c)?, 6),
                }
            }
        }
        let b = attached("b")?;
        let mut n = if way == "commit" { 7 } else { 6 };
        assert_eq!(count(&b)?, n, "{way}");
        insert(&b)?;
        n += 1;
        if let Some(a) = a.filter(|_| way != "detach") {
            assert_eq!(count(&a)?, n, "{way}");
            insert(&a)?;
            n += 1;
        }
        assert_eq!(count(&b)?, n, "{way}");
        assert_eq!(b.query_row("PRAGMA x.integrity_check", [], |r| r.get::<_, String>(0))?, "ok", "{way}");
        drop(b);
        assert_eq!(count(&Connection::open(&path)?)?, n, "{way}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// One file open in one instance and attached to others, which switch
/// `locking_mode` on and off, write, check point, vacuum, change the journal
/// mode, come and go at random, `steps` times from a seed: whatever one
/// reads is what was committed. In locking_mode=EXCLUSIVE SQLite changes the
/// WAL index with no lock on its file.
fn modes(d: &Path, seed: u64, steps: u32) -> Result<[u32; 10]> {
    type State = (i64, i64);
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut rnd = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 20) % n
    };
    let path = d.join(format!("modes{seed}.db"));
    let read = |c: &Connection| c.query_row("SELECT count(*), total(v) FROM t", [], |r| Ok((r.get(0)?, r.get::<_, f64>(1)? as i64)));
    let open = |i: usize| -> Result<Connection> {
        let c = Connection::open(if i == 0 { path.clone() } else { d.join(format!("own{seed}-{i}.db")) })?;
        c.busy_timeout(Duration::ZERO)?;
        if i > 0 {
            c.execute("ATTACH ?1 AS x", [path.to_str()])?;
        }
        Ok(c)
    };
    // a refusal is no fault; whatever else goes wrong is one
    let ok = |step: u32, what: &str, r: Result<()>| match r {
        Ok(()) => true,
        Err(e) if matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)) => false,
        Err(e) => panic!("seed {seed} step {step}: {what}: {e}"),
    };
    let first = open(0)?;
    first.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=OFF; CREATE TABLE t(id INTEGER PRIMARY KEY, v, w); CREATE INDEX tv ON t(v);")?;
    let mut all = vec![Some(first), Some(open(1)?), Some(open(2)?)];
    // what a connection in a read transaction sees, and what is committed
    let mut held: [Option<State>; 3] = [None; 3];
    let mut now: State = (0, 0);
    let mut did = [0; 10];
    for step in 1..=steps {
        let i = rnd(3) as usize;
        let op = if held[i].is_some() { 8 } else { [0, 0, 0, 0, 1, 1, 2, 3, 4, 5, 6, 7, 8, 9][rnd(14) as usize] };
        let name = if i == 0 { "main" } else { "x" };
        let Some(c) = &all[i] else {
            all[i] = open(i).ok();
            continue;
        };
        let sees = |want: State| -> bool {
            let mut got = None;
            let done = ok(step, "read", read(c).map(|s| got = Some(s)));
            assert!(!done || got == Some(want), "seed {seed} step {step}: connection {i} reads {got:?}, not {want:?}");
            done
        };
        let done = match op {
            // a transaction, committed or not
            0 | 9 => ok(step, "write", c.execute_batch("BEGIN IMMEDIATE")) && {
                assert!(sees(now), "seed {seed} step {step}: a writer cannot read");
                let n = [1, 3, 40][rnd(3) as usize];
                let sql = format!("INSERT INTO t(v, w) WITH RECURSIVE n(k) AS (VALUES(1) UNION ALL SELECT k + 1 FROM n WHERE k < {n}) SELECT {step} + k, zeroblob(300) FROM n; DELETE FROM t WHERE id % 97 = {};", step % 97);
                let mut new = now;
                let r = c.execute_batch(&sql).and_then(|()| read(c)).map(|s| new = s);
                assert!(ok(step, "change", r));
                let committed = op == 0 && ok(step, "commit", c.execute_batch("COMMIT"));
                if committed {
                    now = new;
                } else {
                    c.execute_batch("ROLLBACK")?;
                }
                committed || op == 9
            },
            1 => {
                let to = ["exclusive", "normal", "normal"][rnd(3) as usize];
                let r = c.query_row(&format!("PRAGMA {name}.locking_mode={to}"), [], |_| Ok(()));
                // (left with the next read, or by whatever comes)
                ok(step, "locking_mode", r) && (rnd(2) == 0 || sees(now))
            }
            2..=5 => {
                let how = ["PASSIVE", "FULL", "RESTART", "TRUNCATE"][op - 2];
                let r = c.query_row(&format!("PRAGMA {name}.wal_checkpoint({how})"), [], |r| r.get::<_, i64>(0));
                let mut busy = 0;
                ok(step, how, r.map(|b| busy = b)) && busy == 0
            }
            6 => {
                let to = if rnd(3) == 0 { "delete" } else { "wal" };
                ok(step, to, c.query_row(&format!("PRAGMA {name}.journal_mode={to}"), [], |_| Ok(())))
            }
            7 if rnd(3) == 0 => ok(step, "vacuum", c.execute_batch(&format!("VACUUM {name}"))),
            // gone, and back at another turn
            7 if i == 0 => {
                all[0] = None;
                true
            }
            7 => ok(step, "detach", c.execute_batch("DETACH x")) && {
                all[i] = None;
                true
            },
            _ => match held[i] {
                Some(then) if rnd(3) > 0 => sees(then),
                Some(_) => {
                    held[i] = None;
                    ok(step, "end of a read", c.execute_batch("COMMIT"))
                }
                None if rnd(3) > 0 => sees(now),
                None => {
                    c.execute_batch("BEGIN")?;
                    let done = sees(now);
                    if done {
                        held[i] = Some(now);
                    } else {
                        c.execute_batch("ROLLBACK")?;
                    }
                    done
                }
            },
        };
        did[op] += u32::from(done);
    }
    drop(all);
    let c = open(0)?;
    assert_eq!(read(&c)?, now, "seed {seed}: at the end");
    assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok", "seed {seed}");
    Ok(did)
}

#[test]
fn locking_modes_at_random() -> Result<()> {
    let d = dir("modes");
    for seed in [322, 523] {
        let did = modes(&d, seed, 200)?;
        assert!(did.iter().all(|n| *n > 0), "{seed}: {did:?}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

// (Windows may keep the name of a file that is removed while it is open)
#[cfg(unix)]
#[test]
fn a_file_of_two_names_and_an_index_removed() -> Result<()> {
    // The connections of one database have one WAL index, found by the
    // database, not by its name or the -shm file (as SQLite finds it).
    let d = dir("names");
    let make = |name: &str| -> Result<(PathBuf, Connection)> {
        let path = d.join(name);
        let c = Connection::open(&path)?;
        c.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        Ok((path, c))
    };
    let attached = |path: &Path| -> Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute("ATTACH ?1 AS x", [path.to_str().unwrap()])?;
        Ok(c)
    };
    // the index's file removed, once and again, and made anew by the next
    let (path, a) = make("shm.db")?;
    let mut all = vec![a];
    for n in 1..5 {
        std::fs::remove_file(beside(&path, "-shm")).unwrap();
        all.push(attached(&path)?);
        for c in &all {
            assert_eq!(count(c)?, n);
        }
        all[n as usize / 2].execute("INSERT INTO t VALUES (2)", [])?;
    }
    drop(all);
    assert_eq!(count(&Connection::open(&path)?)?, 5);
    // another name has another log: it is refused while the first is open
    let cantopen = 14;
    for how in ["link", "rename"] {
        let (path, a) = make(&format!("{how}.db"))?;
        assert_eq!(a.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get::<_, i64>(0))?, 0);
        let new = d.join(format!("{how}-new.db"));
        if how == "link" { std::fs::hard_link(&path, &new).unwrap() } else { std::fs::rename(&path, &new).unwrap() }
        assert_eq!(code(attached(&new).and_then(|b| count(&b))), cantopen, "{how}");
        assert_eq!(count(&a)?, 1, "{how}");
        if how == "rename" {
            // (what is written to the log of a name that is gone is lost)
            std::fs::rename(&new, &path).unwrap();
        }
        // who was refused is in nobody's way
        for c in [&a, &attached(&path)?] {
            c.execute("INSERT INTO t VALUES (2)", [])?;
        }
        drop(a);
        if how == "rename" {
            std::fs::rename(&path, &new).unwrap();
        }
        let b = attached(&new)?;
        assert_eq!(count(&b)?, 3, "{how}");
        b.execute("INSERT INTO t VALUES (3)", [])?;
    }
    // a file put away while it is open, and a new one by its name
    let (path, a) = make("rotate.db")?;
    drop(a);
    let a = Connection::open(&path)?;
    std::fs::rename(&path, d.join("rotate-old.db")).unwrap();
    let (_, new) = make("rotate.db")?;
    let _ = count(&a);
    drop(new);
    for n in 1..4 {
        let new = Connection::open(&path)?;
        assert_eq!(count(&new)?, n);
        new.execute("INSERT INTO t VALUES (2)", [])?;
    }
    // a database that has the name of another file's log
    let (path, a) = make("notes-wal")?;
    std::fs::write(d.join("notes"), "no database").unwrap();
    assert_eq!(count(&a)?, 1);
    assert_eq!(count(&Connection::open(&path)?)?, 1);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Two names of one database, used in turn: in SQLite each writes by its own
/// log and the index of both, and in some of these orders the file is damaged.
/// Whatever was written without an error is there, by both names.
#[test]
fn a_second_name_does_not_damage_the_file() -> Result<()> {
    let d = std::env::temp_dir().join(format!("ox-sqlite-second-name-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for case in 0..16 {
        let (first, three, order, attach) = (case & 1, case & 2 != 0, case & 4 != 0, case & 8 != 0);
        std::fs::create_dir_all(&d).unwrap();
        let (one, two) = (d.join("one.db"), d.join("two.db"));
        let open = |p: &Path| -> Result<Connection> {
            let c = Connection::open(if attach { Path::new(":memory:") } else { p })?;
            if attach {
                c.execute("ATTACH ? AS x", [p.to_str()])?;
            }
            c.busy_timeout(Duration::ZERO)?;
            Ok(c)
        };
        let a = open(&one)?;
        let x = if attach { "x" } else { "main" };
        a.pragma_update_and_check(Some(x), "journal_mode", "wal", |_| Ok(()))?;
        a.execute_batch(&format!(
            "CREATE TABLE {x}.t(v INTEGER, p TEXT); CREATE INDEX {x}.i ON t(p, v); INSERT INTO t VALUES (1, 'a');
             CREATE TABLE {x}.u(v); CREATE TABLE {x}.w(v)"
        ))?;
        a.query_row(&format!("PRAGMA {x}.wal_checkpoint(TRUNCATE)"), [], |_| Ok(()))?;
        std::fs::hard_link(&one, &two).unwrap();
        let mut c = [Some(a), open(&two).ok()];
        let mut wrote = [1, 0];
        for (who, table) in [(first, 0), (1 - first, 1)] {
            for v in 0..if three { 3 } else { 1 } {
                let sql = ["INSERT INTO t VALUES (?1, printf('%0*d', 10 + 97 * (?1 % 7), ?1))", "INSERT INTO u VALUES (?1)"][table];
                if c[who].as_ref().is_some_and(|c| c.execute(sql, [v + 7]).is_ok()) {
                    wrote[table] += 1;
                }
            }
        }
        c[usize::from(order)] = None;
        c[usize::from(!order)] = None;
        for p in [&two, &one] {
            let c = Connection::open(p)?;
            let n = |t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i32>(0));
            let whole: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
            assert_eq!((whole.as_str(), n("t")?, n("u")?), ("ok", wrote[0], wrote[1]), "case {case}, {p:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
    // both names in one connection
    std::fs::create_dir_all(&d).unwrap();
    let (one, two) = (d.join("one.db"), d.join("two.db"));
    let c = Connection::open(&one)?;
    c.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(()))?;
    c.execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES (1)")?;
    std::fs::hard_link(&one, &two).unwrap();
    let r = c.execute("ATTACH ? AS x", [two.to_str()]);
    assert_eq!(r.unwrap_err().sqlite_error().map(|e| e.extended_code.get()), Some(14));
    c.execute("INSERT INTO t VALUES (2)", [])?;
    drop(c);
    let c = Connection::open(&two)?;
    assert_eq!(c.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i32>(0))?, 2);
    drop(c);
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// A log that is left as its last connection closes has commits the database
/// has not got: the second name is refused until the first has been opened.
#[test]
fn a_second_name_and_a_log_that_was_left() -> Result<()> {
    let d = std::env::temp_dir().join(format!("ox-sqlite-log-left-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let (one, two) = (d.join("one.db"), d.join("two.db"));
    let c = Connection::open(&one)?;
    c.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(()))?;
    c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (0)")?;
    std::fs::hard_link(&one, &two).unwrap();
    // left by a reader that is closed last
    let ro = Connection::open_with_flags(&one, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(count(&ro)?, 1);
    drop(c);
    drop(ro);
    assert!(std::fs::metadata(beside(&one, "-wal")).unwrap().len() > 0);
    assert_eq!(code(Connection::open(&two).and_then(|c| count(&c))), 14);
    assert_eq!(count(&Connection::open(&one)?)?, 1);
    let c = Connection::open(&two)?;
    c.execute("INSERT INTO t VALUES (0)", [])?;
    drop(c);
    // the first name was away for a moment, as another file's log was opened
    let leave = |path: &Path| -> Result<()> {
        let ro = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        count(&ro)?;
        Connection::open(path)?.execute("INSERT INTO t VALUES (0)", []).map(drop)
    };
    let other = d.join("other.db");
    let wal = |path: &Path| -> Result<()> {
        let c = Connection::open(path)?;
        c.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(()))?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS t(x)")
    };
    wal(&other)?;
    leave(&one)?;
    std::fs::rename(&one, d.join("away")).unwrap();
    leave(&other)?;
    std::fs::rename(d.join("away"), &one).unwrap();
    assert_eq!(code(Connection::open(&two).and_then(|c| count(&c))), 14);
    assert_eq!(count(&Connection::open(&one)?)?, 3);
    // a copy of links, of the log too: the first name's stays when the copy's
    // is removed
    let links = d.join("links");
    std::fs::create_dir(&links).unwrap();
    let c = Connection::open(&one)?;
    c.execute("INSERT INTO t VALUES (0)", [])?;
    for f in ["one.db", "one.db-wal"] {
        std::fs::hard_link(d.join(f), links.join(f)).unwrap();
    }
    let copy = Connection::open(links.join("one.db"))?;
    assert_eq!(count(&copy)?, 4);
    drop(c);
    drop(copy);
    let insert = || Connection::open(&two).and_then(|c| c.execute("INSERT INTO t VALUES (0)", []));
    assert_eq!(code(insert()), 14);
    assert_eq!(count(&Connection::open(&one)?)?, 4);
    assert_eq!(insert()?, 1);
    assert_eq!(count(&Connection::open(&one)?)?, 5);
    // a link by the name of another database whose log was left: the log of
    // that one does not become this one's
    leave(&other)?;
    let c = Connection::open(&one)?;
    let rows = count(&c)? + 1;
    c.execute("INSERT INTO t VALUES (0)", [])?;
    std::fs::remove_file(&other).unwrap();
    std::fs::hard_link(&one, &other).unwrap();
    assert_eq!(code(Connection::open(&other).and_then(|c| count(&c))), 14);
    assert_eq!(count(&Connection::open(&one)?)?, rows);
    drop(c);
    std::fs::remove_file(beside(&other, "-wal")).unwrap();
    assert_eq!(count(&Connection::open(&one)?)?, rows);

    // and by one that tries the other name as the last one closes
    let wrote = std::sync::Mutex::new(rows);
    std::thread::scope(|s| {
        for path in [&one, &two] {
            let wrote = &wrote;
            s.spawn(move || {
                for _ in 0..200 {
                    let Ok(c) = Connection::open(path) else { continue };
                    let _ = c.busy_timeout(Duration::from_millis(1));
                    if c.execute("INSERT INTO t VALUES (1)", []).is_ok() {
                        *wrote.lock().unwrap() += 1;
                    }
                }
            });
        }
    });
    let mut opened = 0;
    for path in [&one, &two, &one] {
        let c = Connection::open(path)?;
        // (one of them, where its log was left, first)
        if let Ok(n) = count(&c) {
            assert_eq!(n, *wrote.lock().unwrap());
            assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
            opened += 1;
        }
    }
    assert!(opened >= 2);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A database may have the name of an index: whatever way it is opened, it
/// is what it was, and one that is in use is never taken for one.
#[test]
fn a_database_with_the_name_of_an_index() -> Result<()> {
    let d = dir("shm-name");
    let path = d.join("notes-shm");
    let c = Connection::open(&path)?;
    c.execute_batch("CREATE TABLE t(x); WITH n(k) AS (VALUES(1) UNION ALL SELECT k + 1 FROM n WHERE k < 1000) INSERT INTO t SELECT k FROM n")?;
    drop(c);
    let bytes = std::fs::read(&path).unwrap();
    let attached = |name: &str| -> Result<Connection> {
        let c = Connection::open_in_memory()?;
        c.execute("ATTACH ?1 AS x", [name])?;
        Ok(c)
    };
    for way in ["open", "read-only", "attach", "attach, vfs=unix"] {
        let c = match way {
            "open" => Connection::open(&path)?,
            "read-only" => Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?,
            "attach" => attached(path.to_str().unwrap())?,
            _ => attached(&uri(&path))?,
        };
        assert_eq!(count(&c)?, 1000, "{way}");
        drop(c);
        assert!(std::fs::read(&path).unwrap() == bytes, "{way}");
    }
    // made by SQLite itself, and then written, in WAL mode too
    let copy = d.join("copy-shm");
    let c = Connection::open(&path)?;
    c.execute("VACUUM INTO ?1", [copy.to_str().unwrap()])?;
    let b = Connection::open(&copy)?;
    assert_eq!(b.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))?, "wal");
    b.execute("INSERT INTO t VALUES (0)", [])?;
    let a = attached(copy.to_str().unwrap())?;
    a.execute("INSERT INTO t VALUES (0)", [])?;
    assert_eq!((count(&a)?, count(&b)?, count(&c)?), (1002, 1002, 1000));
    drop((a, b));
    assert_eq!(count(&Connection::open(&copy)?)?, 1002);
    #[cfg(feature = "backup")]
    {
        let copy = d.join("backup-shm");
        for _ in 0..2 {
            c.backup("main", &copy, None::<fn(::ox_rusqlite::backup::Progress)>)?;
        }
        assert_eq!(count(&Connection::open(&copy)?)?, 1000);
    }
    // the database whose index would have the name of one in use: refused
    // (C makes an index of it)
    let e = Connection::open(d.join("notes"))?;
    let r = e.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)).and_then(|_| e.execute_batch("CREATE TABLE t(x)"));
    assert_eq!(code(r), IOERR_LOCK);
    // (Windows lets nobody read a file that is locked whole)
    #[cfg(any(not(windows), feature = "byte_range_locks"))]
    assert!(std::fs::read(&path).unwrap() == bytes);
    c.execute("INSERT INTO t VALUES (0)", [])?;
    assert_eq!(count(&c)?, 1001);
    // (the other one first: once this is closed, it is an index to SQLite)
    drop(e);
    drop(c);
    assert_eq!(count(&attached(path.to_str().unwrap())?)?, 1001);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The file that a `-shm` file would be the index of is not the one it is
/// the index of (`SQLITE_IOERR_LOCK`).
const IOERR_LOCK: i32 = 3850;

/// Databases at names that others had before, all in WAL mode, with
/// connections that are older than their files' names: each connection has
/// its own database's rows, as in SQLite.
// (Windows neither renames nor removes a database that is open)
#[cfg(not(windows))]
#[test]
fn a_database_moved_and_a_new_one_by_its_name() -> Result<()> {
    let wal = |c: &Connection, x: &str| c.query_row(&format!("PRAGMA {x}.journal_mode=WAL"), [], |r| r.get::<_, String>(0));
    let fine = |c: &Connection| c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0));
    let old_log = |d: &Path| -> Result<()> {
        // a log that nobody has checkpointed: copied while it is open
        let c = Connection::open(d.join("made.db"))?;
        wal(&c, "main")?;
        c.execute_batch("PRAGMA wal_autocheckpoint=0; CREATE TABLE t(x)")?;
        for _ in 0..40 {
            c.execute("INSERT INTO t VALUES (zeroblob(3000))", [])?;
        }
        for s in ["", "-wal"] {
            std::fs::copy(beside(&d.join("made.db"), s), beside(&d.join("a.db"), s)).unwrap();
        }
        Ok(())
    };
    for way in ["idle", "used"] {
        for attach in [false, true] {
            let d = dir(&format!("moved-{way}-{attach}"));
            old_log(&d)?;
            let (a, b) = (d.join("a.db"), d.join("b.db"));
            // open since before the move, and used before or only after
            let old = Connection::open(&a)?;
            let moved: &[&str] = if way == "used" { &["", "-wal", "-shm"] } else { &["", "-wal"] };
            if way == "used" {
                assert_eq!(count(&old)?, 40);
            }
            for s in moved {
                std::fs::rename(beside(&a, s), beside(&b, s)).unwrap();
            }
            let (new, x) = if attach { (Connection::open_in_memory()?, "x") } else { (Connection::open(&a)?, "main") };
            if attach {
                new.execute("ATTACH ?1 AS x", [a.to_str().unwrap()])?;
            }
            wal(&new, x)?;
            new.execute_batch(&format!("CREATE TABLE {x}.t(x)"))?;
            let other = Connection::open_in_memory()?;
            other.execute("ATTACH ?1 AS x", [b.to_str().unwrap()])?;
            for n in 1..=6 {
                new.execute("INSERT INTO t VALUES (zeroblob(3000))", [])?;
                other.execute("INSERT INTO t VALUES (zeroblob(3000))", [])?;
                if way == "used" {
                    assert_eq!(count(&old)?, 40 + n, "{way} {attach}");
                }
                assert_eq!((count(&new)?, count(&other)?), (n, 40 + n), "{way} {attach}");
            }
            assert_eq!((fine(&new)?, fine(&other)?), ("ok".to_owned(), "ok".to_owned()), "{way} {attach}");
            drop((old, new, other));
            assert_eq!((count(&Connection::open(&a)?)?, count(&Connection::open(&b)?)?), (6, 46), "{way} {attach}");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
    // the index left behind, in use: the new database gets none until the
    // old one's connections are closed (in C both write it). These write no
    // more: with the log left behind too, SQLite has removed it for the new
    // database, and what they would add to it is lost.
    for left in ["-shm", "-wal and -shm"] {
        let d = dir("moved-index");
        let (a, b) = (d.join("a.db"), d.join("b.db"));
        let old = Connection::open(&a)?;
        wal(&old, "main")?;
        old.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        std::fs::rename(&a, &b).unwrap();
        if left == "-shm" {
            std::fs::rename(beside(&a, "-wal"), beside(&b, "-wal")).unwrap();
        }
        old.execute("INSERT INTO t VALUES (2)", [])?;
        let new = Connection::open(&a)?;
        assert_eq!(code(wal(&new, "main").and_then(|_| new.execute_batch("CREATE TABLE t(x)"))), IOERR_LOCK, "{left}");
        old.busy_timeout(Duration::ZERO)?;
        let refused = old.execute("INSERT INTO t VALUES (3)", []).unwrap_err();
        assert_eq!(refused.sqlite_error_code(), Some(ErrorCode::DatabaseBusy), "{left}");
        assert_eq!(count(&old)?, 2, "{left}");
        // (SQLite does not copy a log as it closes a database that was moved)
        let copied = old.query_row("PRAGMA wal_checkpoint", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?;
        assert!(copied.0 == 0 && copied.1 == copied.2, "{left} {copied:?}");
        drop((old, new));
        let new = Connection::open(&a)?;
        wal(&new, "main")?;
        new.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        assert_eq!((count(&new)?, count(&Connection::open(&b)?)?), (1, 2), "{left}");
        drop(new);
        let _ = std::fs::remove_dir_all(&d);
    }
    Ok(())
}

/// Databases that get other names, with their logs and indexes, exchange
/// them, are removed and made anew, at random, while connections of every
/// age write, read and check point: each reads what was committed to the
/// database it has opened, whatever is at its name now.
// (Windows neither renames nor removes a database that is open)
#[cfg(not(windows))]
#[test]
fn names_at_random() -> Result<()> {
    let d = dir("names-random");
    let parts = ["", "-wal", "-shm"];
    for seed in 1u64..=12 {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut rnd = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 20) % n) as usize
        };
        let name = |i: usize| d.join(format!("{seed}-{i}.db"));
        let set = |from: &Path, to: &Path| {
            for s in parts {
                if beside(from, s).exists() {
                    std::fs::rename(beside(from, s), beside(to, s)).unwrap();
                }
            }
        };
        // which database is at a name, the rows of each, and the connections
        let mut at: [Option<usize>; 3] = [None; 3];
        let mut rows: Vec<i64> = Vec::new();
        let mut all: Vec<(usize, Connection)> = Vec::new();
        let mut busy = 0;
        for step in 0..150 {
            let i = rnd(3);
            let say = |what: &str| format!("seed {seed} step {step}: {what}");
            match rnd(12) {
                0..3 if all.len() < 8 => {
                    let (c, x) = if rnd(2) == 0 { (Connection::open(name(i))?, "main") } else { (Connection::open_in_memory()?, "x") };
                    c.busy_timeout(Duration::ZERO)?;
                    if x == "x" {
                        c.execute("ATTACH ?1 AS x", [name(i).to_str().unwrap()])?;
                    }
                    let db = at[i].unwrap_or_else(|| {
                        rows.push(0);
                        rows.len() - 1
                    });
                    if at[i].is_none() {
                        c.query_row(&format!("PRAGMA {x}.journal_mode=WAL"), [], |_| Ok(()))?;
                        c.execute_batch(&format!("CREATE TABLE {x}.t(x)"))?;
                        at[i] = Some(db);
                    }
                    assert_eq!(count(&c)?, rows[db], "{}", say("a new connection"));
                    all.push((db, c));
                }
                0..7 if !all.is_empty() => {
                    let (db, c) = &all[rnd(all.len() as u64)];
                    c.execute("INSERT INTO t VALUES (zeroblob(1000 + ?1))", [step]).unwrap_or_else(|e| panic!("{}", say(&e.to_string())));
                    rows[*db] += 1;
                }
                7 if !all.is_empty() => {
                    let (_, c) = &all[rnd(all.len() as u64)];
                    let how = ["PASSIVE", "TRUNCATE"][rnd(2)];
                    busy += c.query_row(&format!("PRAGMA wal_checkpoint({how})"), [], |r| r.get::<_, i64>(0))?;
                }
                8 if !all.is_empty() => drop(all.swap_remove(rnd(all.len() as u64))),
                // to a name of its own, or in exchange with another
                9 => {
                    set(&name(i), &d.join(format!("{seed}-moved{step}.db")));
                    at[i] = None;
                }
                10 => {
                    let (j, t) = ((i + 1) % 3, d.join("t"));
                    set(&name(i), &t);
                    set(&name(j), &name(i));
                    set(&t, &name(j));
                    at.swap(i, j);
                }
                // (Windows may keep a name until its file is closed)
                11 if cfg!(unix) => {
                    for s in parts {
                        let _ = std::fs::remove_file(beside(&name(i), s));
                    }
                    at[i] = None;
                }
                _ => {}
            }
            for (db, c) in &all {
                assert_eq!(count(c).unwrap_or_else(|e| panic!("{}", say(&e.to_string()))), rows[*db], "{}", say("a row lost"));
            }
        }
        assert_eq!(busy, 0);
        for (_, c) in &all {
            assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
        }
        drop(all);
        for (i, db) in at.iter().enumerate() {
            if let Some(db) = db {
                assert_eq!(count(&Connection::open(name(i))?)?, rows[*db], "seed {seed}: at the end");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The index of a long log, which another instance than the first makes
/// longer (Windows lets only one handle write the file).
#[test]
fn an_index_grows_by_every_instance() -> Result<()> {
    let d = dir("grows");
    let path = d.join("a.db");
    let a = Connection::open(&path)?;
    a.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    a.execute_batch("PRAGMA page_size=512; PRAGMA wal_autocheckpoint=0; PRAGMA synchronous=OFF; CREATE TABLE t(x)")?;
    let b = Connection::open_in_memory()?;
    b.execute("ATTACH ?1 AS x", [path.to_str().unwrap()])?;
    b.execute_batch("PRAGMA x.wal_autocheckpoint=0; PRAGMA x.synchronous=OFF")?;
    for (n, c) in [&b, &a, &b].into_iter().enumerate() {
        c.execute("INSERT INTO t VALUES (zeroblob(20000000))", [])?;
        assert_eq!((count(&a)?, count(&b)?), (n as i64 + 1, n as i64 + 1));
    }
    drop((a, b));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A connection to a file that was replaced finds the new one's log by the
/// name: it is refused, and the new database goes on.
#[cfg(unix)]
#[test]
fn a_replaced_file_read_again_is_in_nobodys_way() -> Result<()> {
    let d = dir("replaced");
    for how in ["delete", "rename over", "rename away"] {
        let path = d.join(format!("{}.db", how.replace(' ', "-")));
        let old = Connection::open(&path)?;
        old.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        let new = d.join("new.db");
        match how {
            "delete" => std::fs::remove_file(&path).unwrap(),
            "rename away" => std::fs::rename(&path, d.join("away.db")).unwrap(),
            _ => {
                Connection::open(&new)?.execute_batch("CREATE TABLE t(x)")?;
                std::fs::rename(&new, &path).unwrap();
            }
        }
        let a = Connection::open(&path)?;
        a.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
        a.execute_batch("CREATE TABLE IF NOT EXISTS t(x); INSERT INTO t VALUES (2), (3)")?;
        assert_ne!(code(count(&old)), 0, "{how}");
        a.execute("INSERT INTO t VALUES (4)", [])?;
        drop(old);
        Connection::open(&path)?.execute("INSERT INTO t VALUES (5)", [])?;
        assert_eq!(count(&a)?, 4, "{how}");
        drop(a);
        assert_eq!(count(&Connection::open(&path)?)?, 4, "{how}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Read by another process, by a connection that only reads: "ok N" or an error.
#[cfg(target_os = "linux")]
fn probe_reading(path: &Path) -> String {
    probe(&PathBuf::from(uri(path).replace("vfs=unix", "vfs=unix-excl&mode=ro")))
}

/// When the last connection that can write is closed, those that only read let
/// other processes read too (ox-sqlite issue 232), and one that writes comes
/// back.
#[cfg(target_os = "linux")]
#[test]
fn readers_share_the_file_when_the_writer_has_gone() -> Result<()> {
    let d = dir("ro-again");
    let path = d.join("a.db");
    let rw = Connection::open(&path)?;
    rw.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
    let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(count(&ro)?, 2);
    assert_eq!(probe_reading(&path), "err Some(DatabaseBusy)");
    // (in the middle of a read SQLite closes the file when that ends)
    ro.execute_batch("BEGIN")?;
    assert_eq!(count(&ro)?, 2);
    drop(rw);
    ro.execute_batch("COMMIT")?;
    assert_eq!(probe_reading(&path), "ok 2");
    ro.execute_batch("BEGIN")?;
    assert_eq!(count(&ro)?, 2);
    assert_eq!(probe_reading(&path), "ok 2");
    ro.execute_batch("COMMIT")?;
    assert_eq!(probe(&path), "ok 2");
    let rw = Connection::open(&path)?;
    rw.execute("INSERT INTO t VALUES (3)", [])?;
    assert_eq!(count(&ro)?, 3);
    assert_eq!(probe_reading(&path), "err Some(DatabaseBusy)");
    drop((rw, ro));
    assert_eq!(probe_released(&path), "ok 3");
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The names of the files in a folder.
#[cfg(target_os = "linux")]
fn names(d: &Path) -> Vec<String> {
    let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

/// Files that get other names while they are open, and long names: nothing is
/// left, and no transaction fails (ox-sqlite issues 228, 230, 233).
#[cfg(target_os = "linux")]
#[test]
fn files_are_renamed_while_they_are_open() -> Result<()> {
    let d = dir("renamed");
    let (path, old) = (d.join("app.db"), d.join("app.1.db"));
    for how in ["", "?vfs=unix"] {
        let open = || Connection::open(format!("file:{}{how}", path.display()));
        let first = open()?;
        first.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (0)")?;
        std::fs::rename(&path, &old).unwrap();
        let new = open()?;
        new.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1); BEGIN; INSERT INTO t VALUES (2)")?;
        drop(first);
        new.execute_batch("COMMIT")?;
        assert_eq!(count(&new)?, 2);
        drop(new);
        assert_eq!(names(&d), ["app.1.db", "app.db"], "{how}");
        assert_eq!((count(&Connection::open(&path)?)?, count(&Connection::open(&old)?)?), (2, 1));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(&old).unwrap();
    }

    let (one, two) = (d.join("one"), d.join("two"));
    std::fs::create_dir(&one).unwrap();
    let db = Connection::open(one.join("a.db"))?;
    db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    std::fs::rename(&one, &two).unwrap();
    drop(db);
    assert_eq!(names(&two), ["a.db"]);

    for n in [244, 245, 247] {
        let db = Connection::open(two.join("n".repeat(n)))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    }
    assert_eq!(names(&two).len(), 4);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// What a crash in a transaction leaves is copied, and renamed (ox-sqlite issue
/// 226): the journal is the database's all the same.
#[cfg(target_os = "linux")]
#[test]
fn a_crashed_file_and_its_journal_go_together() -> Result<()> {
    let d = dir("crash-moved");
    let live = d.join("live.db");
    let db = Connection::open(&live)?;
    db.execute_batch(
        "PRAGMA cache_size = 10; CREATE TABLE t(v, b);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 300) INSERT INTO t SELECT 1, zeroblob(900) FROM n;
         BEGIN; UPDATE t SET v = 2, b = zeroblob(901)",
    )?;
    for renamed in [false, true] {
        // (`cp -r`, in the middle of the transaction)
        let (mut a, journal) = (d.join("a.db"), journal_of(&live));
        std::fs::copy(&live, &a).unwrap();
        let mut at = beside(&a, "-journal");
        if journal.parent() == Some(&beside(&live, "-journal")) {
            std::fs::create_dir(&at).unwrap();
            at.push(journal.file_name().unwrap());
        }
        std::fs::copy(&journal, at).unwrap();
        if renamed {
            let b = d.join("b.db");
            std::fs::rename(&a, &b).unwrap();
            std::fs::rename(beside(&a, "-journal"), beside(&b, "-journal")).unwrap();
            a = b;
        }
        assert_eq!(Connection::open(&a)?.query_row("SELECT sum(v) FROM t", [], |r| r.get::<_, i64>(0))?, 300);
        assert!(!beside(&a, "-journal").exists());
    }
    db.execute_batch("COMMIT")?;
    assert_eq!(db.query_row("SELECT sum(v) FROM t", [], |r| r.get::<_, i64>(0))?, 600);
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Ends in the middle of a transaction that has written to the file.
#[cfg(target_os = "linux")]
#[test]
fn child_crashes() {
    let Some(path) = std::env::var_os("OX_SQLITE_CRASH") else { return };
    let db = Connection::open(path).unwrap();
    db.execute_batch(&format!("PRAGMA cache_size = 10; BEGIN; {}", filled(0))).unwrap();
    std::process::exit(0);
}

/// A new table t with 300 rows, all with this v.
#[cfg(target_os = "linux")]
fn filled(v: i64) -> String {
    format!(
        "DROP TABLE IF EXISTS t; CREATE TABLE t(v, b);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 300) INSERT INTO t SELECT {v}, zeroblob(900) FROM n;"
    )
}

/// After a crash a backup takes the place of the database: by a new file, which
/// most file systems give the number of the one removed, or by one that is
/// written over. The journal that is left is not the backup's, and is never
/// written into it; also where the system does not say when a file was made, as
/// with musl (`unknown`: the journal's name says so). The database's own journal
/// is rolled back all the same. (Not here: a crash in the first transaction of a
/// new file. Nothing tells then, as in SQLite, that a backup is not that file.)
#[cfg(target_os = "linux")]
#[test]
fn a_backup_in_the_place_of_a_crashed_file_stays_as_it_is() -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let d = dir("crash-restored");
    let own_way = !cfg!(feature = "byte_range_locks");
    for (unknown, how) in [false, true].into_iter().flat_map(|u| ["own", "removed", "over"].map(|h| (u, h))) {
        let what = format!("{how}, unknown {unknown}");
        let (path, copy) = (d.join(format!("{unknown}-{how}.db")), d.join("copy.db"));
        Connection::open(&path)?.execute_batch(&filled(1))?;
        std::fs::copy(&path, &copy).unwrap();
        Connection::open(&path)?.execute_batch(&filled(2))?;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["child_crashes", "--exact", "--test-threads=1"]).env("OX_SQLITE_CRASH", &path);
        assert!(child.output().unwrap().status.success());
        let journal = beside(&path, "-journal");
        assert!(journal.exists(), "{what}");
        let ino = std::fs::metadata(&path).unwrap().ino();
        if unknown && own_way {
            // (number and time of the file, and of the folder, and the count)
            let old = std::fs::read_dir(&journal).unwrap().next().unwrap().unwrap().path();
            let name = old.file_name().unwrap().to_str().unwrap().to_owned();
            let p: Vec<_> = name.split('-').collect();
            std::fs::rename(&old, journal.join(format!("{}-0-{}-0-{}", p[0], p[2], p[4]))).unwrap();
        }
        let sum = || -> Result<(i64, String)> {
            let db = Connection::open(&path)?;
            Ok((db.query_row("SELECT sum(v) FROM t", [], |r| r.get(0))?, db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?))
        };
        if how == "own" {
            assert_eq!(sum()?, (600, "ok".to_owned()), "{what}");
            assert!(!journal.exists(), "{what}");
            continue;
        }
        if how == "removed" {
            std::fs::remove_file(&path).unwrap();
        }
        // (with `byte_range_locks` it is a file, which goes, as SQLite's does)
        let _ = std::fs::remove_file(&journal);
        std::fs::copy(&copy, &path).unwrap();
        let same = std::fs::metadata(&path).unwrap().ino() == ino;
        // (it is seen to be another file's by the time that was made, and by the
        // count of changes only that something is wrong: then it is refused)
        let refused = own_way && same && (unknown || how == "over");
        for _ in 0..2 {
            match sum() {
                Ok(got) => assert!(!refused && got == (300, "ok".to_owned()), "{what}: {got:?}"),
                // (by a system that does not know the time either it is refused too)
                Err(e) => {
                    assert!(own_way && same && e.to_string() == "disk I/O error", "{what}: {e}");
                    assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 1, "{what}");
                }
            }
            assert!(std::fs::read(&path).unwrap() == std::fs::read(&copy).unwrap(), "{what}");
        }
        // as the documents say: the folder is moved away
        if refused {
            std::fs::rename(&journal, beside(&path, "-old")).unwrap();
            assert_eq!(sum()?, (300, "ok".to_owned()), "{what}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// What a crash has left is copied with `cp -r`: to another folder, renamed, or
/// away and back, and that twice. The copy is repaired as the database would be.
/// Not if its file is older than its journal: a backup copied over it, or the
/// file copied a transaction before the journal. Rolled back that would be
/// neither state, so it is refused and stays as it is. (`unknown`: as above.)
#[cfg(target_os = "linux")]
#[test]
fn a_copy_of_a_crashed_file_is_repaired_if_the_two_belong_together() -> Result<()> {
    let d = dir("crash-copied");
    let own_way = !cfg!(feature = "byte_range_locks");
    let cp = |from: &Path, to: &Path| {
        assert!(std::process::Command::new("cp").arg("-r").args([from, to]).status().unwrap().success());
    };
    let gone = |p: &Path| {
        let _ = std::fs::remove_file(p);
        let j = beside(p, "-journal");
        let _ = std::fs::remove_file(&j).or_else(|_| std::fs::remove_dir_all(&j));
    };
    let sum = |p: &Path| -> Result<(i64, String)> {
        let db = Connection::open(p)?;
        Ok((db.query_row("SELECT sum(v) FROM t", [], |r| r.get(0))?, db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?))
    };
    let unknown_here = |p: &Path| std::fs::metadata(p).unwrap().created().is_err();
    for unknown in [false, true] {
        let (path, saved) = (d.join(format!("{unknown}.db")), d.join(format!("{unknown}-saved.db")));
        let (older, before) = (d.join("older.db"), d.join("before.db"));
        Connection::open(&path)?.execute_batch(&filled(1))?;
        std::fs::copy(&path, &older).unwrap();
        Connection::open(&path)?.execute_batch(&filled(2))?;
        std::fs::copy(&path, &before).unwrap();
        Connection::open(&path)?.execute_batch("UPDATE t SET v = 3")?;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["child_crashes", "--exact", "--test-threads=1"]).env("OX_SQLITE_CRASH", &path);
        assert!(child.output().unwrap().status.success());
        let (journal, saved_journal) = (beside(&path, "-journal"), beside(&saved, "-journal"));
        if unknown && own_way {
            let old = std::fs::read_dir(&journal).unwrap().next().unwrap().unwrap().path();
            let name = old.file_name().unwrap().to_str().unwrap().to_owned();
            let p: Vec<_> = name.split('-').collect();
            std::fs::rename(&old, journal.join(format!("{}-0-{}-0-{}", p[0], p[2], p[4]))).unwrap();
        }
        cp(&path, &saved);
        cp(&journal, &saved_journal);
        // (to a new name, and to its own)
        for (to, way) in [&d.join("new.db"), &path].into_iter().flat_map(|to| ["new", "over"].map(|w| (to, w))) {
            if way == "new" {
                gone(to);
            }
            cp(&saved, to);
            cp(&saved_journal, &beside(to, "-journal"));
            assert_eq!(sum(to)?, (900, "ok".to_owned()), "{way} {to:?}");
            assert!(!beside(to, "-journal").exists(), "{way} {to:?}");
        }
        // (C and `byte_range_locks` take any journal of that name)
        for (file, v) in [(&older, 300), (&before, 600)].into_iter().filter(|_| own_way) {
            let to = d.join("not.db");
            gone(&to);
            cp(file, &to);
            cp(&saved_journal, &beside(&to, "-journal"));
            for _ in 0..2 {
                match sum(&to) {
                    // (the new folder has the number of the crashed one's, and no
                    // time says that it is another: the journal is a third file's)
                    Ok(got) => assert!((unknown || unknown_here(&d)) && got == (v, "ok".to_owned()), "{file:?}: {got:?}"),
                    Err(e) => {
                        assert_eq!(e.to_string(), "disk I/O error", "{file:?}");
                        assert_eq!(std::fs::read_dir(beside(&to, "-journal")).unwrap().count(), 1);
                    }
                }
                assert!(std::fs::read(&to).unwrap() == std::fs::read(file).unwrap(), "{file:?}");
            }
        }
        // a rename of both
        std::fs::rename(&saved, d.join("other.db")).unwrap();
        std::fs::rename(&saved_journal, d.join("other.db-journal")).unwrap();
        assert_eq!(sum(&d.join("other.db"))?, (900, "ok".to_owned()));
        gone(&d.join("other.db"));
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A program that tidies up removes empty folders, also the one that keeps
/// other programs out: it is made again before anything is written, and who
/// has read before that writes nothing.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn an_empty_folder_that_was_removed_comes_back() -> Result<()> {
    let d = dir("tidied");
    for (mode, how) in ["DELETE", "MEMORY", "WAL"].into_iter().flat_map(|m| [(m, ""), (m, "?vfs=unix")]) {
        let path = d.join(format!("{mode}{}.db", how.len()));
        let folder = beside(&path, "-journal");
        let db = Connection::open(format!("file:{}{how}", path.display()))?;
        db.pragma_update_and_check(None, "journal_mode", mode, |_| Ok(()))?;
        db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        for n in 1..4 {
            let _ = std::fs::remove_dir(&folder);
            db.execute("INSERT INTO t VALUES (2)", [])?;
            assert_eq!(count(&db)?, n + 1, "{mode} {how}");
            assert!(folder.is_dir() || mode != "WAL" && !how.is_empty(), "{mode} {how}");
        }
        db.execute_batch("BEGIN")?;
        assert_eq!(count(&db)?, 4);
        std::fs::remove_dir(&folder).unwrap();
        let r = db.execute("INSERT INTO t VALUES (3)", []);
        // (in WAL mode the log says that nobody has written)
        assert_eq!(code(r), if mode == "WAL" { 0 } else { 5 }, "{mode} {how}");
        db.execute_batch("ROLLBACK")?;
        db.execute("INSERT INTO t VALUES (2)", [])?;
        assert_eq!(count(&db)?, 5);
        if mode == "WAL" {
            // (a program that was the last to close the file has copied the
            // log into it, and removed it)
            std::fs::remove_dir(&folder).unwrap();
            std::fs::rename(beside(&path, "-wal"), beside(&path, "-was")).unwrap();
            db.busy_timeout(Duration::ZERO)?;
            for _ in 0..2 {
                assert_eq!(code(db.execute("INSERT INTO t VALUES (3)", [])), 5, "{how}");
            }
            assert!(!beside(&path, "-wal").exists());
        }
        drop(db);
        assert!(!folder.exists(), "{mode} {how}");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A database in WAL mode that is deleted while connections have it open goes
/// on for them, as in C: nobody else can open it. In whatever order its files
/// go, and also if somebody is in the middle of a transaction.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn a_deleted_wal_database_is_written() -> Result<()> {
    let d = dir("wal-deleted");
    for order in [&["-journal", "-wal", "-shm", ""][..], &["", "-wal", "-shm", "-journal"], &["-shm", "-wal", "-journal", ""], &[""], &["*"]] {
        for write_between in [false, true] {
            let sub = d.join("sub");
            std::fs::create_dir(&sub).unwrap();
            let path = sub.join("a.db");
            let (mut one, two) = (Connection::open(&path)?, Connection::open(&path)?);
            for c in [&one, &two] {
                c.busy_timeout(Duration::ZERO)?;
                c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
            }
            one.execute_batch("CREATE TABLE t(x, b); INSERT INTO t VALUES (1, NULL)")?;
            assert_eq!(count(&two)?, 1);
            let t = one.transaction_with_behavior(::ox_rusqlite::TransactionBehavior::Immediate)?;
            t.execute("INSERT INTO t VALUES (2, NULL)", [])?;
            for name in order {
                match *name {
                    "*" => std::fs::remove_dir_all(&sub).unwrap(),
                    "-journal" => std::fs::remove_dir(beside(&path, name)).unwrap(),
                    _ => std::fs::remove_file(beside(&path, name)).unwrap(),
                }
                if write_between {
                    // (while the file has its name this may be refused)
                    let _ = two.execute("DELETE FROM t WHERE x = 0", []);
                }
            }
            t.commit()?;
            for i in 0..3 {
                two.execute("INSERT INTO t VALUES (3, NULL)", [])?;
                assert_eq!((count(&one)?, count(&two)?), (3 + 2 * i, 3 + 2 * i), "{order:?}");
                // (more than the log takes before it is copied into the file)
                one.execute("INSERT INTO t SELECT 4, zeroblob(9000000)", [])?;
                let busy: i64 = two.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
                assert_eq!(busy, 0, "{order:?}");
            }
            for c in [&one, &two] {
                assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
                assert_eq!(c.query_row("SELECT sum(length(b)) FROM t", [], |r| r.get::<_, i64>(0))?, 27_000_000);
            }
            drop((one, two));
            // (nothing was made in its place)
            let _ = std::fs::remove_dir(beside(&path, "-journal"));
            assert!(!sub.exists() || names(&sub).iter().all(|n| n != "a.db"), "{order:?}");
            let _ = std::fs::remove_dir_all(&sub);
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// But one that has another name can be opened by that: it is not written
/// without the folder that keeps other programs out. And what is new under the
/// names of a deleted one is somebody else's, which nobody touches.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn a_deleted_wal_database_with_another_name_or_an_heir() -> Result<()> {
    use std::os::unix::fs::FileExt;
    let d = dir("wal-heir");
    let path = d.join("a.db");
    let open = || -> Result<Connection> {
        let c = Connection::open(&path)?;
        c.busy_timeout(Duration::ZERO)?;
        c.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        c.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
        Ok(c)
    };
    let clear = || names(&d).iter().filter(|n| !n.starts_with("other")).for_each(|n| {
        let p = d.join(n);
        if p.is_dir() { std::fs::remove_dir(p) } else { std::fs::remove_file(p) }.unwrap()
    });
    let c = open()?;
    std::fs::hard_link(&path, d.join("other.db")).unwrap();
    clear();
    for _ in 0..2 {
        assert_eq!(code(c.execute("INSERT INTO t VALUES (2)", [])), 5);
    }
    // (until that name goes too)
    std::fs::remove_file(d.join("other.db")).unwrap();
    c.execute("INSERT INTO t VALUES (2)", [])?;
    assert_eq!(count(&c)?, 2);
    drop(c);
    clear();

    // (so with the log; and one who had it open may have begun it anew)
    let c = open()?;
    std::fs::hard_link(beside(&path, "-wal"), d.join("other-wal")).unwrap();
    clear();
    assert_eq!(code(c.execute("INSERT INTO t VALUES (2)", [])), 5);
    let log = std::fs::File::options().read(true).write(true).open(d.join("other-wal")).unwrap();
    std::fs::remove_file(d.join("other-wal")).unwrap();
    let mut salts = [0; 8];
    log.read_exact_at(&mut salts, 16).unwrap();
    log.write_all_at(&[7; 8], 16).unwrap();
    assert_eq!(code(c.execute("INSERT INTO t VALUES (2)", [])), 5);
    log.write_all_at(&salts, 16).unwrap();
    c.execute("INSERT INTO t VALUES (2)", [])?;
    assert_eq!(count(&c)?, 2);
    drop((c, log));

    let c = open()?;
    clear();
    let new = ["", "-wal", "-shm", "-journal"].map(|n| beside(&path, n));
    new.iter().for_each(|p| std::fs::write(p, "somebody else's").unwrap());
    c.execute("INSERT INTO t VALUES (2)", [])?;
    let _ = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    assert_eq!(count(&c)?, 2);
    drop(c);
    new.iter().for_each(|p| assert_eq!(std::fs::read(p).unwrap(), b"somebody else's", "{p:?}"));
    clear();

    // (also a new database in WAL mode: each has its own log and locks)
    for old_goes_first in [true, false] {
        let old = open()?;
        clear();
        let new = open()?;
        for i in 1..4 {
            old.execute_batch("BEGIN IMMEDIATE")?;
            new.execute("INSERT INTO t VALUES (3)", [])?;
            old.execute_batch("INSERT INTO t VALUES (2), (2); COMMIT")?;
            assert_eq!((count(&old)?, count(&new)?), (1 + 2 * i, 1 + i));
        }
        if old_goes_first {
            drop(old);
            new.execute("INSERT INTO t VALUES (3)", [])?;
            drop(new);
        } else {
            drop(new);
            old.execute("INSERT INTO t VALUES (2)", [])?;
            drop(old);
        }
        assert_eq!(names(&d), ["a.db"]);
        let new = Connection::open(&path)?;
        assert_eq!(new.query_row("SELECT count(*) FROM t WHERE x = 2", [], |r| r.get::<_, i64>(0))?, 0);
        assert_eq!(count(&new)?, 4 + old_goes_first as i64);
        drop(new);
        clear();
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// The folder that keeps other programs out is there as long as one of the
/// process's connections needs it, in whatever order they go, one of them in a
/// panic in the middle of a transaction; and gone with the last.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn the_folder_goes_with_the_last_connection() -> Result<()> {
    let d = dir("last-goes");
    for (n, mode) in ["DELETE", "WAL"].into_iter().flat_map(|m| (0..6).map(move |n| (n, m))) {
        let path = d.join(format!("{mode}{n}.db"));
        let folder = beside(&path, "-journal");
        let first = Connection::open(&path)?;
        first.pragma_update_and_check(None, "journal_mode", mode, |_| Ok(()))?;
        first.execute_batch("CREATE TABLE t(x, b); INSERT INTO t VALUES (1, NULL)")?;
        let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut all = vec![Some(first), Some(Connection::open(&path)?), Some(ro)];
        for c in all.iter().flatten() {
            assert_eq!(count(c)?, 1);
        }
        let p = path.clone();
        let r = std::thread::spawn(move || {
            let c = Connection::open(&p).unwrap();
            c.execute_batch("PRAGMA cache_size = 5; BEGIN IMMEDIATE").unwrap();
            c.execute_batch("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 200) INSERT INTO t SELECT 2, zeroblob(900) FROM n").unwrap();
            let _open = c;
            std::panic::resume_unwind(Box::new(()));
        })
        .join();
        assert!(r.is_err() && folder.is_dir());
        assert_eq!(count(all[2].as_ref().unwrap())?, 1);
        for (k, i) in [n % 3, (n + 1 + n / 3) % 3, (n + 2 - n / 3) % 3].into_iter().enumerate() {
            assert!(folder.is_dir(), "{mode} {n} {k}");
            assert_eq!(probe(&path), "err Some(DatabaseBusy)");
            for c in all.iter().flatten().filter(|c| c.is_readonly("main") == Ok(false)) {
                c.execute("INSERT INTO t VALUES (3, NULL)", [])?;
                c.execute("DELETE FROM t WHERE x = 3", [])?;
            }
            for c in all.iter().flatten() {
                assert_eq!(count(c)?, 1);
            }
            all[i] = None;
            if all.iter().flatten().all(|c| c.is_readonly("main") == Ok(true)) {
                break;
            }
        }
        drop(all);
        assert!(!folder.exists());
        // (one that only reads leaves the log, for who writes next)
        assert_eq!(probe_released(&path), "ok 1");
        assert_eq!(names(&d), [format!("{mode}{n}.db")]);
        std::fs::remove_file(&path).unwrap();
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Threads with a connection each, which write, read, copy the log and leave
/// transactions, while a program that tidies up removes the folder all the
/// time: nothing is lost, and nobody is refused for good.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn a_pool_whose_folder_is_removed() -> Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
    let d = dir("pool-tidied");
    for mode in ["WAL", "DELETE"] {
        let path = d.join(format!("{mode}.db"));
        let folder = beside(&path, "-journal");
        let open = || -> Result<Connection> {
            let c = Connection::open(&path)?;
            c.busy_timeout(Duration::from_secs(20))?;
            Ok(c)
        };
        let keeps = open()?;
        keeps.pragma_update_and_check(None, "journal_mode", mode, |_| Ok(()))?;
        keeps.execute_batch("CREATE TABLE t(x); CREATE TABLE n(v); INSERT INTO n VALUES (0)")?;
        let (stop, told) = (AtomicBool::new(false), AtomicI64::new(0));
        std::thread::scope(|s| {
            let tidies = s.spawn(|| {
                let (mut removed, mut n) = (0, 0);
                while !stop.load(Relaxed) {
                    removed += std::fs::remove_dir(&folder).is_ok() as u32;
                    // (who finds it gone makes it again, is refused once, and
                    // tries again after up to 100 ms: twice in the long pause)
                    n += 1;
                    std::thread::sleep(Duration::from_millis(if n % 4 == 0 { 250 } else { 20 }));
                }
                removed
            });
            let all: Vec<_> = (0..4)
                .map(|k| {
                    let (open, told) = (&open, &told);
                    s.spawn(move || -> Result<()> {
                        let mut c = open()?;
                        for i in 0..150 {
                            // (a reader whose folder went may be refused to write on)
                            let t = c.transaction_with_behavior(::ox_rusqlite::TransactionBehavior::Immediate);
                            let r = t.and_then(|t| {
                                t.execute("INSERT INTO t VALUES (?1)", [i])?;
                                t.execute("UPDATE n SET v = v + 1", [])?;
                                t.commit()
                            });
                            match r {
                                Ok(()) => drop(told.fetch_add(1, Relaxed)),
                                // (14: it went between the lock and the journal)
                                e => assert!(matches!(code(e) & 0xff, 5 | 14)),
                            }
                            c.query_row("SELECT (SELECT count(*) FROM t) = (SELECT v FROM n)", [], |r| r.get::<_, bool>(0)).map(|same| assert!(same))?;
                            if i % 20 == k {
                                c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
                            }
                            if i % 50 == 49 {
                                c = open()?;
                            }
                        }
                        Ok(())
                    })
                })
                .collect();
            let all: Vec<_> = all.into_iter().map(|t| t.join()).collect();
            stop.store(true, Relaxed);
            all.into_iter().for_each(|r| r.unwrap().unwrap());
            assert!(tidies.join().unwrap() > 0);
        });
        assert!(told.load(Relaxed) > 300, "{mode} {told:?}");
        assert_eq!(count(&keeps)?, told.load(Relaxed));
        keeps.execute("INSERT INTO t VALUES (0)", [])?;
        assert_eq!(count(&open()?)?, told.load(Relaxed) + 1);
        drop(keeps);
        assert!(!folder.exists());
        std::fs::remove_file(&path).unwrap();
        assert!(names(&d).is_empty());
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A large transaction that is rolled back leaves frames in the log, which are
/// nobody's commit: when the folder is made again after that, writes go on.
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn a_transaction_rolled_back_is_no_other_programs() -> Result<()> {
    let d = dir("rolled-back");
    let path = d.join("a.db");
    let db = Connection::open(&path)?;
    db.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
    db.execute_batch("PRAGMA cache_size = 5; CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    let size = || std::fs::metadata(beside(&path, "-wal")).unwrap().len();
    for n in 1..4 {
        let before = size();
        db.execute_batch("BEGIN; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300) INSERT INTO t SELECT zeroblob(3000) FROM n; ROLLBACK")?;
        assert!(n > 1 || size() > before + 100_000);
        std::fs::remove_dir(beside(&path, "-journal")).unwrap();
        db.execute("INSERT INTO t VALUES (2)", [])?;
        assert_eq!(count(&db)?, n + 1);
    }
    drop(db);
    assert_eq!(count(&Connection::open(&path)?)?, 4);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A program in C was killed in a transaction. A connection that rolls that back
/// and writes in the same transaction has a journal that is there if it is
/// killed too, in every journal mode.
#[cfg(target_os = "linux")]
#[test]
fn a_transaction_after_a_rollback_has_a_journal() -> Result<()> {
    let d = dir("after-rollback");
    let live = d.join("live.db");
    let sum = |c: &Connection| c.query_row("SELECT sum(v) FROM t", [], |r| r.get::<_, i64>(0));
    let update = |v: i32| format!("PRAGMA cache_size = 10; BEGIN IMMEDIATE; UPDATE t SET v = {v}, b = zeroblob(900 + {v})");
    let db = Connection::open(&live)?;
    db.execute_batch(
        "CREATE TABLE t(v, b);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 300) INSERT INTO t SELECT 1, zeroblob(900) FROM n",
    )?;
    for mode in ["DELETE", "TRUNCATE", "PERSIST"] {
        let path = d.join(format!("{mode}.db"));
        std::fs::copy(&live, &path).unwrap();
        let c = Connection::open(uri(&path))?;
        c.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |_| Ok(()))?;
        assert_eq!(sum(&c)?, 300);
        // (the state in the middle of a transaction, the journal where C has it)
        db.execute_batch(&update(2))?;
        std::fs::write(&path, std::fs::read(&live).unwrap()).unwrap();
        let journal = beside(&path, "-journal");
        let _ = std::fs::remove_file(&journal);
        std::fs::copy(journal_of(&live), &journal).unwrap();
        db.execute_batch("ROLLBACK")?;
        // (the time at which it was written is looked at)
        std::thread::sleep(Duration::from_millis(50));

        c.execute_batch(&update(3))?;
        let copy = d.join("copy.db");
        std::fs::copy(&path, &copy).unwrap();
        std::fs::copy(journal_of(&path), beside(&copy, "-journal")).unwrap();
        assert_eq!(sum(&Connection::open(&copy)?)?, 300, "{mode}");
        c.execute_batch("COMMIT")?;
        assert_eq!(sum(&c)?, 900, "{mode}");
        drop(c);
        std::fs::remove_file(&copy).unwrap();
    }
    drop(db);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A database without pages does not keep a program in C out in every journal
/// mode. One that has come, committed and gone while a transaction here had read
/// that there are no pages keeps what it wrote: the transaction is refused, and
/// the next one finds it. (Its database is copied over the file: such a program
/// leaves neither a lock nor a journal.)
#[cfg(all(target_os = "linux", not(feature = "byte_range_locks")))]
#[test]
fn a_commit_to_a_file_without_pages_is_not_written_over() -> Result<()> {
    let d = dir("no-pages");
    let theirs = d.join("theirs.db");
    Connection::open(&theirs)?.execute_batch("CREATE TABLE theirs(x); INSERT INTO theirs VALUES (1)")?;
    let theirs = std::fs::read(theirs).unwrap();
    for (i, begun) in ["SELECT * FROM sqlite_schema", "CREATE TABLE mine(x)"].into_iter().enumerate() {
        for by in ["", "?vfs=unix"] {
            let path = d.join(format!("{i}{}.db", by.len()));
            let db = Connection::open(format!("file:{}{by}", path.display()))?;
            db.busy_timeout(Duration::ZERO)?;
            db.execute_batch(&format!("BEGIN; {begun}"))?;
            std::fs::write(&path, &theirs).unwrap();
            let ends = db.execute_batch("CREATE TABLE IF NOT EXISTS mine(x); COMMIT");
            assert_eq!(code(ends) & 0xff, 5, "{begun} {by}");
            db.execute_batch("ROLLBACK")?;
            assert_eq!(db.query_row("SELECT x FROM theirs", [], |r| r.get::<_, i64>(0))?, 1);
            // (its own first pages are nobody else's, also while it reads on)
            db.execute_batch("CREATE TABLE mine(x); INSERT INTO mine VALUES (1)")?;
            drop(db);
            let db = Connection::open(&path)?;
            assert_eq!(db.query_row("SELECT count(*) FROM theirs, mine", [], |r| r.get::<_, i64>(0))?, 1);
        }
    }
    let db = Connection::open(d.join("own.db"))?;
    db.execute_batch("BEGIN; CREATE TABLE t(x); INSERT INTO t VALUES (1), (2); COMMIT")?;
    let mut s = db.prepare("SELECT x FROM t")?;
    let mut rows = s.query([])?;
    assert!(rows.next()?.is_some());
    db.execute_batch("INSERT INTO t VALUES (3)")?;
    drop(rows);
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}
