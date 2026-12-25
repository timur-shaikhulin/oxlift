//! What a program with many databases open for a long time has to give for
//! them: memory (ox-sqlite issue 109) and descriptors (issue 110). As Linux
//! counts it, for the whole process, so each test is a part of this program
//! run again.
#![cfg(target_os = "linux")]

use ox_rusqlite::{Connection, Result};

fn child(name: &str, limits: &str) -> String {
    let out = std::process::Command::new("sh")
        .args(["-c", &format!("{limits} exec \"$0\" \"$@\"")])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture", "--test-threads=1"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name}: {:?}\n{said}", out.status);
    said
}

/// A folder of this process's own, removed at the end.
struct Dir(std::path::PathBuf);
impl Dir {
    fn new() -> Dir {
        let dir = std::env::temp_dir().join(format!("ox-rusqlite-resident-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The process's own memory that is resident, in MiB.
fn resident() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kib = status.split("RssAnon:").nth(1).unwrap().split_whitespace().next().unwrap();
    kib.parse::<u64>().unwrap() >> 10
}

fn small(all: &[Connection]) -> Result<()> {
    for db in all {
        for i in 0..100 {
            assert_eq!(db.query_row("SELECT ?1 + count(*) FROM t WHERE a = 5", [i], |r| r.get::<_, i64>(0))?, i);
        }
    }
    Ok(())
}

#[test]
fn a_large_statement_leaves_no_memory_behind() {
    child("child_large_statements", "");
}
/// Ten databases, each with one large value written and read, then with
/// small statements: they keep little more than their page caches.
#[test]
#[ignore = "run by a_large_statement_leaves_no_memory_behind"]
fn child_large_statements() {
    let dir = Dir::new();
    let all: Vec<Connection> = (0..10).map(|i| Connection::open(dir.0.join(format!("{i}.db"))).unwrap()).collect();
    let before = resident();
    let mut most = 0;
    for (i, db) in all.iter().enumerate() {
        db.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b)").unwrap();
        db.execute("INSERT INTO t VALUES (1, ?1)", [vec![i as u8 + 1; 20_000_000]]).unwrap();
        let sum = db.query_row("SELECT b FROM t", [], |r| Ok(r.get_ref(0)?.as_blob()?.iter().map(|&b| b as usize).sum::<usize>())).unwrap();
        assert_eq!(sum, 20_000_000 * (i + 1));
        most = most.max(resident());
    }
    // (they give it back while they are used, a second or two after a second
    // large statement: what that costs is kept to a small part of the time)
    let start = std::time::Instant::now();
    let after = loop {
        small(&all).unwrap();
        let after = resident();
        if after < before + 100 || start.elapsed().as_secs() > 30 {
            break after;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    // (kept, it was 20 MiB and more for each)
    assert!(after < before + 100, "{before} MiB, at most {most}, then {after}");
    for db in &all {
        assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
        assert_eq!(db.query_row("SELECT length(b) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 20_000_000);
    }
}

#[test]
fn a_database_holds_few_descriptors() {
    // (a database has four: each of them is the one there is no room for once,
    // however many this process was given)
    for n in 197..=200 {
        child("child_opens_until_there_is_no_descriptor", &format!("ulimit -n {n} &&"));
    }
}
/// In WAL mode the database, its log and its index, one each, as SQLite, and
/// on Linux the folder that keeps other programs out;
/// where there is none left, SQLite's error. Those that are open go on, and
/// one is opened again when another is closed.
#[test]
#[ignore = "run by a_database_holds_few_descriptors"]
fn child_opens_until_there_is_no_descriptor() {
    let dir = Dir::new();
    let open = |i: usize| -> Result<Connection> {
        let db = Connection::open(dir.0.join(format!("{i}.db")))?;
        db.query_row("PRAGMA journal_mode = wal", [], |_| Ok(()))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS t(a); INSERT INTO t VALUES (1)")?;
        Ok(db)
    };
    let descriptors = || std::fs::read_dir("/proc/self/fd").unwrap().count();
    let before = descriptors();
    let mut all = vec![open(0).unwrap()];
    let each = 3 + cfg!(not(feature = "byte_range_locks")) as usize;
    assert_eq!(descriptors(), before + each);
    let e = loop {
        match open(all.len()) {
            Ok(db) => all.push(db),
            Err(e) => break e,
        }
    };
    assert!(all.len() > 170 / each, "{} databases", all.len());
    // (the folder's: SQLite asks for a lock then, and has only this for it)
    let code = e.sqlite_error_code().unwrap();
    assert!(code == ox_rusqlite::ErrorCode::CannotOpen || each == 4 && code == ox_rusqlite::ErrorCode::SystemIoFailure, "{e}");
    for db in &all {
        assert_eq!(db.execute("INSERT INTO t VALUES (2)", []).unwrap(), 1);
    }
    let n = all.len();
    all.truncate(n - 2);
    let again = open(n).unwrap();
    assert_eq!(again.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
}

/// Whichever is the file for which there is no descriptor left: it is an error
/// at once, not a lock that is waited for (ox-sqlite issue 255), and those that
/// are open go on.
#[test]
fn without_a_descriptor_nothing_is_waited_for() {
    for n in 60..64 {
        child("child_is_told_at_once", &format!("ulimit -n {n} &&"));
    }
}
#[test]
#[ignore = "run by without_a_descriptor_nothing_is_waited_for"]
fn child_is_told_at_once() {
    use ox_rusqlite::ErrorCode::{CannotOpen, SystemIoFailure};
    for mode in ["delete", "wal"] {
        let dir = Dir::new();
        let open = |i: usize| -> Result<Connection> {
            let db = Connection::open(dir.0.join(format!("{i}.db")))?;
            db.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |_| Ok(()))?;
            db.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES (1)")?;
            Ok(db)
        };
        let mut all = Vec::new();
        let (e, waited) = loop {
            let start = std::time::Instant::now();
            match open(all.len()) {
                Ok(db) => all.push(db),
                Err(e) => break (e, start.elapsed()),
            }
        };
        assert!(all.len() > 5 && matches!(e.sqlite_error_code(), Some(CannotOpen | SystemIoFailure)), "{mode}, {}: {e}", all.len());
        // (the busy timeout is five seconds)
        assert!(waited.as_secs() < 4, "{mode}: {waited:?}");
        // (a journal needs one too)
        all.pop();
        all.pop();
        for db in &all {
            assert_eq!(db.execute("INSERT INTO t VALUES (2)", []).unwrap(), 1, "{mode}");
        }
    }
}

#[test]
#[cfg(feature = "session")]
fn a_changeset_is_not_copied_to_be_read() {
    child("child_reads_a_changeset", "");
}
/// Three iterators of a changeset of 60 MB: each has a piece of it at a time
/// (ox-sqlite issue 203).
#[test]
#[cfg(feature = "session")]
#[ignore = "run by a_changeset_is_not_copied_to_be_read"]
fn child_reads_a_changeset() {
    use ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
    use ox_rusqlite::session::Session;
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b)").unwrap();
    let mut s = Session::new(&db).unwrap();
    s.attach::<&str>(None).unwrap();
    db.execute_batch("WITH n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 60000) INSERT INTO t SELECT i, zeroblob(1000) FROM n").unwrap();
    let all = s.changeset().unwrap();
    let before = resident();
    let mut iterators: Vec<_> = (0..3).map(|_| all.iter().unwrap()).collect();
    for i in &mut iterators {
        let mut n = 0;
        while i.next().unwrap().is_some() {
            n += 1;
        }
        assert_eq!(n, 60_000);
    }
    let after = resident();
    // (not a copy of it for each)
    assert!(after < before + 40, "{before} MiB, then {after}");
}

#[test]
fn a_temporary_file_without_a_descriptor() {
    child("child_has_none_for_a_temporary_file", "ulimit -n 100 &&");
}
/// SQLite's error where a temporary file cannot be opened, not that no folder
/// for it can be found.
#[test]
#[ignore = "run by a_temporary_file_without_a_descriptor"]
fn child_has_none_for_a_temporary_file() {
    let dir = Dir::new();
    let db = Connection::open(dir.0.join("t.db")).unwrap();
    db.query_row("PRAGMA journal_mode=wal", [], |_| Ok(())).unwrap();
    db.execute_batch(
        "PRAGMA temp_store=file; PRAGMA cache_size=10; CREATE TABLE t(a, b UNIQUE);
         WITH n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 2000) INSERT INTO t SELECT i, printf('%0500d', i) FROM n",
    )
    .unwrap();
    let mut full = Vec::new();
    while let Ok(f) = std::fs::File::open("/dev/null") {
        full.push(f);
    }
    // (the copy; what a statement has changed in a transaction)
    for sql in ["VACUUM", "BEGIN; UPDATE t SET b = b || 'y'"] {
        assert_eq!(db.execute_batch(sql).unwrap_err().to_string(), "unable to open database file", "{sql}");
    }
    drop(full);
    db.execute_batch("ROLLBACK; UPDATE t SET b = b || 'y'; VACUUM").unwrap();
    assert_eq!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
}

#[test]
fn a_whole_backup_takes_a_piece_at_a_time() {
    child("child_backs_up_a_large_database", "");
}
/// In one step, with nobody writing: not all of the source in memory, also where
/// no statement keeps it as it is (in a `BEGIN` that has read nothing).
#[test]
#[ignore = "run by a_whole_backup_takes_a_piece_at_a_time"]
fn child_backs_up_a_large_database() {
    use ox_rusqlite::backup::{Backup, StepResult};
    // (the most that was resident since it was last asked, in MiB)
    let most = || {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        status.split("VmHWM:").nth(1).unwrap().split_whitespace().next().unwrap().parse::<u64>().unwrap() >> 10
    };
    let dir = Dir::new();
    let from = Connection::open(dir.0.join("from.db")).unwrap();
    from.execute_batch(
        "PRAGMA synchronous=OFF; CREATE TABLE t(a);
         WITH n(i) AS (VALUES(1) UNION ALL SELECT i + 1 FROM n WHERE i < 40000) INSERT INTO t SELECT zeroblob(4000) FROM n",
    )
    .unwrap();
    for begin in ["", "BEGIN"] {
        from.execute_batch(begin).unwrap();
        let mut to = Connection::open(dir.0.join(format!("to{begin}.db"))).unwrap();
        to.execute_batch("PRAGMA synchronous=OFF").unwrap();
        most();
        let before = most();
        assert_eq!(Backup::new(&from, &mut to).unwrap().step(-1).unwrap(), StepResult::Done);
        let after = most();
        // (it is 160 MB)
        assert!(after < before + 60, "{begin}: {before} MiB, then {after}");
        assert_eq!(to.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 40000);
    }
}
