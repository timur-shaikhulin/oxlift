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
