//! Open a database file in WAL mode, waiting up to 5 s for a lock.
use ox_sqlite::*;

fn main() -> Result<()> {
    let path = std::env::temp_dir().join(format!("cookbook-l1-wal-{}.db", std::process::id()));
    let mut lib = Library::new();
    let db = lib.sqlite3_open(path.to_str().unwrap())?;
    lib.sqlite3_exec(db, "PRAGMA journal_mode = WAL", None)?;
    lib.sqlite3_busy_timeout(db, 5000)?;
    lib.sqlite3_exec(db, "CREATE TABLE IF NOT EXISTS log(msg TEXT); INSERT INTO log VALUES ('hello')", None)?;
    lib.sqlite3_close(db)?;
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    Ok(())
}
