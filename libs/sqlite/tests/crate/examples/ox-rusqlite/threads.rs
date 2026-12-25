//! Connections across threads: each thread its own connection to one file
//! (they work at the same time; WAL lets readers read while one writes).
use ox_rusqlite as rusqlite;

use rusqlite::{Connection, Result};
use std::time::Duration;

fn main() -> Result<()> {
    let path = std::env::temp_dir().join(format!("cookbook-threads-{}.db", std::process::id()));
    let conn = Connection::open(&path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE hit(thread INTEGER)")?;
    std::thread::scope(|s| -> Result<()> {
        let workers: Vec<_> = (0..4)
            .map(|t| {
                let path = &path;
                s.spawn(move || -> Result<()> {
                    let conn = Connection::open(path)?;
                    conn.busy_timeout(Duration::from_secs(5))?;
                    for _ in 0..10 {
                        conn.execute("INSERT INTO hit VALUES (?1)", [t])?;
                    }
                    Ok(())
                })
            })
            .collect();
        for w in workers {
            w.join().expect("a thread")?;
        }
        Ok(())
    })?;
    let n: i64 = conn.query_row("SELECT count(*) FROM hit", [], |r| r.get(0))?;
    println!("{n} rows from 4 threads");
    drop(conn);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    Ok(())
}
