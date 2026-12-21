//! Connections across threads: one library, its connections taking turns.
use ox_sqlite::*;
use std::sync::{Arc, Mutex};

fn main() -> Result<()> {
    let lib = Arc::new(Mutex::new(Library::new()));
    let db = lib.lock().unwrap().sqlite3_open(":memory:")?;
    lib.lock().unwrap().sqlite3_exec(db, "CREATE TABLE hit(thread INTEGER)", None)?;
    let workers: Vec<_> = (0..4)
        .map(|t| {
            let lib = lib.clone();
            std::thread::spawn(move || -> Result<()> {
                for _ in 0..10 {
                    lib.lock().unwrap().sqlite3_exec(db, format!("INSERT INTO hit VALUES ({t})"), None)?;
                }
                Ok(())
            })
        })
        .collect();
    for w in workers {
        w.join().expect("a thread")?;
    }
    lib.lock().unwrap().sqlite3_close(db)?;
    Ok(())
}
