//! Safe-mode external/stress test suite (`safe_ext`, SAFE-2D):
//! exercises several processes on one WAL file (one at a time: the safe
//! engine keeps a database file to one process, D40, D50), threads
//! on one WAL file (its connections share one instance, D46), real
//! SIGKILL crash recovery, two-way C<->ox-sqlite WAL handover (C refused
//! while ox-sqlite holds the file), PRAGMA mmap_size + VACUUM shrink,
//! fuzzdata*/dbfuzz2 deserialized stress
//! through the public API, hard heap limit OOM fault sweeps, and safe
//! iVersion=2 VFS I/O fault injection sweeps. Zero unsafe code.
#![forbid(unsafe_code)]

use ox_sqlite::*;
use ox_rusqlite::Connection;
use std::collections::HashMap;
use std::env;
use std::ffi::{CStr, CString};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const OK: i32 = SQLITE_OK;

/// C `sqlite3`'s standard error for `sql` on `db` (its output discarded).
fn run_c_shell_err(c_shell: &Path, db: &Path, sql: &str) -> String {
    let out = Command::new(c_shell).args(["-batch", "-noheader"]).arg(db).arg(sql).output().unwrap();
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n").trim().to_owned()
}

fn run_c_shell(c_shell: &Path, db: &Path, sql: &str) -> String {
    let out = Command::new(c_shell)
        .arg("-batch")
        .arg("-noheader")
        .arg(db)
        .arg(sql)
        .output()
        .unwrap_or_else(|e| panic!("failed to run c_shell {}: {e}", c_shell.display()));
    assert!(
        out.status.success(),
        "c_shell failed ({}): stdout={} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n").trim().to_owned()
}

fn mp_wal_worker(db: &Path, role: &str, id: usize, iters: usize) {
    let conn = Connection::open(db).unwrap();
    conn.busy_timeout(Duration::from_millis(20_000)).unwrap();
    match role {
        "writer" => {
            for seq in 1..=iters {
                loop {
                    match conn.execute_batch(&format!(
                        "BEGIN IMMEDIATE; INSERT INTO log(worker, seq, val) VALUES ({id}, {seq}, 'w{id}-{seq}'); COMMIT;"
                    )) {
                        Ok(()) => break,
                        Err(e) if e.to_string().to_ascii_lowercase().contains("locked")
                            || e.to_string().to_ascii_lowercase().contains("busy") =>
                        {
                            let _ = conn.execute_batch("ROLLBACK");
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(e) => panic!("writer {id} seq {seq} failed: {e}"),
                    }
                }
                if seq % 40 == 0 {
                    let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
                }
            }
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
        }
        "reader" => {
            let mut last = 0i64;
            for step in 0..iters {
                let (cnt, min_s, max_s): (i64, i64, i64) = loop {
                    match conn.query_row(
                        "SELECT count(*), COALESCE(min(seq), 0), COALESCE(max(seq), 0) FROM log",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    ) {
                        Ok(v) => break v,
                        Err(e) if e.to_string().to_ascii_lowercase().contains("locked")
                            || e.to_string().to_ascii_lowercase().contains("busy") =>
                        {
                            thread::sleep(Duration::from_millis(1));
                        }
                        Err(e) => panic!("reader {id} step {step} query failed: {e}"),
                    }
                };
                assert!(cnt >= last && cnt >= 1 && min_s >= 0 && max_s >= 0, "reader {id}: cnt={cnt} last={last}");
                last = cnt;
                if step % 20 == 0 {
                    let ok: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).unwrap();
                    assert_eq!(ok, "ok", "reader {id} quick_check failed: {ok}");
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        other => panic!("unknown role: {other}"),
    }
}

fn mp_crash_worker(db: &Path, round: usize) {
    let conn = Connection::open(db).unwrap();
    conn.busy_timeout(Duration::from_millis(10_000)).unwrap();
    conn.execute_batch("PRAGMA synchronous = NORMAL;").unwrap();
    let mut seq = 0usize;
    loop {
        seq += 1;
        conn.execute(
            "INSERT INTO c(round, seq, payload) VALUES (?1, ?2, ?3)",
            (round as i64, seq as i64, format!("round-{round}-seq-{seq}-data")),
        )
        .unwrap();
        if seq == 25 {
            println!("READY");
        }
    }
}

fn verify_crash_db(db: &Path, expected_rounds: usize) -> i64 {
    let conn = Connection::open(db).unwrap();
    let jm: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(jm, "wal", "expected WAL mode after crash");
    let ic: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(ic, "ok", "crash integrity_check failed: {ic}");
    for r in 1..=expected_rounds {
        let (cnt, min_s, max_s, distinct): (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT count(*), COALESCE(min(seq), 0), COALESCE(max(seq), 0), count(DISTINCT seq) FROM c WHERE round = ?1",
                [r as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert!(cnt >= 25, "round {r} lost committed prefix: cnt={cnt}");
        assert_eq!(min_s, 1, "round {r} min_seq={min_s}");
        assert_eq!(cnt, max_s, "round {r} gap detected: cnt={cnt} max_seq={max_s}");
        assert_eq!(cnt, distinct, "round {r} duplicate seq detected");
    }
    conn.query_row("SELECT count(*) FROM c", [], |row| row.get(0)).unwrap()
}

fn cmd_mp_wal_crash(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let exe = env::current_exe().unwrap();

    // 1. Several processes on one WAL file (2 writers x 200 txns + 2 readers x 80
    //    passes): each holds the file while it has it open, the others wait.
    let mp_db = dir.join("mp.db");
    {
        let conn = Connection::open(&mp_db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE log(id INTEGER PRIMARY KEY, worker INTEGER, seq INTEGER, val TEXT);
             INSERT INTO log(worker, seq, val) VALUES (0, 0, 'seed');",
        )
        .unwrap();
    }
    let mut children = Vec::new();
    for &(role, id, iters) in &[("writer", 1usize, 200usize), ("writer", 2, 200), ("reader", 3, 80), ("reader", 4, 80)] {
        let child = Command::new(&exe)
            .args([
                "mp-wal-worker",
                "--db",
                mp_db.to_str().unwrap(),
                "--role",
                role,
                "--id",
                &id.to_string(),
                "--iters",
                &iters.to_string(),
            ])
            .spawn()
            .unwrap();
        children.push((role, id, child));
    }
    for (role, id, mut child) in children {
        let st = child.wait().unwrap();
        assert!(st.success(), "child {role}-{id} failed with {st}");
    }
    {
        let conn = Connection::open(&mp_db).unwrap();
        let ic: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(ic, "ok");
        let total: i64 = conn.query_row("SELECT count(*) FROM log", [], |r| r.get(0)).unwrap();
        assert_eq!(total, 401);
        let _: (i32, i32, i32) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
    }

    // 2. Multi-thread WAL contention (2 writer threads + 2 reader threads).
    let mt_db = dir.join("mt.db");
    {
        let conn = Connection::open(&mt_db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE log(id INTEGER PRIMARY KEY, worker INTEGER, seq INTEGER, val TEXT);
             INSERT INTO log(worker, seq, val) VALUES (0, 0, 'seed');",
        )
        .unwrap();
    }
    let mut handles = Vec::new();
    for &(role, id, iters) in &[("writer", 1usize, 150usize), ("writer", 2, 150), ("reader", 3, 60), ("reader", 4, 60)] {
        let p = mt_db.clone();
        handles.push(thread::spawn(move || mp_wal_worker(&p, role, id, iters)));
    }
    for h in handles {
        h.join().unwrap();
    }
    {
        let conn = Connection::open(&mt_db).unwrap();
        let ic: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(ic, "ok");
        let total: i64 = conn.query_row("SELECT count(*) FROM log", [], |r| r.get(0)).unwrap();
        assert_eq!(total, 301);
        let _: (i32, i32, i32) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
    }

    // 3. Real SIGKILL crash recovery (3 rounds verified by ox-sqlite) + raw unrecovered WAL left for C sqlite3.
    let crash_db = dir.join("crash.db");
    {
        let conn = Connection::open(&crash_db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=100;
             CREATE TABLE c(id INTEGER PRIMARY KEY, round INTEGER, seq INTEGER, payload TEXT);",
        )
        .unwrap();
    }
    let mut total_crash_rows = 0i64;
    for round in 1..=3 {
        let mut child = Command::new(&exe)
            .args([
                "mp-crash-worker",
                "--db",
                crash_db.to_str().unwrap(),
                "--round",
                &round.to_string(),
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        {
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "READY", "crash worker round {round} failed to become READY");
        }
        thread::sleep(Duration::from_millis(25));
        child.kill().unwrap();
        let _ = child.wait();
        total_crash_rows = verify_crash_db(&crash_db, round);
    }
    fs::write(dir.join("crash_count.txt"), format!("{total_crash_rows}\n")).unwrap();

    // Also leave a crashed DB uncheckpointed for C sqlite3.c to recover first.
    let raw_c_db = dir.join("crash_raw_c.db");
    {
        let conn = Connection::open(&raw_c_db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=1000;
             CREATE TABLE c(id INTEGER PRIMARY KEY, round INTEGER, seq INTEGER, payload TEXT);",
        )
        .unwrap();
    }
    let mut child = Command::new(&exe)
        .args(["mp-crash-worker", "--db", raw_c_db.to_str().unwrap(), "--round", "1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "READY");
    }
    thread::sleep(Duration::from_millis(25));
    child.kill().unwrap();
    let _ = child.wait();
    assert!(dir.join("crash_raw_c.db-wal").exists(), "expected live -wal file after SIGKILL");

    println!("mp_wal_crash: mp=401 mt=301 crash_rows={total_crash_rows}");
}

/// Whether the locks are ones C's SQLite sees: not `std`'s on Linux.
const SEEN_BY_C: bool = cfg!(not(target_os = "linux")) || cfg!(feature = "byte_range_locks");
/// What C says of a file that ox-sqlite uses. (Its locks not seen, C finds a
/// guard in the place of the journal. On Windows it cannot read a byte of a file
/// that is locked whole, and tries that before it asks for a lock.)
const C_REFUSED: &str = match (SEEN_BY_C, WHOLE) {
    (false, _) | (_, true) => "disk I/O error",
    _ => "database is locked",
};
/// Whether a lock is Windows' of the whole file.
const WHOLE: bool = cfg!(all(windows, not(feature = "byte_range_locks")));

/// C's shell, which goes on until it is told to end.
struct CShell(std::process::Child, BufReader<std::process::ChildStdout>);

impl CShell {
    fn open(c_shell: &Path, db: &Path) -> CShell {
        let mut c = Command::new(c_shell)
            .args(["-batch", "-noheader"])
            .arg(db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(c.stdout.take().unwrap());
        CShell(c, out)
    }
    /// Runs sql; what it printed.
    fn run(&mut self, sql: &str) -> String {
        use std::io::Write;
        writeln!(self.0.stdin.as_mut().unwrap(), "{sql}\n.print =done=").unwrap();
        let (mut all, mut line) = (String::new(), String::new());
        while self.1.read_line(&mut line).unwrap() > 0 && line.trim_end() != "=done=" {
            all += &line;
            line.clear();
        }
        all.trim_end().to_owned()
    }
    fn end(mut self) {
        drop(self.0.stdin.take());
        self.0.wait().unwrap();
    }
}

/// C's SQLite and ox-sqlite on one file at the same time: whoever has it, the
/// other is refused, and no committed row is lost.
fn cmd_c_beside(dir: &Path, c_shell: &Path) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let text = |c: &Connection, sql: &str| c.query_row(sql, [], |r| r.get::<_, String>(0));
    let busy = |r: Result<usize, ox_rusqlite::Error>| r.is_err_and(|e| e.sqlite_error_code() == Some(ox_rusqlite::ErrorCode::DatabaseBusy));
    for mode in ["wal", "delete"] {
        let db = dir.join(format!("{mode}.db"));
        let beside = |end: &str| dir.join(format!("{mode}.db{end}"));
        let made = format!("PRAGMA journal_mode={mode}; CREATE TABLE t(who); INSERT INTO t VALUES ('c');");
        assert_eq!(run_c_shell(c_shell, &db, &made), mode);

        // C has the file: ox-sqlite is refused, and goes on when C has ended
        let mut c = CShell::open(c_shell, &db);
        assert_eq!(c.run("BEGIN IMMEDIATE; INSERT INTO t VALUES ('c'); SELECT count(*) FROM t;"), "2");
        let ox = Connection::open(&db).unwrap();
        ox.busy_timeout(Duration::ZERO).unwrap();
        assert!(busy(ox.execute("INSERT INTO t VALUES ('ox')", [])), "{mode}: ox-sqlite wrote beside C");
        assert_eq!(c.run("COMMIT; BEGIN; SELECT count(*) FROM t;"), "2");
        assert!(busy(ox.execute("INSERT INTO t VALUES ('ox')", [])), "{mode}: ox-sqlite wrote beside C, which reads");
        c.run("COMMIT;");
        c.end();
        assert_eq!(ox.execute("INSERT INTO t VALUES ('ox')", []).unwrap(), 1);

        // ox-sqlite has it: C is refused, between its transactions and in the
        // middle of one whose pages are in the file already
        ox.execute_batch("PRAGMA cache_size=10; CREATE TABLE big(b)").unwrap();
        for i in 0..60 {
            ox.execute_batch("BEGIN").unwrap();
            ox.execute("INSERT INTO t VALUES ('ox')", []).unwrap();
            for _ in 0..30 {
                ox.execute("INSERT INTO big VALUES (randomblob(900))", []).unwrap();
            }
            if i % 2 == 0 {
                ox.execute_batch("COMMIT").unwrap();
            }
            let sql = ["SELECT count(*) FROM t;", "INSERT INTO t VALUES ('c');", "PRAGMA locking_mode=EXCLUSIVE; INSERT INTO t VALUES ('c');"][i / 2 % 3];
            let said = run_c_shell_err(c_shell, &db, sql);
            assert!(said.contains(C_REFUSED), "{mode} {i}: {said:?}");
            if i % 2 == 1 {
                ox.execute_batch("COMMIT").unwrap();
            }
        }
        assert_eq!(text(&ox, "SELECT count(*) || ' ' || sum(who = 'ox') FROM t").unwrap(), "63 61");
        let n = text(&ox, "SELECT count(*) || '' FROM t").unwrap();
        drop(ox);
        for end in ["-wal", "-shm", "-journal"] {
            assert!(fs::symlink_metadata(beside(end)).is_err(), "{mode}: {end} was left");
        }
        assert_eq!(run_c_shell(c_shell, &db, "SELECT count(*) FROM t; PRAGMA integrity_check;"), format!("{n}\nok"));

        // C with the file open, reading nothing, while ox-sqlite uses it: in
        // WAL mode it has it all the time; else it is as if it came later
        if mode == "wal" {
            let mut c = CShell::open(c_shell, &db);
            assert_eq!(c.run("SELECT count(*) FROM t;"), n);
            let ox = Connection::open(&db).unwrap();
            ox.busy_timeout(Duration::ZERO).unwrap();
            assert!(busy(ox.execute("INSERT INTO t VALUES ('ox')", [])));
            c.run("INSERT INTO t VALUES ('c');");
            c.end();
            drop(ox);
            assert_eq!(run_c_shell(c_shell, &db, "SELECT count(*) - 1 FROM t; PRAGMA integrity_check;"), format!("{n}\nok"));

            // the same with a connection that shares the file: refused while C
            // reads the log, it has no lock left, and when C has removed the log
            // it writes to one that is there
            let mut c = CShell::open(c_shell, &db);
            c.run("SELECT count(*) FROM t;");
            let ox = Connection::open(format!("file:{}?vfs=unix", db.display())).unwrap();
            ox.busy_timeout(Duration::ZERO).unwrap();
            let read = || ox.query_row("SELECT count(*) - 1 FROM t", [], |r| r.get::<_, i64>(0));
            if !SEEN_BY_C || WHOLE {
                assert!(read().is_err_and(|e| e.sqlite_error_code() == Some(ox_rusqlite::ErrorCode::DatabaseBusy)));
            }
            c.end();
            for _ in 0..3 {
                ox.execute("INSERT INTO t VALUES ('ox')", []).unwrap();
            }
            assert!(fs::metadata(beside("-wal")).unwrap().len() > 0);
            drop(ox);
            let rows = n.parse::<i64>().unwrap() + 3;
            assert_eq!(run_c_shell(c_shell, &db, "SELECT count(*) - 1 FROM t; PRAGMA integrity_check;"), format!("{rows}\nok"));
        }
    }
    // a connection that shares the file, a database without a log: C reads and
    // writes between its reads, and not in the middle of one
    let db = dir.join("delete.db");
    let rows = || run_c_shell(c_shell, &db, "SELECT count(*) FROM t;").parse::<i64>().unwrap();
    let uri = format!("file:{}?vfs=unix", db.display());
    for shares in ["mode=ro", "vfs=unix"] {
        let flags = if shares == "mode=ro" { ox_rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY } else { Default::default() };
        let ox = Connection::open_with_flags(&uri, flags | ox_rusqlite::OpenFlags::SQLITE_OPEN_URI).unwrap();
        ox.busy_timeout(Duration::ZERO).unwrap();
        let count = || ox.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0));
        let n = count().unwrap();
        for i in 1..20 {
            assert_eq!(rows(), n + i - 1, "{shares}");
            assert_eq!(run_c_shell_err(c_shell, &db, "INSERT INTO t VALUES ('c');"), "", "{shares}");
            assert_eq!(count().unwrap(), n + i, "{shares}");
        }
        ox.execute_batch("BEGIN").unwrap();
        let n = count().unwrap();
        let said = run_c_shell_err(c_shell, &db, "INSERT INTO t VALUES ('c');");
        // (who only reads a file has its lock with others that read)
        assert!(said.contains(if WHOLE && shares == "mode=ro" { "database is locked" } else { C_REFUSED }), "{shares}: {said:?}");
        assert_eq!(count().unwrap(), n, "{shares}");
        ox.execute_batch("COMMIT").unwrap();
        assert!(fs::symlink_metadata(dir.join("delete.db-journal")).is_err(), "{shares}");
        // both read at once, C first
        let mut c = CShell::open(c_shell, &db);
        assert_eq!(c.run("BEGIN; SELECT count(*) FROM t;"), n.to_string());
        if WHOLE && shares == "vfs=unix" || !SEEN_BY_C {
            // (who can write needs the file for itself, also to read. And where
            // C does not see the locks it has looked for the guard already, and
            // could write next)
            assert!(count().is_err_and(|e| e.sqlite_error_code() == Some(ox_rusqlite::ErrorCode::DatabaseBusy)));
        } else {
            assert_eq!(count().unwrap(), n, "{shares}");
        }
        c.run("COMMIT;");
        c.end();
        assert_eq!(count().unwrap(), n, "{shares}");
    }

    // killed in the middle of a transaction whose pages are in the file: C gets
    // the file as it was before, when ox-sqlite has rolled it back, or the
    // journal has been given its name
    for by in ["ox", "hand"] {
        let db = dir.join(format!("killed-{by}.db"));
        let c = Connection::open(&db).unwrap();
        c.execute_batch("CREATE TABLE t(b); BEGIN; WITH n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500) INSERT INTO t SELECT randomblob(900) FROM n; COMMIT").unwrap();
        drop(c);
        let mut child = Command::new(std::env::current_exe().unwrap()).args(["killed-worker", "--db", db.to_str().unwrap()]).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "READY");
        child.kill().unwrap();
        child.wait().unwrap();
        let journal = dir.join(format!("killed-{by}.db-journal"));
        let hot = dir.join(format!("killed-{by}.db-hot"));
        if !SEEN_BY_C {
            assert!(run_c_shell_err(c_shell, &db, "SELECT count(*) FROM t;").contains(C_REFUSED));
            if by == "hand" {
                // (as the README says)
                let own = fs::read_dir(&journal).unwrap().next().unwrap().unwrap().path();
                fs::rename(own, &hot).unwrap();
                fs::remove_dir(&journal).unwrap();
                fs::rename(&hot, &journal).unwrap();
            }
        }
        if by == "ox" {
            assert_eq!(text(&Connection::open(&db).unwrap(), "SELECT count(*) || '' FROM t").unwrap(), "500");
        }
        assert_eq!(run_c_shell(c_shell, &db, "SELECT count(*) FROM t; PRAGMA integrity_check;"), "500\nok", "{by}");
        assert!(fs::symlink_metadata(&journal).is_err(), "{by}");
    }
    // ended with a connection open, in the ordinary way: C has the file at once,
    // but where a transaction was under way. (By its first thread, and where the
    // C library drops that one's values.)
    if !cfg!(all(target_os = "linux", not(target_env = "gnu"))) {
        for (i, (mode, sql, ends)) in [
            ("delete", "SELECT count(*) FROM t", true),
            ("delete", "INSERT INTO t VALUES (2)", true),
            ("wal", "INSERT INTO t VALUES (2)", true),
            ("delete", "BEGIN; INSERT INTO t VALUES (2)", false),
            ("wal", "BEGIN; SELECT count(*) FROM t", false),
        ]
        .into_iter()
        .enumerate()
        {
            let db = dir.join(format!("ended-{i}.db"));
            run_c_shell(c_shell, &db, &format!("PRAGMA journal_mode={mode}; CREATE TABLE t(x); INSERT INTO t VALUES (1)"));
            let ended = Command::new(env::current_exe().unwrap()).args(["ends-worker", "--db", db.to_str().unwrap(), "--sql", sql]).status();
            assert!(ended.unwrap().success());
            let rows = 1 + sql.starts_with("INSERT") as i64;
            if ends || SEEN_BY_C {
                assert_eq!(run_c_shell_err(c_shell, &db, "SELECT count(*) FROM t;"), "", "{mode}: {sql}");
                assert_eq!(run_c_shell(c_shell, &db, "SELECT count(*) FROM t; PRAGMA integrity_check;"), format!("{rows}\nok"), "{mode}: {sql}");
            } else {
                assert!(run_c_shell_err(c_shell, &db, "SELECT count(*) FROM t;").contains(C_REFUSED), "{mode}: {sql}");
            }
            assert_eq!(text(&Connection::open(&db).unwrap(), "SELECT count(*) || '' FROM t").unwrap(), rows.to_string(), "{mode}: {sql}");
        }
    }
    println!("c_beside: WAL and rollback journal, {}", if SEEN_BY_C { "locks C sees" } else { "std's locks" });
}

fn cmd_killed_worker(db: &Path) {
    let c = Connection::open(db).unwrap();
    c.execute_batch("PRAGMA cache_size=10; BEGIN; UPDATE t SET b = randomblob(900)").unwrap();
    println!("READY");
    thread::sleep(Duration::from_secs(60));
}

/// Ends with a connection that nobody closes.
fn cmd_ends_worker(db: &Path, sql: &str) {
    static KEPT: Mutex<Option<Connection>> = Mutex::new(None);
    KEPT.lock().unwrap().insert(Connection::open(db).unwrap()).execute_batch(sql).unwrap();
    process::exit(0);
}

fn cmd_c_interop(dir: &Path, c_shell: &Path) {
    fs::create_dir_all(dir).unwrap();

    // Direction 1: ox-sqlite makes a WAL file and holds it (a read snapshot
    // open): C is refused; after ox-sqlite closes it, C reads, writes and
    // checkpoints.
    let db1 = dir.join("r2c_wal.db");
    let writer1 = Connection::open(&db1).unwrap();
    writer1
        .execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE t(id INTEGER PRIMARY KEY, src TEXT);
             INSERT INTO t VALUES (1, 'rust1');",
        )
        .unwrap();
    let reader1 = Connection::open(&db1).unwrap();
    reader1.execute_batch("BEGIN").unwrap();
    let snap_cnt: i64 = reader1.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap();
    assert_eq!(snap_cnt, 1);
    let refused = run_c_shell_err(c_shell, &db1, "SELECT count(*) FROM t;");
    assert!(refused.contains(C_REFUSED), "C was not refused: {refused:?}");
    reader1.execute_batch("COMMIT").unwrap();
    writer1.execute("INSERT INTO t VALUES (3, 'rust2')", []).unwrap();
    drop(reader1);
    drop(writer1);
    assert!(!dir.join("r2c_wal.db-shm").exists(), "the safe engine made a -shm file");

    let c_saw = run_c_shell(
        c_shell,
        &db1,
        "SELECT group_concat(id || ':' || src, ',') FROM (SELECT * FROM t ORDER BY id); INSERT INTO t VALUES (2, 'c1');",
    );
    assert_eq!(c_saw, "1:rust1,3:rust2");
    let c_final = run_c_shell(
        c_shell,
        &db1,
        "PRAGMA wal_checkpoint(TRUNCATE); SELECT group_concat(id || ':' || src, ',') FROM (SELECT * FROM t ORDER BY id); PRAGMA integrity_check;",
    );
    assert!(c_final.ends_with("\n1:rust1,2:c1,3:rust2\nok"), "unexpected c_final: {c_final:?}");

    // Direction 2: C makes a WAL file -> ox-sqlite reads and writes it (C
    // refused meanwhile) -> C reads and writes -> ox-sqlite checkpoints.
    let db2 = dir.join("c2r_wal.db");
    let jm = run_c_shell(
        c_shell,
        &db2,
        "PRAGMA journal_mode=WAL; CREATE TABLE u(id INTEGER PRIMARY KEY, v TEXT); INSERT INTO u VALUES (10, 'c_init');",
    );
    assert_eq!(jm, "wal");

    let r_conn = Connection::open(&db2).unwrap();
    let c_val: String = r_conn.query_row("SELECT v FROM u WHERE id = 10", [], |r| r.get(0)).unwrap();
    assert_eq!(c_val, "c_init");
    r_conn.execute("INSERT INTO u VALUES (20, 'rust_mid')", []).unwrap();
    let refused = run_c_shell_err(c_shell, &db2, "INSERT INTO u VALUES (25, 'c_refused');");
    assert!(refused.contains(C_REFUSED), "C was not refused: {refused:?}");
    drop(r_conn);
    let c_mid = run_c_shell(
        c_shell,
        &db2,
        "SELECT group_concat(id || ':' || v, ',') FROM (SELECT * FROM u ORDER BY id); INSERT INTO u VALUES (30, 'c_end');",
    );
    assert_eq!(c_mid, "10:c_init,20:rust_mid");
    let r_conn = Connection::open(&db2).unwrap();
    let _: (i32, i32, i32) = r_conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    let all_u: String = r_conn
        .query_row("SELECT group_concat(id || ':' || v, ',') FROM (SELECT * FROM u ORDER BY id)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(all_u, "10:c_init,20:rust_mid,30:c_end");
    let ic: String = r_conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    assert_eq!(ic, "ok");
    drop(r_conn);

    // 3. PRAGMA mmap_size (answered as C's; the safe engine maps no file and
    //    reads through it, D50) + VACUUM shrink + C cross-check.
    let mmap_db = dir.join("mmap_vacuum.db");
    {
        let conn = Connection::open(&mmap_db).unwrap();
        let mm: i64 = conn.query_row("PRAGMA mmap_size = 67108864", [], |r| r.get(0)).unwrap();
        assert_eq!(mm, 67_108_864);
        conn.execute_batch(
            "CREATE TABLE m(id INTEGER PRIMARY KEY, pad BLOB);
             BEGIN;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
             INSERT INTO m SELECT i, randomblob(1024) FROM n;
             COMMIT;",
        )
        .unwrap();
        let (cnt, sum_len): (i64, i64) = conn
            .query_row("SELECT count(*), sum(length(pad)) FROM m", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((cnt, sum_len), (2000, 2_048_000));
        let before_sz = fs::metadata(&mmap_db).unwrap().len();
        assert!(before_sz > 1_800_000, "before_sz={before_sz}");

        conn.execute_batch("DELETE FROM m WHERE id > 200; VACUUM;").unwrap();
        let after_sz = fs::metadata(&mmap_db).unwrap().len();
        assert!(after_sz < before_sz / 3, "VACUUM shrink expected: before={before_sz} after={after_sz}");

        let (cnt2, sum2): (i64, i64) = conn
            .query_row("SELECT count(*), sum(length(pad)) FROM m", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((cnt2, sum2), (200, 204_800));
        let ic: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(ic, "ok");
    }
    let c_mmap = run_c_shell(
        c_shell,
        &mmap_db,
        "SELECT count(*), sum(length(pad)) FROM m; PRAGMA integrity_check;",
    );
    assert_eq!(c_mmap, "200|204800\nok");
    println!("c_interop: two-way WAL handover (C refused while held) and mmap_size+VACUUM ok");
}

fn cmd_dbfuzz_api(files: &[PathBuf]) {
    assert!(!files.is_empty(), "need corpus files");
    let az_sql = [
        c"PRAGMA integrity_check;",
        c"SELECT * FROM sqlite_schema;",
        c"SELECT sum(length(name)) FROM dbstat;",
        c"UPDATE t1 SET b=a, a=b WHERE a<b;",
        c"ALTER TABLE t1 RENAME TO alkjalkjdfiiiwuer987lkjwer82mx97sf98788s9789s;",
        c"INSERT INTO t3 SELECT * FROM t2;",
        c"DELETE FROM t3 WHERE x IN (SELECT x FROM t4);",
        c"REINDEX;",
        c"DROP TABLE t3;",
        c"VACUUM;",
    ];
    for path in files {
        let mut bytes = fs::read(path).unwrap();
        let n = bytes.len() as i64;
        let mut l = Library::new();
        let db = l.sqlite3_open(c":memory:").unwrap();
        let flags = (SQLITE_DESERIALIZE_RESIZEABLE | SQLITE_DESERIALIZE_FREEONCLOSE) as u32;
        let rc = l.sqlite3_deserialize(db, Some("main"), Some(&mut bytes), n, DeserializeFlags(flags));
        if rc == Ok(()) {
            let ticks = Arc::new(AtomicUsize::new(0));
            let t = ticks.clone();
            l.sqlite3_progress_handler(db, 50, Some(Box::new(move |_| (t.fetch_add(1, Ordering::Relaxed) > 20_000) as i32)));
            for sql in az_sql {
                ticks.store(0, Ordering::Relaxed);
                let _ = l.sqlite3_exec(db, sql, None);
            }
            // If `autoexec` exists (fuzzdata*.db), also run up to 25 scripts from it safely.
            if let Ok((Some(stmt), _)) = l.sqlite3_prepare_v2(db, Some(b"SELECT sql FROM autoexec LIMIT 25\0")) {
                let stmt = Some(stmt);
                let mut extra = Vec::new();
                while l.sqlite3_step(stmt.unwrap()) == Ok(Step::Row) {
                    if let Some(txt) = l.sqlite3_column_text(stmt.unwrap(), 0) {
                        extra.push(txt.to_owned());
                    }
                }
                let _ = l.sqlite3_finalize(stmt.unwrap());
                for q in extra {
                    ticks.store(0, Ordering::Relaxed);
                    let _ = l.sqlite3_exec(db, &q, None);
                }
            }
        }
        assert_eq!(l.sqlite3_close(db), Ok(()));
    }
    println!("dbfuzz_api: {} corpus databases deserialized & stressed without panic", files.len());
}

// ---- Safe iVersion: 2 shim VFS for OOM / I/O error sweep ----

#[derive(Default)]
struct FaultState {
    unix: Option<Handle<sqlite3_vfs>>,
    shim_io: Option<Handle<sqlite3_io_methods>>,
    orig_io: HashMap<Handle<sqlite3_file>, Handle<sqlite3_io_methods>>,
    names: HashMap<Handle<sqlite3_file>, String>,
    mem_temp: HashMap<Handle<sqlite3_file>, Vec<u8>>,
    write_count: usize,
    read_count: usize,
    fail_write_nth: Option<(usize, i32)>,
    fail_read_nth: Option<(usize, i32)>,
    fail_suffix: &'static str,
}

type FaultSt = Arc<Mutex<FaultState>>;

fn with_orig<F, R>(l: &mut Library, st: &FaultSt, f: Handle<sqlite3_file>, body: F) -> R
where
    F: FnOnce(&mut Library, Handle<sqlite3_io_methods>) -> R,
{
    let (orig, shim) = {
        let g = st.lock().unwrap();
        (g.orig_io[&f], g.shim_io.unwrap())
    };
    l.view_mut(f).set_pMethods(Some(orig));
    let r = body(l, orig);
    l.view_mut(f).set_pMethods(Some(shim));
    r
}

fn fault_io_methods(st: &FaultSt) -> sqlite3_io_methods {
    let s = || st.clone();
    let (s_close, s_read, s_write, s_trunc, s_sync, s_size) = (s(), s(), s(), s(), s(), s());
    let (s_lock, s_unlock, s_chk, s_fctl, s_sec, s_dev) = (s(), s(), s(), s(), s(), s());
    let (s_smap, s_slock, s_sbar, s_sunmap) = (s(), s(), s(), s());
    sqlite3_io_methods {
        iVersion: 2,
        xClose: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            let orig_opt = {
                let mut g = s_close.lock().unwrap();
                g.names.remove(&f);
                g.mem_temp.remove(&f);
                g.orig_io.remove(&f)
            };
            if let Some(orig) = orig_opt {
                l.view_mut(f).set_pMethods(Some(orig));
                return l.sqlite3_io_methods_xClose(orig, f);
            }
            OK
        })),
        xRead: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, buf: &mut [u8], off: i64| {
            let f = f.unwrap();
            {
                let mut g = s_read.lock().unwrap();
                let is_target = g.names.get(&f).is_some_and(|n| n.ends_with(g.fail_suffix));
                if is_target && let Some((nth, rc)) = g.fail_read_nth {
                    g.read_count += 1;
                    if g.read_count == nth {
                        buf.fill(0);
                        return rc;
                    }
                }
                if let Some(data) = g.mem_temp.get(&f) {
                    let off = off as usize;
                    let n = data.len().saturating_sub(off).min(buf.len());
                    if n > 0 {
                        buf[..n].copy_from_slice(&data[off..off + n]);
                    }
                    if n < buf.len() {
                        buf[n..].fill(0);
                        return SQLITE_IOERR_SHORT_READ;
                    }
                    return OK;
                }
            }
            with_orig(l, &s_read, f, |l, orig| l.sqlite3_io_methods_xRead(orig, f, buf, off))
        })),
        xWrite: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, buf: &[u8], off: i64| {
            let f = f.unwrap();
            {
                let mut g = s_write.lock().unwrap();
                let is_target = g.names.get(&f).is_some_and(|n| n.ends_with(g.fail_suffix));
                if is_target && let Some((nth, rc)) = g.fail_write_nth {
                    g.write_count += 1;
                    if g.write_count >= nth {
                        return rc;
                    }
                }
                if let Some(data) = g.mem_temp.get_mut(&f) {
                    let (off, end) = (off as usize, off as usize + buf.len());
                    if data.len() < end {
                        data.resize(end, 0);
                    }
                    data[off..end].copy_from_slice(buf);
                    return OK;
                }
            }
            with_orig(l, &s_write, f, |l, orig| l.sqlite3_io_methods_xWrite(orig, f, buf, off))
        })),
        xTruncate: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, sz: i64| {
            let f = f.unwrap();
            {
                let mut g = s_trunc.lock().unwrap();
                if let Some(data) = g.mem_temp.get_mut(&f) {
                    data.truncate(sz as usize);
                    return OK;
                }
            }
            with_orig(l, &s_trunc, f, |l, orig| l.sqlite3_io_methods_xTruncate(orig, f, sz))
        })),
        xSync: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, flags: i32| {
            let f = f.unwrap();
            if s_sync.lock().unwrap().mem_temp.contains_key(&f) {
                return OK;
            }
            with_orig(l, &s_sync, f, |l, orig| l.sqlite3_io_methods_xSync(orig, f, flags))
        })),
        xFileSize: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, sz: &mut i64| {
            let f = f.unwrap();
            {
                let g = s_size.lock().unwrap();
                if let Some(data) = g.mem_temp.get(&f) {
                    *sz = data.len() as i64;
                    return OK;
                }
            }
            with_orig(l, &s_size, f, |l, orig| {
                let (rc, v) = l.sqlite3_io_methods_xFileSize(orig, f);
                *sz = v;
                rc
            })
        })),
        xLock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, lock: i32| {
            let f = f.unwrap();
            if s_lock.lock().unwrap().mem_temp.contains_key(&f) {
                return OK;
            }
            with_orig(l, &s_lock, f, |l, orig| l.sqlite3_io_methods_xLock(orig, f, lock))
        })),
        xUnlock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, lock: i32| {
            let f = f.unwrap();
            if s_unlock.lock().unwrap().mem_temp.contains_key(&f) {
                return OK;
            }
            with_orig(l, &s_unlock, f, |l, orig| l.sqlite3_io_methods_xUnlock(orig, f, lock))
        })),
        xCheckReservedLock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, out: &mut i32| {
            let f = f.unwrap();
            if s_chk.lock().unwrap().mem_temp.contains_key(&f) {
                *out = 0;
                return OK;
            }
            with_orig(l, &s_chk, f, |l, orig| {
                let (rc, v) = l.sqlite3_io_methods_xCheckReservedLock(orig, f);
                *out = v;
                rc
            })
        })),
        xFileControl: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, op: i32, arg: Option<Handle<Void>>| {
            let f = f.unwrap();
            if s_fctl.lock().unwrap().mem_temp.contains_key(&f) {
                return SQLITE_NOTFOUND;
            }
            with_orig(l, &s_fctl, f, |l, orig| l.sqlite3_io_methods_xFileControl(orig, f, op, arg))
        })),
        xSectorSize: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            if s_sec.lock().unwrap().mem_temp.contains_key(&f) {
                return 4096;
            }
            with_orig(l, &s_sec, f, |l, orig| l.sqlite3_io_methods_xSectorSize(orig, f))
        })),
        xDeviceCharacteristics: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            if s_dev.lock().unwrap().mem_temp.contains_key(&f) {
                return 0;
            }
            with_orig(l, &s_dev, f, |l, orig| l.sqlite3_io_methods_xDeviceCharacteristics(orig, f))
        })),
        xShmMap: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, pg: i32, pgsz: i32, extend: i32, pp: Option<Handle<Handle<Void>>>| {
            let f = f.unwrap();
            with_orig(l, &s_smap, f, |l, orig| l.sqlite3_io_methods_xShmMap(orig, f, pg, pgsz, extend, pp))
        })),
        xShmLock: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, ofst: i32, n: i32, flags: i32| {
            let f = f.unwrap();
            with_orig(l, &s_slock, f, |l, orig| l.sqlite3_io_methods_xShmLock(orig, f, ofst, n, flags))
        })),
        xShmBarrier: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>| {
            let f = f.unwrap();
            with_orig(l, &s_sbar, f, |l, orig| l.sqlite3_io_methods_xShmBarrier(orig, f));
        })),
        xShmUnmap: Some(Arc::new(move |l: &mut Library, f: Option<Handle<sqlite3_file>>, del: i32| {
            let f = f.unwrap();
            with_orig(l, &s_sunmap, f, |l, orig| l.sqlite3_io_methods_xShmUnmap(orig, f, del))
        })),
        ..Default::default()
    }
}

fn fault_vfs(st: &FaultSt, sz_os_file: i32) -> sqlite3_vfs {
    let s = || st.clone();
    let (s_open, s_del, s_acc, s_full, s_rand, s_sleep, s_time, s_err, s_time64) = (s(), s(), s(), s(), s(), s(), s(), s(), s());
    sqlite3_vfs {
        iVersion: 2,
        szOsFile: sz_os_file,
        mxPathname: 512,
        zName: Some(c"fault".to_owned()),
        xOpen: Some(Arc::new(
            move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, zname: Option<Handle<sqlite3_filename>>, f: Option<Handle<sqlite3_file>>, flags: i32, out: &mut i32| {
                let f = f.unwrap();
                let (unix, shim_io) = {
                    let g = s_open.lock().unwrap();
                    (g.unix.unwrap(), g.shim_io.unwrap())
                };
                if let Some(n) = zname {
                    let path = l.filename_text(n).to_string_lossy().into_owned();
                    let (rc, o) = l.sqlite3_vfs_xOpen(unix, unix, n, f, flags);
                    *out = o;
                    if rc == OK {
                        let pm = l.view(f).pMethods();
                        if let Some(orig) = pm {
                            let mut g = s_open.lock().unwrap();
                            g.orig_io.insert(f, orig);
                            g.names.insert(f, path);
                            l.view_mut(f).set_pMethods(Some(shim_io));
                        }
                    }
                    rc
                } else {
                    s_open.lock().unwrap().mem_temp.insert(f, Vec::new());
                    l.view_mut(f).set_pMethods(Some(shim_io));
                    *out = flags;
                    OK
                }
            },
        )),
        xDelete: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, sync: i32| {
            let unix = s_del.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xDelete(unix, unix, name.unwrap(), sync)
        })),
        xAccess: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, flags: i32, out: &mut i32| {
            let unix = s_acc.lock().unwrap().unix.unwrap();
            let (rc, v) = l.sqlite3_vfs_xAccess(unix, unix, name.unwrap(), flags);
            *out = v;
            rc
        })),
        xFullPathname: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, name: Option<&CStr>, out: &mut [u8]| {
            let unix = s_full.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xFullPathname(unix, unix, name.unwrap(), out)
        })),
        xRandomness: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, out: &mut [u8]| {
            let unix = s_rand.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xRandomness(unix, unix, out)
        })),
        xSleep: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, us: i32| {
            let unix = s_sleep.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xSleep(unix, unix, us)
        })),
        xCurrentTime: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, t: &mut f64| {
            let unix = s_time.lock().unwrap().unix.unwrap();
            let (rc, v) = l.sqlite3_vfs_xCurrentTime(unix, unix);
            *t = v;
            rc
        })),
        xGetLastError: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, buf: &mut [u8]| {
            let unix = s_err.lock().unwrap().unix.unwrap();
            l.sqlite3_vfs_xGetLastError(unix, unix, buf)
        })),
        xCurrentTimeInt64: Some(Arc::new(move |l: &mut Library, _vfs: Option<Handle<sqlite3_vfs>>, t: &mut i64| {
            let unix = s_time64.lock().unwrap().unix.unwrap();
            if l.view(unix).xCurrentTimeInt64().is_some() {
                let (rc, v) = l.sqlite3_vfs_xCurrentTimeInt64(unix, unix);
                *t = v;
                rc
            } else {
                let (rc, f) = l.sqlite3_vfs_xCurrentTime(unix, unix);
                *t = (f * 86_400_000.0) as i64;
                rc
            }
        })),
        ..Default::default()
    }
}

fn capi_scalar_i64(l: &mut Library, db: Handle<sqlite3>, sql: &[u8]) -> i64 {
    let stmt = l.sqlite3_prepare_v2(db, Some(sql)).unwrap().0;
    assert_eq!(l.sqlite3_step(stmt.unwrap()), Ok(Step::Row));
    let v = l.sqlite3_column_int64(stmt.unwrap(), 0);
    assert_eq!(l.sqlite3_finalize(stmt.unwrap()), Ok(()));
    v
}

fn capi_integrity_ok(l: &mut Library, db: Handle<sqlite3>) {
    let stmt = l.sqlite3_prepare_v2(db, Some(b"PRAGMA integrity_check\0")).unwrap().0;
    assert_eq!(l.sqlite3_step(stmt.unwrap()), Ok(Step::Row));
    let txt = l.sqlite3_column_text(stmt.unwrap(), 0).unwrap().to_str().unwrap().to_owned();
    assert_eq!(l.sqlite3_finalize(stmt.unwrap()), Ok(()));
    assert_eq!(txt, "ok");
}

fn cmd_oom_ioerr(dir: &Path) {
    fs::create_dir_all(dir).unwrap();

    // 1. OOM sweep via sqlite3_hard_heap_limit64.
    let limits = [32_768i64, 65_536, 131_072, 262_144, 524_288];
    for &limit in &limits {
        let mut l = Library::new();
        l.sqlite3_hard_heap_limit64(limit);
        let rc = l.sqlite3_open(c":memory:");
        if let Ok(db) = rc {
            let _ = l.sqlite3_exec(db, c"CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT)", None);
            let _ = l.sqlite3_exec(db, c"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200) INSERT INTO t(b) SELECT printf('%0200d', i) FROM n", None);
            let _ = l.sqlite3_exec(db, c"SELECT b FROM t ORDER BY b DESC; SELECT count(*), sum(length(b)) FROM t GROUP BY a % 7", None);
            l.sqlite3_hard_heap_limit64(0);
            let _ = l.sqlite3_exec(db, c"ROLLBACK", None);
            capi_integrity_ok(&mut l, db);
            assert_eq!(l.sqlite3_close(db), Ok(()));
        } else {
            // (a failed open's handle is closed by the open)
            l.sqlite3_hard_heap_limit64(0);
        }
    }

    // 2. Safe VFS fault injection sweeps in DELETE and WAL journal modes.
    for &(jmode, write_suffix, read_suffix) in &[
        ("DELETE", "fault_delete.db", "fault_delete.db"),
        ("WAL", "fault_wal.db-wal", "fault_wal.db"),
    ] {
        let db_path = dir.join(read_suffix);
        #[cfg(windows)]
        let db_c = {
            let s = db_path.to_string_lossy().replace('\\', "/");
            let s = if let Some(rest) = s.strip_prefix("//?/UNC/") {
                format!("//{rest}")
            } else if let Some(rest) = s.strip_prefix("//?/") {
                rest.to_owned()
            } else {
                s
            };
            let b = s.as_bytes();
            let norm = if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                format!("/{s}")
            } else {
                s
            };
            CString::new(norm).unwrap()
        };
        #[cfg(not(windows))]
        let db_c = CString::new(db_path.to_str().unwrap()).unwrap();
        let mut l = Library::new();
        let unix = l.sqlite3_vfs_find(None).unwrap();
        let sz = l.view(unix).szOsFile();
        let st: FaultSt = Arc::new(Mutex::new(FaultState {
            unix: Some(unix),
            fail_suffix: write_suffix,
            ..Default::default()
        }));
        let io = l.table(fault_io_methods(&st));
        st.lock().unwrap().shim_io = Some(io);
        let vfs = l.table(fault_vfs(&st, sz));
        assert_eq!(l.sqlite3_vfs_register(vfs, 0), Ok(()));

        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
        let db = l.sqlite3_open_v2(&db_c, OpenFlags(flags), Some("fault")).unwrap();
        let jm_sql = CString::new(format!("PRAGMA journal_mode={jmode}; CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<50) INSERT INTO t(b) SELECT printf('%0120d', i) FROM n;")).unwrap();
        assert_eq!(l.sqlite3_exec(db, &jm_sql, None), Ok(()));
        let mut expected = capi_scalar_i64(&mut l, db, b"SELECT count(*) FROM t\0");
        assert_eq!(expected, 50);

        for nth in 1..=25 {
            for &fault_rc in &[SQLITE_IOERR_WRITE, SQLITE_FULL] {
                {
                    let mut g = st.lock().unwrap();
                    g.write_count = 0;
                    g.fail_read_nth = None;
                    g.fail_write_nth = Some((nth, fault_rc));
                }
                let rc = l.sqlite3_exec(db, c"BEGIN; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<25) INSERT INTO t(b) SELECT printf('%0120d', i) FROM n; COMMIT", None);
                {
                    let mut g = st.lock().unwrap();
                    g.fail_write_nth = None;
                }
                let _ = l.sqlite3_exec(db, c"ROLLBACK", None);
                capi_integrity_ok(&mut l, db);
                let now = capi_scalar_i64(&mut l, db, b"SELECT count(*) FROM t\0");
                if rc == Ok(()) {
                    assert_eq!(now, expected + 25);
                    expected = now;
                } else {
                    assert_eq!(now, expected, "torn write under {jmode} nth={nth} rc={fault_rc}");
                }
            }
        }

        // Short-read injection sweep
        for nth in 1..=10 {
            {
                let mut g = st.lock().unwrap();
                g.read_count = 0;
                g.fail_suffix = read_suffix;
                g.fail_read_nth = Some((nth, SQLITE_IOERR_SHORT_READ));
            }
            let _ = l.sqlite3_exec(db, c"SELECT count(*), sum(length(b)) FROM t", None);
            {
                let mut g = st.lock().unwrap();
                g.fail_read_nth = None;
            }
            capi_integrity_ok(&mut l, db);
            assert_eq!(capi_scalar_i64(&mut l, db, b"SELECT count(*) FROM t\0"), expected);
        }

        assert_eq!(l.sqlite3_close(db), Ok(()));
        assert_eq!(l.sqlite3_vfs_unregister(vfs), Ok(()));
    }

    println!("oom_ioerr: 5 heap-limit OOM sweeps + DELETE/WAL write & short-read fault sweeps ok");
}

fn arg_val<'a>(args: &'a [String], flag: &str) -> &'a str {
    let i = args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("missing {flag}"));
    args.get(i + 1).unwrap_or_else(|| panic!("missing value for {flag}"))
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!("usage: safe_ext <mp-wal-crash|c-interop|c-beside|dbfuzz-api|oom-ioerr> ...");
        process::exit(2);
    };
    match cmd {
        "mp-wal-crash" => cmd_mp_wal_crash(Path::new(arg_val(&args, "--dir"))),
        "mp-wal-worker" => mp_wal_worker(
            Path::new(arg_val(&args, "--db")),
            arg_val(&args, "--role"),
            arg_val(&args, "--id").parse().unwrap(),
            arg_val(&args, "--iters").parse().unwrap(),
        ),
        "mp-crash-worker" => mp_crash_worker(
            Path::new(arg_val(&args, "--db")),
            arg_val(&args, "--round").parse().unwrap(),
        ),
        "killed-worker" => cmd_killed_worker(Path::new(arg_val(&args, "--db"))),
        "ends-worker" => cmd_ends_worker(Path::new(arg_val(&args, "--db")), arg_val(&args, "--sql")),
        "c-beside" => cmd_c_beside(Path::new(arg_val(&args, "--dir")), Path::new(arg_val(&args, "--c-shell"))),
        "c-interop" => cmd_c_interop(Path::new(arg_val(&args, "--dir")), Path::new(arg_val(&args, "--c-shell"))),
        "dbfuzz-api" => {
            let idx = args.iter().position(|a| a == "--corpus").expect("missing --corpus");
            let files: Vec<PathBuf> = args[idx + 1..].iter().map(PathBuf::from).collect();
            cmd_dbfuzz_api(&files);
        }
        "oom-ioerr" => cmd_oom_ioerr(Path::new(arg_val(&args, "--dir"))),
        other => panic!("unknown command: {other}"),
    }
}
