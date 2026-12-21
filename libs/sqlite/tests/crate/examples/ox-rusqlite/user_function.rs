//! A function written in Rust, called from SQL.
use ox_rusqlite as rusqlite;

use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, Result};

fn main() -> Result<()> {
    let conn = Connection::open_in_memory()?;
    conn.create_scalar_function("halve", 1, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
        let v: f64 = ctx.get(0)?;
        Ok(v / 2.0)
    })?;
    let x: f64 = conn.query_row("SELECT halve(5)", [], |r| r.get(0))?;
    println!("halve(5) = {x}");
    Ok(())
}
