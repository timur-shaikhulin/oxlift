//! A library instance moves between threads (D31): a
//! `capi::Library` and a `Connection` (with the closures they hold) are
//! `Send`; one thread at a time uses an instance. The connections of one
//! database file share its instance and take turns (D46), on any thread;
//! separate Level 1 instances exclude each other as processes do. Safe
//! code only.
#![forbid(unsafe_code)]

use ::ox_sqlite::*;
use ::ox_rusqlite::functions::FunctionFlags;
use ::ox_rusqlite::{Connection, OpenFlags, Result};
use std::time::Duration;

fn is_send<T: Send>() {}

#[test]
fn instances_are_send() {
    is_send::<Library>();
    is_send::<Connection>();
    is_send::<::ox_rusqlite::Error>();
}

#[test]
fn a_connection_moves_between_threads() -> Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    let offset = 40;
    db.create_scalar_function("plus", 1, FunctionFlags::default(), move |ctx| Ok(ctx.get::<i64>(0)? + offset))?;
    // used on another thread, closures and all, and given back
    let db = std::thread::spawn(move || -> Result<Connection> {
        db.execute("INSERT INTO t VALUES (plus(2))", [])?;
        Ok(db)
    })
    .join()
    .unwrap()?;
    assert_eq!(db.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 43);
    Ok(())
}

#[test]
fn instances_on_threads_share_a_file() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-send-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shared.db");
    Connection::open(&path)?.execute_batch("CREATE TABLE t(thread, n)")?;
    let threads: Vec<_> = (0..4)
        .map(|k| {
            let path = path.clone();
            std::thread::spawn(move || -> Result<()> {
                let db = Connection::open(&path)?;
                db.busy_timeout(Duration::from_secs(30))?;
                for n in 0..25 {
                    db.execute("INSERT INTO t VALUES (?1, ?2)", (k, n))?;
                }
                Ok(())
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap()?;
    }
    let db = Connection::open(&path)?;
    assert_eq!(db.query_row("SELECT count(*), count(DISTINCT thread) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?, (100, 4));
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

#[test]
fn wal_shared_between_connections() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-wal-conn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("wal.db");

    let a = Connection::open(&path)?;
    assert_eq!(a.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))?, "wal");
    a.execute_batch("CREATE TABLE t(x INTEGER); INSERT INTO t VALUES (1)")?;

    let b = Connection::open(&path)?;
    assert_eq!(b.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    b.execute("INSERT INTO t VALUES (2)", [])?;

    assert_eq!(a.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    a.execute("INSERT INTO t VALUES (3)", [])?;
    assert_eq!(b.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 6);

    let ro = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(ro.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 6);
    a.execute("INSERT INTO t VALUES (4)", [])?;
    assert_eq!(ro.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 10);
    assert_eq!(ro.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");

    drop((ro, b, a));
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn wal_instances_on_threads() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-wal-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shared_wal.db");

    let init = Connection::open(&path)?;
    assert_eq!(init.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0))?, "wal");
    init.execute_batch("CREATE TABLE t(thread INTEGER, n INTEGER)")?;
    drop(init);

    let threads: Vec<_> = (0..4)
        .map(|k| {
            let path = path.clone();
            std::thread::spawn(move || -> Result<()> {
                let db = Connection::open(&path)?;
                db.busy_timeout(Duration::from_secs(30))?;
                let mut prev = 0i64;
                for n in 0..25 {
                    db.execute("INSERT INTO t VALUES (?1, ?2)", (k, n))?;
                    let cnt: i64 = db.query_row("SELECT count(*) FROM t", [], |r| r.get(0))?;
                    assert!(cnt > prev && cnt <= 100);
                    prev = cnt;
                }
                Ok(())
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap()?;
    }

    let db = Connection::open(&path)?;
    assert_eq!(
        db.query_row("SELECT count(*), count(DISTINCT thread) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?,
        (100, 4)
    );
    assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn pragma_mmap_reads_safely() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-mmap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mmap.db");

    let payload = vec![0xABu8; 4096];
    let db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE m(id INTEGER PRIMARY KEY, txt TEXT, bin BLOB)")?;
    db.execute("INSERT INTO m VALUES (1, 'hello-mmap', ?1)", [&payload])?;
    drop(db);

    let db = Connection::open(&path)?;
    // the pragma answers as C's; the safe engine maps no file (its runtime
    // refuses MAP_SHARED, D50), so SQLite reads through the file
    let mmap_sz: i64 = db.query_row("PRAGMA mmap_size = 10485760", [], |r| r.get(0))?;
    assert_eq!(mmap_sz, 10485760);
    let (txt, bin): (String, Vec<u8>) = db.query_row("SELECT txt, bin FROM m WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    assert_eq!(txt, "hello-mmap");
    assert_eq!(bin, payload);

    {
        let (mut l, raw_db) = db.capi();
        let sql = b"SELECT txt, bin FROM m WHERE id = 1";
        let (stmt, _) = l.sqlite3_prepare_v2(raw_db, Some(sql)).unwrap();
        let stmt = stmt.unwrap();
        assert_eq!(l.sqlite3_step(stmt), Ok(Step::Row));
        assert_eq!(l.sqlite3_column_text(stmt, 0).unwrap().to_str().unwrap(), "hello-mmap");
        assert_eq!(l.sqlite3_column_blob(stmt, 1).unwrap(), payload.as_slice());
        l.sqlite3_finalize(stmt).unwrap();
    }

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn wal_two_connections_and_threads_coherent() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-send-wal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("wal.db");

    let writer = Connection::open(&path)?;
    writer.busy_timeout(Duration::from_secs(5))?;
    assert_eq!(writer.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?, "wal");
    writer.execute_batch("CREATE TABLE t(x INTEGER); INSERT INTO t VALUES (1);")?;

    let reader = Connection::open(&path)?;
    reader.busy_timeout(Duration::from_secs(5))?;
    assert_eq!(reader.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 1);

    let (tx_w, rx_r) = std::sync::mpsc::channel();
    let (tx_r, rx_w) = std::sync::mpsc::channel();

    let th_w = std::thread::spawn(move || -> Result<()> {
        writer.execute("INSERT INTO t VALUES (2)", [])?;
        tx_w.send(()).unwrap();
        rx_w.recv().unwrap();
        // Hold WAL frames / write while reader has an active read snapshot, exercising aReadMark/shm sync.
        writer.execute("INSERT INTO t VALUES (4)", [])?;
        tx_w.send(()).unwrap();
        rx_w.recv().unwrap();
        writer.pragma_query(None, "wal_checkpoint", |_| Ok(()))?;
        Ok(())
    });

    rx_r.recv().unwrap();
    assert_eq!(reader.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    // Open a read snapshot before writer appends 4.
    reader.execute_batch("BEGIN")?;
    assert_eq!(reader.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    tx_r.send(()).unwrap();
    rx_r.recv().unwrap();
    // Snapshot isolation still sees 3 until committed.
    assert_eq!(reader.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    reader.execute_batch("COMMIT")?;
    assert_eq!(reader.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 7);
    tx_r.send(()).unwrap();

    th_w.join().unwrap()?;
    assert_eq!(reader.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 7);
    drop(reader);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn pragma_mmap_size_and_vacuum_shrink_no_sigbus() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-send-mmap-vac-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("vac.db");

    let db = Connection::open(&path)?;
    db.execute_batch("PRAGMA mmap_size = 67108864; CREATE TABLE big(id INTEGER PRIMARY KEY, pad BLOB);")?;
    let big = vec![0x5Au8; 64 * 1024];
    for i in 1..=6 {
        db.execute("INSERT INTO big VALUES (?1, ?2)", (i, &big))?;
    }
    let sz: i64 = db.query_row("SELECT sum(length(pad)) FROM big", [], |r| r.get(0))?;
    assert_eq!(sz, 6 * 64 * 1024);

    // Shrink DB sharply via DELETE + VACUUM while mmap_size remains non-zero.
    db.execute_batch("DELETE FROM big WHERE id > 1; VACUUM;")?;
    assert_eq!(db.query_row("SELECT count(*), sum(length(pad)) FROM big", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?, (1, 64 * 1024));
    assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");

    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
