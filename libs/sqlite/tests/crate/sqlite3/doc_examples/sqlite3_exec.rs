use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE fruit(name TEXT, n INTEGER); INSERT INTO fruit VALUES ('apple', 3)", None)?;
    // an error is the library's code, extended code and message
    let e = lib.sqlite3_exec(db, "INSERT INTO nowhere VALUES (1)", None).unwrap_err();
    assert_eq!(e.message.as_deref(), Some("no such table: nowhere"));
    lib.sqlite3_close(db)?;
    Ok(())
}
