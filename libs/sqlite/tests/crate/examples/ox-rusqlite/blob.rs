//! A blob read and written in place, as a file is.
use ox_rusqlite as rusqlite;

use rusqlite::blob::ZeroBlob;
use rusqlite::{Connection, Result};
use std::io::{Read, Seek, SeekFrom, Write};

fn main() -> Result<()> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch("CREATE TABLE file(data BLOB)")?;
    conn.execute("INSERT INTO file VALUES (?1)", [ZeroBlob(16)])?;
    let row = conn.last_insert_rowid();
    let mut blob = conn.blob_open("main", "file", "data", row, false)?;
    blob.write_all(b"hello, blob").expect("a write");
    blob.seek(SeekFrom::Start(0)).expect("a seek");
    let mut buf = [0u8; 11];
    blob.read_exact(&mut buf).expect("a read");
    println!("{}", String::from_utf8_lossy(&buf));
    Ok(())
}
