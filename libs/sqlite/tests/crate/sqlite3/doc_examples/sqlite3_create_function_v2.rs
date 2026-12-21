use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    // a function of one argument, written as a closure
    lib.sqlite3_create_function_v2(
        db,
        "twice",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let v = l.sqlite3_value_int64(args[0]);
            l.sqlite3_result_int64(ctx.unwrap(), 2 * v);
        })),
        None,
        None,
    )?;
    let (stmt, _) = lib.sqlite3_prepare_v2(db, Some(b"SELECT twice(21)"))?;
    let stmt = stmt.expect("a statement");
    assert_eq!(lib.sqlite3_step(stmt)?, Step::Row);
    assert_eq!(lib.sqlite3_column_int64(stmt, 0), 42);
    lib.sqlite3_finalize(stmt)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
