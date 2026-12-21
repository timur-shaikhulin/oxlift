//! A backup of a database, a few pages at a time.
use ox_sqlite::*;

fn main() -> Result<()> {
    let mut lib = Library::new();
    let src = lib.sqlite3_open(":memory:")?;
    lib.sqlite3_exec(src, "CREATE TABLE t(x); INSERT INTO t VALUES (1), (2), (3)", None)?;
    let dst = lib.sqlite3_open(":memory:")?;
    let backup = lib.sqlite3_backup_init(dst, "main", src, "main").expect("a backup");
    while lib.sqlite3_backup_step(backup, 5)? == BackupStep::More {}
    lib.sqlite3_backup_finish(backup)?;
    lib.sqlite3_close(src)?;
    lib.sqlite3_close(dst)?;
    Ok(())
}
