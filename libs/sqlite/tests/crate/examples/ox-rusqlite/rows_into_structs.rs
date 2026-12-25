//! Rows into structs.
use ox_rusqlite as rusqlite;

use rusqlite::{Connection, Result};

struct Person {
    id: i64,
    name: String,
    email: Option<String>,
}

fn main() -> Result<()> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(
        "CREATE TABLE person(id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT);
         INSERT INTO person(name, email) VALUES ('Ada', 'ada@example.org'), ('Alan', NULL);",
    )?;
    let mut stmt = conn.prepare("SELECT id, name, email FROM person ORDER BY id")?;
    let people = stmt
        .query_map([], |row| Ok(Person { id: row.get(0)?, name: row.get(1)?, email: row.get(2)? }))?
        .collect::<Result<Vec<_>>>()?;
    for p in &people {
        println!("{}: {}, {}", p.id, p.name, p.email.as_deref().unwrap_or("no address"));
    }
    Ok(())
}
