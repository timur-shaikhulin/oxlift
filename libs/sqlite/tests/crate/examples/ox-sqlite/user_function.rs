//! A function written in Rust, called from SQL.
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_create_function_v2(
        db,
        "halve",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
            let v = l.sqlite3_value_double(args[0]);
            l.sqlite3_result_double(ctx.unwrap(), v / 2.0);
        })),
        None,
        None,
    )?;
    let stmt = lib.sqlite3_prepare_v2(db, Some(b"SELECT halve(5)"))?.0.unwrap();
    lib.sqlite3_step(stmt)?;
    println!("halve(5) = {}", lib.sqlite3_column_double(stmt, 0));
    lib.sqlite3_finalize(stmt)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
