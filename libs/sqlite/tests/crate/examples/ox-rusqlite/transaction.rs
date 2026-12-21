//! A transaction: everything or nothing.
use ox_rusqlite as rusqlite;

use rusqlite::{Connection, Result};

fn main() -> Result<()> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("CREATE TABLE account(name TEXT PRIMARY KEY, balance INTEGER)")?;
    conn.execute_batch("INSERT INTO account VALUES ('a', 100), ('b', 0)")?;
    let tx = conn.transaction()?;
    tx.execute("UPDATE account SET balance = balance - 30 WHERE name = 'a'", [])?;
    tx.execute("UPDATE account SET balance = balance + 30 WHERE name = 'b'", [])?;
    tx.commit()?;
    let b: i64 = conn.query_row("SELECT balance FROM account WHERE name = 'b'", [], |r| r.get(0))?;
    println!("b has {b}");
    Ok(())
}
