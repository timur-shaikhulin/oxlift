//! Parameters: bound by position and by name.
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE person(name TEXT, age INTEGER)", None)?;
    let stmt = lib.sqlite3_prepare_v2(db, Some(b"INSERT INTO person VALUES (?1, :age)"))?.0.unwrap();
    lib.sqlite3_bind_text(stmt, 1, Some(b"Ada"))?;
    let age = lib.sqlite3_bind_parameter_index(stmt, ":age");
    lib.sqlite3_bind_int64(stmt, age, 36)?;
    assert_eq!(lib.sqlite3_step(stmt)?, Step::Done);
    lib.sqlite3_finalize(stmt)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
