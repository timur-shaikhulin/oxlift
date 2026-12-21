//! A database as bytes, and back.
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let db = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(db, "CREATE TABLE t(x); INSERT INTO t VALUES (42)", None)?;
    let (image, size) = lib.sqlite3_serialize(db, Some("main"), SerializeFlags(0));
    let image = image.expect("the bytes");
    let mut bytes = lib.alloc_bytes(image, size as usize).to_vec();
    lib.sqlite3_free(image);
    let copy = lib.sqlite3_open(":memory:")?;
    let flags = DeserializeFlags::SQLITE_DESERIALIZE_FREEONCLOSE | DeserializeFlags::SQLITE_DESERIALIZE_RESIZEABLE;
    lib.sqlite3_deserialize(copy, Some("main"), Some(&mut bytes), size, flags)?;
    lib.sqlite3_exec(copy, "SELECT x FROM t", None)?;
    lib.sqlite3_close(db)?;
    lib.sqlite3_close(copy)?;
    Ok(())
}
