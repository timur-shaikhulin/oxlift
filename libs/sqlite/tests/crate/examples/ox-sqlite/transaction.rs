//! A transaction: everything or nothing.
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE account(name TEXT PRIMARY KEY, balance INTEGER); INSERT INTO account VALUES ('a', 100), ('b', 0)", None)?;
    lib.sqlite3_exec(db, "BEGIN", None)?;
    let moved = lib
        .sqlite3_exec(db, "UPDATE account SET balance = balance - 30 WHERE name = 'a'", None)
        .and_then(|()| lib.sqlite3_exec(db, "UPDATE account SET balance = balance + 30 WHERE name = 'b'", None));
    lib.sqlite3_exec(db, if moved.is_ok() { "COMMIT" } else { "ROLLBACK" }, None)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
