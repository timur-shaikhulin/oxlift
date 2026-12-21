use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let flags = OpenFlags::SQLITE_OPEN_READWRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_MEMORY;
    let db = lib.sqlite3_open_v2("cache", flags, None)?;
    // wait up to 5 s for a lock another connection holds
    lib.sqlite3_busy_timeout(db, 5000)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
