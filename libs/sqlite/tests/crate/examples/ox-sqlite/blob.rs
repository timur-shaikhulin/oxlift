//! A blob read and written in place.
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE file(data BLOB); INSERT INTO file VALUES (zeroblob(16))", None)?;
    let row = lib.sqlite3_last_insert_rowid(db);
    let blob = lib.sqlite3_blob_open(db, "main", "file", "data", row, 1)?;
    lib.sqlite3_blob_write(blob, b"hello, blob", 0)?;
    let mut buf = [0u8; 11];
    lib.sqlite3_blob_read(blob, &mut buf, 0)?;
    println!("{}", String::from_utf8_lossy(&buf));
    lib.sqlite3_blob_close(blob)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
