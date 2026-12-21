//! A database as bytes, and back.
use ox_rusqlite as rusqlite;

use rusqlite::{Connection, Result};

fn main() -> Result<()> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (42)")?;
    let bytes = conn.serialize("main")?.to_vec();
    println!("{} bytes", bytes.len());
    let mut copy = Connection::open_in_memory()?;
    copy.deserialize_read_exact("main", &bytes[..], bytes.len(), false)?;
    let x: i64 = copy.query_row("SELECT x FROM t", [], |r| r.get(0))?;
    println!("x = {x}");
    Ok(())
}
