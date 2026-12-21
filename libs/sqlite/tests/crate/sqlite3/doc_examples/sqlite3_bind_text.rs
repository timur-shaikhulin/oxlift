use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    let (stmt, _) = lib.sqlite3_prepare_v2(db, Some(b"SELECT upper(?1)"))?;
    let stmt = stmt.expect("a statement");
    // the text is copied into the library
    lib.sqlite3_bind_text(stmt, 1, Some(b"hello"))?;
    assert_eq!(lib.sqlite3_step(stmt)?, Step::Row);
    assert_eq!(lib.sqlite3_column_text(stmt, 0), Some(c"HELLO"));
    lib.sqlite3_finalize(stmt)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
