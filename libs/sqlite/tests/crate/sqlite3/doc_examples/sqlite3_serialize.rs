use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE t(x); INSERT INTO t VALUES (42)", None)?;
    // a copy of the database's bytes, in the library's memory
    let (image, size) = lib.sqlite3_serialize(db, Some("main"), SerializeFlags(0));
    let image = image.expect("a copy");
    let bytes = lib.alloc_bytes(image, size as usize).to_vec();
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
    lib.sqlite3_free(image);
    lib.sqlite3_close(db)?;
    Ok(())
}
