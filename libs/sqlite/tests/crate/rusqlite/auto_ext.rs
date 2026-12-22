//! rusqlite's `auto_extension` in a test binary of its own: the
//! list is the process's, so every connection opened while one is
//! registered runs it.
#![forbid(unsafe_code)]

use ::ox_rusqlite::auto_extension::{AutoExtension, cancel_auto_extension, register_auto_extension, reset_auto_extension};
use ::ox_rusqlite::{Connection, Error, Result};
use std::sync::atomic::{AtomicUsize, Ordering};

static RUNS: AtomicUsize = AtomicUsize::new(0);

fn count(db: Connection) -> Result<()> {
    RUNS.fetch_add(1, Ordering::SeqCst);
    // the connection is the new one's, lent: SQL runs on it, and dropping
    // (or closing) it leaves the new connection open
    db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS ext_was_here(x)")?;
    db.close().map_err(|(_, e)| e)
}

fn timeout(db: Connection) -> Result<()> {
    db.execute_batch("PRAGMA busy_timeout = 4321")
}

fn refuse(_: Connection) -> Result<()> {
    Err(Error::ModuleError("not today".into()))
}

#[test]
fn automatic_extensions() -> Result<()> {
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

    // a busy timeout it sets is the new connection's
    register_auto_extension(timeout)?;
    let db = Connection::open_in_memory()?;
    assert_eq!(db.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))?, 4321);
    assert!(cancel_auto_extension(timeout));

    register_auto_extension(refuse)?;
    let e = Connection::open_in_memory().unwrap_err();
    assert_eq!(e.to_string(), "automatic extension loading failed: not today");
    assert_eq!(e.sqlite_extended_error_code(), Some(1));
    reset_auto_extension();
    Connection::open_in_memory()?;
    Ok(())
}
