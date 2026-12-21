use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE t(b BLOB); INSERT INTO t VALUES (zeroblob(8))", None)?;
    // row 1's blob, opened for writing
    let blob = lib.sqlite3_blob_open(db, "main", "t", "b", 1, 1)?;
    lib.sqlite3_blob_write(blob, b"abc", 0)?;
    let mut buf = [0u8; 3];
    lib.sqlite3_blob_read(blob, &mut buf, 0)?;
    assert_eq!(&buf, b"abc");
    lib.sqlite3_blob_close(blob)?;
    lib.sqlite3_close(db)?;
    Ok(())
}
