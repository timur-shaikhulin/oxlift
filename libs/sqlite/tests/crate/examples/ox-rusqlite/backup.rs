//! A backup of a database, while it may be in use.
use ox_rusqlite as rusqlite;

use rusqlite::backup::Backup;
use rusqlite::{Connection, Result};
use std::time::Duration;

fn main() -> Result<()> {
    let src = Connection::open_in_memory()?;
    src.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2), (3)")?;
    let mut dst = Connection::open_in_memory()?;
    {
        let backup = Backup::new(&src, &mut dst)?;
        backup.run_to_completion(5, Duration::from_millis(1), None)?;
    }
    let n: i64 = dst.query_row("SELECT count(*) FROM t", [], |r| r.get(0))?;
    println!("{n} rows copied");
    Ok(())
}
