//! rusqlite's `auto_extension` in a test binary of its own: the
//! list is the process's, so every connection opened while one is
//! registered runs it.
#![forbid(unsafe_code)]

use ::ox_rusqlite::auto_extension::{AutoExtension, cancel_auto_extension, register_auto_extension, reset_auto_extension};
use ::ox_rusqlite::{Connection, Error, Result};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

static RUNS: AtomicUsize = AtomicUsize::new(0);

/// The list for one test at a time, empty.
fn list() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    reset_auto_extension();
    one
}

fn count(db: Connection) -> Result<()> {
    RUNS.fetch_add(1, Ordering::SeqCst);
    // the connection is the new one's, lent: SQL runs on it, and dropping
    // (or closing) it leaves the new connection open
    db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS ext_was_here(x)")?;
    db.close().map_err(|(_, e)| e)
}

static TIMEOUT: AtomicI64 = AtomicI64::new(-1);

fn busy_timeout(db: &Connection) -> Result<i64> {
    db.query_row("PRAGMA busy_timeout", [], |r| r.get(0))
}

fn timeout_pragma(db: Connection) -> Result<()> {
    TIMEOUT.store(busy_timeout(&db)?, Ordering::SeqCst);
    db.execute_batch("PRAGMA busy_timeout = 4321")?;
    assert_eq!(busy_timeout(&db)?, 4321);
    Ok(())
}

fn timeout_call(db: Connection) -> Result<()> {
    db.busy_timeout(std::time::Duration::from_millis(77))
}

fn handler(mut db: Connection) -> Result<()> {
    db.busy_handler(Some(|_| false))
}

static CALLS: AtomicUsize = AtomicUsize::new(0);

fn progress(mut db: Connection) -> Result<()> {
    db.progress_handler(
        1000,
        Some(|| {
            CALLS.fetch_add(1, Ordering::SeqCst);
            false
        }),
    )
}

fn fails(message: Option<&str>) -> Result<()> {
    Err(Error::SqliteFailure(::ox_rusqlite::ffi::Error::new(2067), message.map(str::to_owned)))
}

fn refuse(_: Connection) -> Result<()> {
    Err(Error::ModuleError("not today".into()))
}

#[test]
fn automatic_extensions() -> Result<()> {
    let _one = list();
    register_auto_extension(count)?;
    register_auto_extension(count)?; // (once)
    let db = Connection::open_in_memory()?;
    assert_eq!(RUNS.load(Ordering::SeqCst), 1);
    let n: i64 = db.query_row("SELECT count(*) FROM temp.sqlite_master WHERE name = 'ext_was_here'", [], |r| r.get(0))?;
    assert_eq!(n, 1);
    let ax: AutoExtension = count;
    assert!(cancel_auto_extension(ax));
    assert!(!cancel_auto_extension(ax));
    let _db2 = Connection::open_in_memory()?;
    assert_eq!(RUNS.load(Ordering::SeqCst), 1);

    register_auto_extension(refuse)?;
    let e = Connection::open_in_memory().unwrap_err();
    assert_eq!(e.to_string(), "automatic extension loading failed: not today");
    assert_eq!(e.sqlite_extended_error_code(), Some(1));
    reset_auto_extension();
    Connection::open_in_memory()?;
    Ok(())
}

/// The text of an extension's error, as in rusqlite 0.44
/// (`init_auto_extension` in src/auto_extension.rs with `to_sqlite_error` in
/// src/error.rs): with a NUL it is lost, as an empty one or none is empty; its
/// code stays.
#[test]
fn the_text_of_an_extensions_error() -> Result<()> {
    let _one = list();
    let all: [(AutoExtension, i32, &str); 5] = [
        (|_| fails(Some("plain")), 2067, "plain"),
        (|_| fails(Some("")), 2067, ""),
        (|_| fails(Some("a\0b")), 2067, ""),
        (|_| fails(None), 2067, ""),
        (|_| Err(Error::ModuleError("a\0b".into())), 1, ""),
    ];
    for (ax, code, text) in all {
        reset_auto_extension();
        register_auto_extension(ax)?;
        let e = Connection::open_in_memory().unwrap_err();
        assert_eq!(e.to_string(), format!("automatic extension loading failed: {text}"));
        assert_eq!(e.sqlite_extended_error_code(), Some(code));
    }
    reset_auto_extension();
    Connection::open_in_memory()?;
    Ok(())
}

/// The 5 seconds of a new connection are set once the extensions have run,
/// in the place of what they set (ox-sqlite issue 119).
#[test]
fn a_busy_timeout_of_an_extension_does_not_stay() -> Result<()> {
    let _one = list();
    for ax in [timeout_pragma as AutoExtension, timeout_call, handler] {
        register_auto_extension(ax)?;
        assert_eq!(busy_timeout(&Connection::open_in_memory()?)?, 5000);
        assert!(cancel_auto_extension(ax));
    }
    // (the extension itself had none)
    assert_eq!(TIMEOUT.load(Ordering::SeqCst), 0);
    Ok(())
}

/// An interrupt handle leaves the progress handler of an extension
/// (ox-sqlite issue 118).
#[test]
fn a_progress_handler_of_an_extension_stays() -> Result<()> {
    let _one = list();
    let count = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000) SELECT sum(i) FROM n";
    let calls = |db: &Connection| -> Result<usize> {
        CALLS.store(0, Ordering::SeqCst);
        db.query_row(count, [], |r| r.get::<_, i64>(0))?;
        Ok(CALLS.load(Ordering::SeqCst))
    };
    register_auto_extension(progress)?;
    let mut db = Connection::open_in_memory()?;
    let alone = calls(&db)?;
    assert!(alone > 10, "{alone}");
    let handle = db.get_interrupt_handle();
    let watched = calls(&db)?;
    assert!(watched.abs_diff(alone) <= 1, "{alone} {watched}");
    // the connection's own takes its place, and none removes it
    db.progress_handler(1000, None::<fn() -> bool>)?;
    assert_eq!(calls(&db)?, 0);
    // (the handle still interrupts)
    db.progress_handler(
        1000,
        Some(move || {
            handle.interrupt();
            false
        }),
    )?;
    let e = calls(&db).unwrap_err();
    assert_eq!(e.sqlite_error_code(), Some(::ox_rusqlite::ErrorCode::OperationInterrupted));
    reset_auto_extension();
    Ok(())
}

static LENT: Mutex<Option<Connection>> = Mutex::new(None);

fn keep(db: Connection) -> Result<()> {
    *LENT.lock().unwrap() = Some(db);
    Ok(())
}

/// An extension may keep the connection it was lent, and give it to another
/// thread: the two take turns then. Or to a closure that the library lets go of
/// in a call of that very connection.
#[test]
fn a_connection_kept_by_an_extension() -> Result<()> {
    let _one = list();
    register_auto_extension(keep as AutoExtension)?;
    let db = Connection::open_in_memory()?;
    cancel_auto_extension(keep as AutoExtension);
    let lent = LENT.lock().unwrap().take().unwrap();
    db.execute_batch("CREATE TABLE t(x)")?;
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let inserts = |c: &Connection| (0..5000).try_for_each(|_| c.execute("INSERT INTO t VALUES (1)", []).map(|_| ()));
        let other = std::thread::spawn(move || (inserts(&lent), lent));
        inserts(&db).unwrap();
        let (r, lent) = other.join().unwrap();
        r.unwrap();
        db.create_scalar_function("f", 0, Default::default(), move |_| Ok(lent.path().is_some())).unwrap();
        db.create_scalar_function("f", 0, Default::default(), |_| Ok(7)).unwrap();
        let n = db.query_row("SELECT count(*) * f() FROM t", [], |r| r.get::<_, i64>(0)).unwrap();
        done.send((n, db.close().is_ok()))
    });
    assert_eq!(ended.recv_timeout(std::time::Duration::from_secs(60)), Ok((70_000, true)));
    Ok(())
}
