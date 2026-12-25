//! Rows into structs.
use ox_sqlite::*;

struct Person {
    id: i64,
    name: String,
}

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE person(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO person(name) VALUES ('Ada'), ('Alan')", None)?;
    let stmt = lib.sqlite3_prepare_v2(db, Some(b"SELECT id, name FROM person ORDER BY id"))?.0.unwrap();
    let mut people = Vec::new();
    while lib.sqlite3_step(stmt)? == Step::Row {
        let name = lib.sqlite3_column_text(stmt, 1).map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
        people.push(Person { id: lib.sqlite3_column_int64(stmt, 0), name });
    }
    lib.sqlite3_finalize(stmt)?;
    for person in &people {
        println!("{}: {}", person.id, person.name);
    }
    lib.sqlite3_close(db)?;
    Ok(())
}
