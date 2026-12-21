//! Parameters: by position, by name, and from a list.
use ox_rusqlite as rusqlite;

use rusqlite::{named_params, params, params_from_iter, Connection, Result};

fn main() -> Result<()> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch("CREATE TABLE person(name TEXT, age INTEGER)")?;
    conn.execute("INSERT INTO person VALUES (?1, ?2)", params!["Ada", 36])?;
    conn.execute("INSERT INTO person VALUES (:name, :age)", named_params! {":name": "Alan", ":age": 41})?;
    let ages = [36, 41];
    let n: i64 = conn.query_row("SELECT count(*) FROM person WHERE age IN (?1, ?2)", params_from_iter(ages.iter()), |r| r.get(0))?;
    println!("{n} people");
    Ok(())
}
