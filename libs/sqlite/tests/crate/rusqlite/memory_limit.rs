//! Connections in a process whose memory is limited (ox-sqlite issues 26,
//! 39, 40, 49): SQLite opens them and runs its statements there. Each test
//! runs a part of this program again under `ulimit -v`.
#![cfg(target_os = "linux")]

use ox_rusqlite::{Connection, ErrorCode, Result};

/// Runs test `name` of this program in a process of its own, with `limit`
/// MiB of address space beyond what the program itself takes (none: no
/// limit); what it printed.
fn child(name: &str, limit: Option<u64>) -> String {
    let limit = limit
        .map(|mib| {
            let own = child("child_size", None);
            let own: u64 = own.split("VmPeak:").nth(1).unwrap().split_whitespace().next().unwrap().parse().unwrap();
            format!("ulimit -v {} && ", own + (mib << 10))
        })
        .unwrap_or_default();
    let out = std::process::Command::new("sh")
        .args(["-c", &format!("{limit}exec \"$0\" \"$@\"")])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture", "--test-threads=1"])
        // (what the test's own threads take of it, kept small)
        .env("RUST_MIN_STACK", "8388608")
        .env("MALLOC_ARENA_MAX", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name}: {:?}\n{said}", out.status);
    said
}

#[test]
#[ignore = "run by the others"]
fn child_size() {
    println!("{}", std::fs::read_to_string("/proc/self/status").unwrap());
}

fn open(i: usize) -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)")?;
    db.execute("INSERT INTO t VALUES (?1, 'x')", [i as i64])?;
    Ok(db)
}

#[test]
fn many_connections_under_a_limit() {
    child("child_opens_ten", Some(120));
    child("child_opens_forty", Some(1024));
    child("child_opens_forty", Some(4096));
}
#[test]
#[ignore = "run by many_connections_under_a_limit"]
fn child_opens_ten() {
    hold(10);
}
#[test]
#[ignore = "run by many_connections_under_a_limit"]
fn child_opens_forty() {
    hold(40);
}
fn hold(n: usize) {
    let all: Vec<Connection> = (0..n).map(|i| open(i).unwrap_or_else(|e| panic!("{i}: {e}"))).collect();
    for (i, db) in all.iter().enumerate() {
        assert_eq!(db.query_row("SELECT a FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), i as i64);
    }
}

/// Where there is no room for a library for each connection, those to one file
/// share one: the last can do as much as the first.
#[test]
fn many_connections_to_a_file_under_a_limit() {
    child("child_has_a_file_open_250_times", Some(900));
    child("child_has_a_file_open_250_times", Some(3900));
}
#[test]
#[ignore = "run by many_connections_to_a_file_under_a_limit"]
fn child_has_a_file_open_250_times() -> Result<()> {
    let p = std::env::temp_dir().join(format!("ox-memory-many-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let all: Vec<Connection> = (0..250).map(|i| Connection::open(&p).unwrap_or_else(|e| panic!("{i}: {e}"))).collect();
    all[0].execute_batch("PRAGMA synchronous = OFF; CREATE TABLE t(x)")?;
    for (i, c) in all.iter().enumerate() {
        c.execute_batch("PRAGMA synchronous = OFF")?;
        c.execute("INSERT INTO t VALUES (?1)", [i as i64]).unwrap_or_else(|e| panic!("{i}: {e}"));
        let n = c.query_row("SELECT count(*), length(CAST(zeroblob(40000000) || 'x' AS BLOB)) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)));
        assert_eq!(n.unwrap_or_else(|e| panic!("{i}: {e}")), (i as i64 + 1, 40_000_001));
    }
    drop(all);
    let _ = std::fs::remove_file(p);
    Ok(())
}

#[test]
fn no_memory_for_a_connection_is_an_error() {
    child("child_opens_until_an_error", Some(64));
}
#[test]
#[ignore = "run by no_memory_for_a_connection_is_an_error"]
fn child_opens_until_an_error() {
    let mut all = Vec::new();
    let e = loop {
        match open(all.len()) {
            Ok(db) => all.push(db),
            Err(e) => break e,
        }
    };
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::OutOfMemory), "{e}");
    assert!(e.to_string().contains("out of memory"), "{e}");
    // and with some closed there is memory again
    let n = all.len();
    assert!(n > 10, "{n}");
    all.truncate(n / 2);
    all.push(open(n).unwrap());
}

#[test]
fn a_large_statement_under_a_limit() {
    child("child_runs_a_large_statement", Some(1 << 10));
    child("child_runs_a_statement", Some(120));
}
#[test]
#[ignore = "run by a_large_statement_under_a_limit"]
fn child_runs_a_large_statement() {
    makes_a_blob(300_000_000);
}
#[test]
#[ignore = "run by a_large_statement_under_a_limit"]
fn child_runs_a_statement() {
    makes_a_blob(30_000_000);
}
fn makes_a_blob(n: i64) {
    let db = open(0).unwrap();
    assert_eq!(db.query_row(&format!("SELECT length(randomblob({n}))"), [], |r| r.get::<_, i64>(0)).unwrap(), n);
}

/// Threads that open and close at once find no memory missing that another
/// one has only tried, and nothing aborts.
#[test]
fn threads_open_connections_under_a_limit() {
    child("child_opens_in_threads", Some(1 << 10));
}
#[test]
#[ignore = "run by threads_open_connections_under_a_limit"]
fn child_opens_in_threads() {
    let all: Vec<_> = (0..8).map(|t| std::thread::spawn(move || (0..25).for_each(|i| drop(open(t * 100 + i).unwrap())))).collect();
    all.into_iter().for_each(|t| t.join().unwrap());
}

/// A database of 16 KiB pages fills its memory (200 MiB here): each page took
/// two chunks of the heap, and half of the memory was all it held.
#[test]
fn pages_of_16_kib_fill_the_memory() {
    child("child_fills_pages_of_16_kib", Some(400));
}
#[test]
#[ignore = "run by pages_of_16_kib_fill_the_memory"]
fn child_fills_pages_of_16_kib() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA page_size=16384; CREATE TABLE t(x)").unwrap();
    let n = (0..400).take_while(|_| db.execute("INSERT INTO t VALUES (zeroblob(1000000))", []).is_ok()).count();
    assert!((150..400).contains(&n), "{n} MB");
}

/// A write as large as the memory allows: at each size about that (small pages, so
/// that a log has a large index), it
/// is there once or not at all, whatever is refused memory then: a page, a part
/// of the log's index, or a checkpoint by the program's hook, after the commit.
#[test]
fn a_write_at_the_limit_is_done_once_or_not() {
    child("child_writes_at_the_limit", Some(100));
}
#[test]
#[ignore = "run by a_write_at_the_limit_is_done_once_or_not"]
fn child_writes_at_the_limit() -> Result<()> {
    use std::sync::{Arc, atomic::{AtomicU32, Ordering::SeqCst}};
    let d = std::env::temp_dir().join(format!("ox-memory-at-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let calls = Arc::new(AtomicU32::new(0));
    // (the rows of each table, what the write gave, how often the hook was called)
    let write = |mode: &str, pages: i64, checkpoints: bool| -> Result<([i64; 3], Result<usize>, u32)> {
        let p = d.join("w.db");
        std::fs::create_dir_all(&d).unwrap();
        let mut c = Connection::open(&p)?;
        c.execute_batch(&format!(
            "PRAGMA page_size = 1024; PRAGMA journal_mode = {mode}; PRAGMA synchronous = OFF; PRAGMA cache_size = -4000000;
             CREATE TABLE t(b); CREATE TABLE l(x); CREATE TABLE q(a INTEGER PRIMARY KEY AUTOINCREMENT, x);
             CREATE TRIGGER g AFTER INSERT ON t BEGIN INSERT INTO l VALUES (1); INSERT INTO q(x) VALUES (1); END"
        ))?;
        let n = calls.clone();
        c.wal_hook(Some(move |w: &mut ::ox_rusqlite::hooks::Wal<'_>, _| {
            n.fetch_add(1, SeqCst);
            if checkpoints { w.checkpoint() } else { Ok(()) }
        }))?;
        calls.store(0, SeqCst);
        let r = c.execute("INSERT INTO t VALUES (zeroblob(?1))", [pages << 10]);
        let called = calls.load(SeqCst);
        drop(c);
        // (another one, with memory to look)
        let c = Connection::open(&p)?;
        let rows = ["t", "l", "q"].map(|t| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap());
        drop(c);
        std::fs::remove_dir_all(&d).unwrap();
        Ok((rows, r, called))
    };
    // (in pages: the largest that fits and the smallest that does not)
    let (mut fits, mut not) = (1i64 << 10, 64 << 10);
    for (mode, checkpoints) in [("WAL", false), ("WAL", true), ("DELETE", false)] {
        (fits, not) = (fits - 512, not + 512);
        let check = |pages| -> Result<bool> {
            let (rows, r, called) = write(mode, pages, checkpoints)?;
            let what = format!("{mode}, checkpoints: {checkpoints}, {pages} pages: {rows:?} {r:?}, {called} calls");
            assert!(called <= 1, "{what}");
            // (the hook's error comes after the commit, as in SQLite)
            assert!(rows == [1; 3] && (r.is_ok() || checkpoints && called == 1) || rows == [0; 3] && r.is_err(), "{what}");
            assert!(r.as_ref().err().is_none_or(|e| e.sqlite_error_code() == Some(ErrorCode::OutOfMemory)), "{what}");
            Ok(r.is_ok())
        };
        while not - fits > 1 {
            let pages = (fits + not) / 2;
            *(if check(pages)? { &mut fits } else { &mut not }) = pages;
        }
        for k in -2..14 {
            check(fits + 4 * k)?;
        }
    }
    Ok(())
}

/// Text that is written piece by piece, and an error's text: too long for the
/// memory there is, each is an error, and the connection goes on.
#[test]
fn text_there_is_no_memory_for_is_an_error() {
    child("child_writes_long_text", Some(300));
}
#[test]
#[ignore = "run by text_there_is_no_memory_for_is_an_error"]
fn child_writes_long_text() {
    use ox_rusqlite::functions::FunctionFlags;
    use ox_rusqlite::types::{Assign, ToSql};
    #[derive(Debug, Clone, Copy)]
    struct Long;
    impl ToSql for Long {
        fn to_sql(&self, a: Assign<'_>) -> Result<()> {
            let piece = vec![b'x'; 1 << 20];
            // (it does not mind that a piece is refused)
            a.write_text(|w| Ok((0..600).for_each(|_| drop(w.write_all(&piece)))))
        }
    }
    impl std::fmt::Display for Long {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let piece = "x".repeat(1 << 20);
            (0..600).try_for_each(|_| f.write_str(&piece))
        }
    }
    impl std::error::Error for Long {}
    let db = open(1).unwrap();
    let flags = FunctionFlags::SQLITE_UTF8;
    db.create_scalar_function("long", 0, flags, |_| Ok(Long)).unwrap();
    db.create_scalar_function("fails", 0, flags, |_| -> Result<i64> { Err(ox_rusqlite::Error::UserFunctionError(Box::new(Long))) }).unwrap();
    let length = |sql: &str, p: &[&dyn ToSql]| db.query_row(sql, p, |r| r.get::<_, i64>(0));
    // (a function's error that has a text loses its code, as in rusqlite 0.44)
    for (sql, p, code) in [
        ("SELECT length(?1)", &[&Long as &dyn ToSql][..], ErrorCode::OutOfMemory),
        ("SELECT length(long())", &[], ErrorCode::Unknown),
        ("SELECT fails()", &[], ErrorCode::OutOfMemory),
    ] {
        let e = length(sql, p).unwrap_err();
        assert_eq!((e.sqlite_error_code(), e.to_string().as_str()), (Some(code), "out of memory"), "{sql}");
        assert_eq!(length("SELECT length(?1)", &[&"text"]).unwrap(), 4);
    }
}
