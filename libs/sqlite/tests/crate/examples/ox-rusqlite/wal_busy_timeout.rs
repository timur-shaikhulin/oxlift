//! Open a database file in WAL mode, waiting up to 5 s for a lock.
use ox_rusqlite as rusqlite;

use rusqlite::{Connection, Result};
use std::time::Duration;

fn main() -> Result<()> {
    let path = std::env::temp_dir().join(format!("cookbook-wal-{}.db", std::process::id()));
    let conn = Connection::open(&path)?;
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("CREATE TABLE IF NOT EXISTS log(msg TEXT); INSERT INTO log VALUES ('hello')")?;
    println!("journal mode: {mode}");
    drop(conn);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    Ok(())
}
