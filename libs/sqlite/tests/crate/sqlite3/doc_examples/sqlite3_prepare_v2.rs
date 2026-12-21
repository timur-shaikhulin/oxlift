use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE fruit(name TEXT, n INTEGER); INSERT INTO fruit VALUES ('apple', 3), ('pear', 4)", None)?;
    let (stmt, _rest) = lib.sqlite3_prepare_v2(db, Some(b"SELECT name, n FROM fruit WHERE n > ?1"))?;
    let stmt = stmt.expect("a statement");
    lib.sqlite3_bind_int64(stmt, 1, 3)?;
    let mut rows = Vec::new();
    while lib.sqlite3_step(stmt)? == Step::Row {
        let name = lib.sqlite3_column_text(stmt, 0).map(|t| t.to_string_lossy().into_owned());
        rows.push((name, lib.sqlite3_column_int64(stmt, 1)));
    }
    assert_eq!(rows, [(Some("pear".to_owned()), 4)]);
    lib.sqlite3_finalize(stmt)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
