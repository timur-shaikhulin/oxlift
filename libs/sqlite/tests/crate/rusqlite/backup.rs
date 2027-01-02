//! Backups of a database in use: each step sees the source as it is then,
//! as SQLite's own backup does.
#![forbid(unsafe_code)]

use ::ox_rusqlite::backup::{Backup, Progress, StepResult};
use ::ox_rusqlite::{Connection, OpenFlags, Result, TransactionState, MAIN_DB};
use std::path::{Path, PathBuf};
use std::time::Duration;
use StepResult::{Busy, Done, More};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ox-sqlite-backup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A connection that does not wait long.
fn open(path: &Path) -> Connection {
    let c = Connection::open(path).unwrap();
    c.busy_timeout(Duration::from_millis(20)).unwrap();
    c
}

/// Each kind of database: the files in rollback and in write-ahead mode.
fn kinds(d: &Path, name: &str) -> Vec<(Connection, Option<PathBuf>)> {
    let (file, wal) = (d.join(format!("{name}.db")), d.join(format!("{name}-wal.db")));
    let w = open(&wal);
    assert_eq!(w.query_row("PRAGMA journal_mode=WAL", [], |r| r.get::<_, String>(0)).unwrap(), "wal");
    vec![(open(&file), Some(file)), (w, Some(wal)), (Connection::open_in_memory().unwrap(), None)]
}

fn rows(c: &Connection) -> i64 {
    assert_eq!(c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    c.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap()
}

/// 17 pages.
const FILL: &str = "CREATE TABLE t(x); INSERT INTO t VALUES (zeroblob(20000)), (zeroblob(20000)), (zeroblob(20000))";

/// A step, and the progress after it.
fn step(b: &Backup<'_, '_>, pages: i32) -> (StepResult, i32, i32) {
    let r = b.step(pages).unwrap();
    let Progress { remaining, pagecount, .. } = b.progress();
    (r, remaining, pagecount)
}

#[test]
fn a_transaction_not_committed_is_not_copied() -> Result<()> {
    let d = dir("uncommitted");
    for (i, (src, path)) in kinds(&d, "s").into_iter().enumerate() {
        src.execute_batch(FILL)?;
        for (mut dst, _) in kinds(&d, &format!("d{i}")) {
            // its own: busy at once, and nothing is copied
            src.execute_batch("BEGIN; INSERT INTO t VALUES (1)")?;
            {
                let b = Backup::new(&src, &mut dst)?;
                assert_eq!(step(&b, -1), (Busy, 0, 0));
                src.execute_batch("ROLLBACK")?;
                assert_eq!(step(&b, 2), (More, 15, 17));
                src.execute_batch("BEGIN; INSERT INTO t VALUES (1)")?;
                assert_eq!(step(&b, -1), (Busy, 15, 17));
                src.execute_batch("ROLLBACK")?;
                assert_eq!(step(&b, -1), (Done, 0, 17));
            }
            assert_eq!(rows(&dst), 3);
            // another connection's: what was committed before is copied
            if let Some(path) = &path {
                let other = open(path);
                other.execute_batch("BEGIN; INSERT INTO t VALUES (1)")?;
                assert_eq!(Backup::new(&src, &mut dst)?.step(-1)?, Done);
                other.execute_batch("ROLLBACK")?;
                assert_eq!(rows(&dst), 3);
            }
        }
        src.execute_batch("BEGIN; INSERT INTO t VALUES (1)")?;
        let e = src.backup(MAIN_DB, d.join("copy.db"), None::<fn(Progress)>).unwrap_err();
        assert_eq!(e.sqlite_error_code(), Some(::ox_rusqlite::ErrorCode::DatabaseBusy));
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn what_is_committed_between_steps_is_copied() -> Result<()> {
    let d = dir("between");
    for (i, (src, path)) in kinds(&d, "s").into_iter().enumerate() {
        for (mut dst, _) in kinds(&d, &format!("d{i}")) {
            src.execute_batch("DROP TABLE IF EXISTS t; VACUUM")?;
            src.execute_batch(FILL)?;
            {
                // by the source connection itself: a file's backup goes on,
                // a memory database's starts again
                let b = Backup::new(&src, &mut dst)?;
                assert_eq!(step(&b, 4), (More, 13, 17));
                src.execute_batch("INSERT INTO t VALUES (zeroblob(30000))")?;
                let left = if path.is_some() { 19 } else { 23 };
                assert_eq!(step(&b, 2), (More, left, 25));
                assert_eq!(step(&b, 2), (More, left - 2, 25));
                src.execute_batch("UPDATE t SET x = 5 WHERE rowid = 1")?;
                assert_eq!(b.step(-1)?, Done);
                assert_eq!(b.progress().remaining, 0);
                // it is over: what follows is not copied
                src.execute_batch("INSERT INTO t VALUES (6)")?;
                assert_eq!(b.step(-1)?, Done);
            }
            assert_eq!(rows(&dst), 4);
            assert_eq!(dst.query_row("SELECT x FROM t WHERE rowid = 1", [], |r| r.get::<_, i64>(0))?, 5);
            let Some(path) = &path else { continue };
            {
                // by another connection: it starts again
                let other = open(path);
                let b = Backup::new(&src, &mut dst)?;
                let (_, _, n) = step(&b, 4);
                other.execute_batch("INSERT INTO t VALUES (zeroblob(30000))")?;
                let (r, left, now) = step(&b, 2);
                assert_eq!((r, left), (More, now - 2));
                assert!(now > n);
                other.execute_batch("INSERT INTO t VALUES (7)")?;
                assert_eq!(b.step(1000)?, Done);
            }
            assert_eq!(rows(&dst), 7);
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn the_copy_of_a_wal_database_is_one() -> Result<()> {
    let d = dir("wal");
    let src = open(&d.join("s.db"));
    src.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    src.execute_batch(FILL)?;
    let to = d.join("copy.db");
    src.backup(MAIN_DB, &to, None::<fn(Progress)>)?;
    assert_eq!(std::fs::read(&to).unwrap()[18..20], [2, 2]);
    let copy = open(&to);
    assert_eq!(copy.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?, "wal");
    assert_eq!(rows(&copy), 3);
    // restored over a file in rollback mode, then written
    let mut dst = open(&d.join("d.db"));
    dst.restore(MAIN_DB, &to, None::<fn(Progress)>)?;
    assert_eq!(dst.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?, "wal");
    dst.execute_batch("INSERT INTO t VALUES (1)")?;
    assert_eq!(rows(&dst), 4);
    // a memory database stays one
    let mut mem = Connection::open_in_memory()?;
    mem.restore(MAIN_DB, &to, None::<fn(Progress)>)?;
    assert_eq!(mem.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?, "memory");
    mem.execute_batch("INSERT INTO t VALUES (1)")?;
    assert_eq!(rows(&mem), 4);
    drop((src, copy, dst));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_backup_holds_its_destination_and_leaves_its_source_alone() -> Result<()> {
    let d = dir("locks");
    let (sp, dp) = (d.join("s.db"), d.join("d.db"));
    let (src, mut dst) = (open(&sp), open(&dp));
    // an empty file is not written to
    dst.execute_batch("CREATE TABLE z(x)")?;
    assert_eq!(Backup::new(&src, &mut dst)?.step(-1)?, Done);
    assert_eq!(std::fs::metadata(&sp).unwrap().len(), 0);
    assert_eq!(dst.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get::<_, i64>(0))?, 0);

    src.execute_batch(FILL)?;
    dst.execute_batch("CREATE TABLE z(x)")?;
    let other = open(&dp);
    other.execute_batch("BEGIN IMMEDIATE")?;
    {
        let b = Backup::new(&src, &mut dst)?;
        assert_eq!(b.step(1)?, Busy);
        other.execute_batch("COMMIT")?;
        src.execute_batch("INSERT INTO t VALUES (1)")?;
        assert_eq!(b.step(1)?, More);
        assert!(other.execute_batch("INSERT INTO z VALUES (1)").is_err());
        // also in the steps that only count
        src.execute_batch("INSERT INTO t VALUES (2)")?;
        assert_eq!(b.step(1)?, More);
        assert!(other.execute_batch("INSERT INTO z VALUES (1)").is_err());
        // given up: the destination is as it was
    }
    other.execute_batch("INSERT INTO z VALUES (1)")?;
    assert_eq!(Backup::new(&src, &mut dst)?.step(-1)?, Done);
    assert_eq!(rows(&other), 5);
    // names
    assert!(Backup::new_with_names(&src, c"nope", &mut dst, MAIN_DB).is_err());
    assert!(Backup::new_with_names(&src, MAIN_DB, &mut dst, c"nope").is_err());
    src.execute_batch("ATTACH ':memory:' AS \"a\"\"b\"; CREATE TABLE \"a\"\"b\".t(x)")?;
    assert_eq!(Backup::new_with_names(&src, c"a\"b", &mut dst, MAIN_DB)?.step(-1)?, Done);
    assert_eq!(rows(&dst), 0);
    // the temporary database, before anything is in it
    assert_eq!(Backup::new_with_names(&src, c"temp", &mut dst, MAIN_DB)?.step(-1)?, Done);
    drop((src, dst, other));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn a_shared_cache_that_is_being_written_is_busy() -> Result<()> {
    let open = || Connection::open_with_flags("file:ox-backup-shared?mode=memory&cache=shared", OpenFlags::default());
    let (a, b) = (open()?, open()?);
    a.execute_batch(FILL)?;
    a.execute_batch("BEGIN; INSERT INTO t VALUES (1)")?;
    let mut dst = Connection::open_in_memory()?;
    {
        let backup = Backup::new(&b, &mut dst)?;
        assert_eq!(backup.step(-1)?, Busy);
        a.execute_batch("ROLLBACK")?;
        assert_eq!(backup.step(-1)?, Done);
    }
    assert_eq!(rows(&dst), 3);
    Ok(())
}

/// An instance's memory starts smaller than what these need at once.
#[test]
fn what_is_large_is_copied() -> Result<()> {
    let a = Connection::open_in_memory()?;
    a.execute_batch("CREATE TABLE t(x)")?;
    a.execute("INSERT INTO t VALUES (?1)", [vec![7u8; 200 << 20]])?;
    let whole = |c: &Connection| c.query_row("SELECT length(x) FROM t", [], |r| r.get::<_, i64>(0));
    let mut b = Connection::open_in_memory()?;
    assert_eq!(Backup::new(&a, &mut b)?.step(-1)?, Done);
    drop(a);
    assert_eq!(whole(&b)?, 200 << 20);
    let bytes = b.serialize("main")?.to_vec();
    let mut c = Connection::open_in_memory()?;
    c.deserialize_read_exact("main", &bytes[..], bytes.len(), false)?;
    assert_eq!(whole(&c)?, 200 << 20);
    Ok(())
}

/// Backups each way between two databases, both written meanwhile: every
/// copy is one state of its source, and no one waits for ever.
#[test]
fn backups_both_ways_while_writing() -> Result<()> {
    let d = dir("both");
    let paths = [d.join("a.db"), d.join("b.db")];
    for p in &paths {
        let c = Connection::open(p)?;
        c.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        c.execute_batch("CREATE TABLE t(x); CREATE TABLE u(x); INSERT INTO t VALUES (zeroblob(50000))")?;
    }
    std::thread::scope(|s| {
        for (from, to) in [(0, 1), (1, 0)] {
            let paths = &paths;
            s.spawn(move || {
                let src = Connection::open(&paths[from]).unwrap();
                let mut dst = Connection::open(&paths[to]).unwrap();
                for i in 0..20 {
                    {
                        let b = Backup::new(&src, &mut dst).unwrap();
                        for _ in 0..i % 5 {
                            b.step(3).unwrap();
                        }
                        // (the other thread may hold this one's destination)
                        while b.step(-1).unwrap() != Done {
                            std::thread::yield_now();
                        }
                    }
                    let same = "SELECT (SELECT count(*) FROM t) = 1 + (SELECT count(*) FROM u)";
                    assert!(dst.query_row(same, [], |r| r.get::<_, bool>(0)).unwrap());
                }
            });
            s.spawn(move || {
                let w = Connection::open(&paths[from]).unwrap();
                for _ in 0..40 {
                    w.execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (zeroblob(3000)); INSERT INTO u VALUES (1); COMMIT").unwrap();
                }
            });
        }
    });
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

#[test]
fn the_source_is_in_use_from_the_first_step_to_the_end() -> Result<()> {
    let d = dir("in-use");
    let from = open(&d.join("main.db"));
    from.execute_batch(&format!(
        "ATTACH '{}' AS \"a \"\"b\"; CREATE TABLE \"a \"\"b\".u(x); INSERT INTO u VALUES (zeroblob(20000))",
        d.join("other.db").display()
    ))?;
    let detach = || from.execute_batch("DETACH \"a \"\"b\"");
    let mut to = Connection::open_in_memory()?;
    {
        let b = Backup::new_with_names(&from, "a \"b", &mut to, "main")?;
        assert_eq!(b.step(1)?, StepResult::More);
        assert!(detach().unwrap_err().to_string().contains("is locked"));
        // (the steps go on after a commit)
        from.execute_batch("INSERT INTO u VALUES (zeroblob(20000)); CREATE TABLE \"a \"\"b\".v(x)")?;
        assert_eq!(b.step(-1)?, StepResult::Done);
        assert!(detach().unwrap_err().to_string().contains("is locked"));
    }
    detach()?;
    assert_eq!(to.query_row("SELECT count(*) + (SELECT count(*) FROM v) FROM u", [], |r| r.get::<_, i64>(0))?, 2);
    drop((from, to));
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A backup copies pages and does not read the schema (ox-sqlite issue 115).
#[test]
fn a_database_with_a_damaged_schema_is_copied() -> Result<()> {
    let d = dir("damaged");
    let broken = "PRAGMA writable_schema=ON; UPDATE sqlite_schema SET sql = 'CREATE TABLE broken(' WHERE name = 't'";
    for (i, size) in [512, 4096, 65536].into_iter().enumerate() {
        for (journal, damage) in [("delete", Some(broken)), ("wal", Some(broken)), ("delete", None)] {
            let name = format!("{journal}{i}{}", damage.is_some());
            let at = |what: &str| d.join(format!("{name}-{what}.db"));
            let c = open(&at("s"));
            c.execute_batch(&format!("PRAGMA page_size={size}; PRAGMA journal_mode={journal}; {FILL}"))?;
            if let Some(sql) = damage {
                c.execute_batch(sql)?;
            }
            drop(c);
            let mut bytes = std::fs::read(at("s")).unwrap();
            if damage.is_none() {
                // (a schema format of a later version)
                bytes[47] = 5;
                std::fs::write(at("s"), &bytes).unwrap();
            }
            let src = open(&at("s"));
            let refused = src.prepare("SELECT * FROM t").err().unwrap().to_string();

            let same = |copy: &Path| {
                let mut copy = std::fs::read(copy).unwrap();
                assert_eq!(copy.len(), bytes.len());
                // (the change counter, the schema cookie and the versions)
                for at in [24..28, 40..44, 92..100] {
                    copy[at.clone()].copy_from_slice(&bytes[at]);
                }
                assert!(copy == bytes, "{name}");
            };
            let mut dst = open(&at("d"));
            {
                let b = Backup::new(&src, &mut dst)?;
                assert_eq!(b.step(1)?, More);
                assert_eq!(b.progress().remaining + 1, b.progress().pagecount);
                b.run_to_completion(5, Duration::ZERO, None)?;
            }
            assert_eq!(dst.prepare("SELECT * FROM t").err().unwrap().to_string(), refused);
            // (what a write-ahead log holds is in the file then)
            drop(dst);
            same(&at("d"));
            src.backup(MAIN_DB, at("b"), None::<fn(Progress)>)?;
            same(&at("b"));
            let mut mem = Connection::open_in_memory()?;
            mem.execute_batch(&format!("PRAGMA page_size={size}"))?;
            mem.restore(MAIN_DB, at("b"), None::<fn(Progress)>)?;
            assert_eq!(mem.prepare("SELECT * FROM t").err().unwrap().to_string(), refused);

            // the source is held while it is copied, and followed
            if damage.is_some() {
                let mut dst = open(&at("f"));
                let b = Backup::new(&src, &mut dst)?;
                assert_eq!(b.step(1)?, More);
                let other = open(&at("s"));
                other.execute_batch("PRAGMA writable_schema=ON; CREATE TABLE more(x); INSERT INTO more VALUES (7)")?;
                assert_eq!(b.step(-1)?, Done);
                drop(b);
                dst.execute_batch("PRAGMA writable_schema=ON")?;
                let _ = dst.prepare("SELECT x FROM more");
                assert_eq!(dst.query_row("SELECT x FROM more", [], |r| r.get::<_, i64>(0))?, 7);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// In a transaction that has read nothing, and beside a query of another
/// database (ox-sqlite issue 136).
#[test]
fn a_step_leaves_its_source_unread() -> Result<()> {
    let d = dir("unread");
    for (i, (src, path)) in kinds(&d, "s").into_iter().enumerate() {
        src.execute_batch(FILL)?;
        src.execute_batch("ATTACH ':memory:' AS m; CREATE TABLE m.u AS SELECT 1 UNION ALL SELECT 2")?;
        let mut n = 3;
        for begin in [true, false] {
            let mut query = src.prepare("SELECT * FROM m.u")?;
            let mut open = query.query([])?;
            if begin {
                src.execute_batch("BEGIN")?;
            } else {
                open.next()?;
            }
            for pages in [-1, 5] {
                let mut dst = open_in(&d, &format!("d{i}-{begin}-{pages}.db"));
                {
                    let b = Backup::new(&src, &mut dst)?;
                    loop {
                        let r = b.step(pages)?;
                        assert_eq!(src.transaction_state(Some(MAIN_DB))?, TransactionState::None, "{i} {begin} {pages}");
                        if r == Done {
                            break;
                        }
                        assert_eq!(r, More);
                    }
                }
                assert_eq!(rows(&dst), n);
                // others go on writing, and the source sees it
                if let Some(path) = &path {
                    open_in(&d, path.to_str().unwrap()).execute_batch("INSERT INTO t VALUES (1)")?;
                    n += 1;
                }
            }
            drop(open);
            drop(query);
            if begin {
                assert_eq!(src.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, n);
                src.execute_batch("INSERT INTO t VALUES (2); COMMIT")?;
                n += 1;
            }
        }
        // one that has read stays as it was
        src.execute_batch("BEGIN; SELECT count(*) FROM t")?;
        let mut dst = Connection::open_in_memory()?;
        assert_eq!(Backup::new(&src, &mut dst)?.step(-1)?, Done);
        assert_eq!(src.transaction_state(Some(MAIN_DB))?, TransactionState::Read);
        assert_eq!(rows(&dst), n);
        src.execute_batch("COMMIT")?;
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// `name` in `d` (a whole path stays one).
fn open_in(d: &Path, name: &str) -> Connection {
    open(&d.join(name))
}

/// What others change between the steps of such a backup is in the copy.
#[test]
fn a_backup_in_a_transaction_follows_the_changes_of_others() -> Result<()> {
    let d = dir("follows");
    for (i, (src, path)) in kinds(&d, "s").into_iter().enumerate() {
        let Some(path) = path else { continue };
        src.execute_batch(FILL)?;
        let other = open(&path);
        src.execute_batch("BEGIN")?;
        let mut dst = open_in(&d, &format!("d{i}.db"));
        {
            let b = Backup::new(&src, &mut dst)?;
            assert_eq!(b.step(5)?, More);
            other.execute_batch("INSERT INTO t VALUES (1)")?;
            assert_eq!(b.step(5)?, More);
            other.execute_batch("INSERT INTO t VALUES (2)")?;
            assert_eq!(b.step(-1)?, Done);
        }
        assert_eq!(rows(&dst), 5);
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// A database is copied in pieces: neither side ever needs memory for all of
/// it (ox-sqlite: one of 2 GiB could not be copied).
#[test]
fn a_copy_needs_little_memory() -> Result<()> {
    let d = dir("memory");
    // (a limit for each side: they are two libraries here, one in rusqlite)
    let little = |c: &Connection| c.query_row("PRAGMA hard_heap_limit=8000000", [], |r| r.get::<_, i64>(0)).unwrap();
    let from = open(&d.join("from.db"));
    from.execute_batch(
        "PRAGMA synchronous=off; CREATE TABLE t(a INTEGER PRIMARY KEY, b);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000) INSERT INTO t SELECT i, zeroblob(1200) FROM n",
    )?;
    assert_eq!(little(&from), 8_000_000);
    for pages in [-1, 1000, 100_000] {
        let mut to = open(&d.join("to.db"));
        to.execute_batch("PRAGMA synchronous=off")?;
        little(&to);
        {
            let b = Backup::new(&from, &mut to)?;
            while b.step(pages)? != Done {}
            assert_eq!(b.progress().remaining, 0);
            assert!(b.progress().pagecount > 6000);
        }
        assert_eq!(rows(&to), 20_000);
        drop(to);
        std::fs::remove_file(d.join("to.db")).unwrap();
    }
    drop(from);
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// A copy of more than one piece, by steps of any size, while the source
/// changes: it is the source as it is at the end.
#[test]
fn pieces_and_changes() -> Result<()> {
    let d = dir("pieces");
    for (size, step) in [(512, 700), (65536, 20)] {
        for (i, (from, file)) in kinds(&d, &format!("from-{size}-{step}")).into_iter().enumerate() {
            let own = file.is_none();
            if own || i == 0 {
                from.execute_batch(&format!("PRAGMA page_size={size}"))?;
            }
            from.execute_batch(
                "CREATE TABLE t(a INTEGER PRIMARY KEY, b);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<3000) INSERT INTO t SELECT i, zeroblob(1100) FROM n",
            )?;
            let other = file.map(|f| open(&f));
            for changes in [0, 2] {
                let mut to = Connection::open_in_memory()?;
                {
                    let b = Backup::new(&from, &mut to)?;
                    let mut n = 0;
                    while b.step(step)? != Done {
                        n += 1;
                        if n <= changes {
                            other.as_ref().unwrap_or(&from).execute("UPDATE t SET b=b||?1 WHERE a%500=1", [n])?;
                        }
                    }
                }
                let sum = |c: &Connection| c.query_row("SELECT count(*)||' '||sum(length(b))||' '||max(b) FROM t", [], |r| r.get::<_, String>(0)).unwrap();
                assert_eq!((rows(&to), sum(&to)), (rows(&from), sum(&from)), "{size} {step} {i} {changes}");
            }
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// A source without pages still has a page size, which a destination in
/// memory cannot change to: refused, and nothing is lost there.
#[test]
fn a_source_without_pages_has_a_page_size() -> Result<()> {
    let from = Connection::open_in_memory()?;
    from.execute_batch("PRAGMA page_size=1024")?;
    let mut to = Connection::open_in_memory()?;
    to.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES(1)")?;
    let e = Backup::new(&from, &mut to)?.step(-1).unwrap_err();
    assert_eq!(e.to_string(), "attempt to write a readonly database");
    assert_eq!(rows(&to), 1);
    // (of the same page size: it is emptied)
    from.execute_batch("PRAGMA page_size=4096")?;
    assert_eq!(Backup::new(&from, &mut to)?.step(-1)?, Done);
    assert_eq!(to.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get::<_, i64>(0))?, 0);
    Ok(())
}

/// More than 2 GiB are copied, and by a step of a few pages as well
/// (ox-sqlite issue 249).
#[test]
fn more_than_two_gib() -> Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    const PAGE: u64 = 65536;
    const PAGES: u32 = (1 << 15) + 2;
    let last = u64::from(PAGES - 1) * PAGE;
    let d = dir("large");
    let (file, copy) = (d.join("from.db"), d.join("to.db"));
    let c = open(&file);
    c.execute_batch("PRAGMA page_size=65536; CREATE TABLE t(x); INSERT INTO t VALUES (1), (2)")?;
    drop(c);
    // (pages of nothing are added to the file: they are quicker to make so)
    let mut f = std::fs::OpenOptions::new().read(true).write(true).open(&file).unwrap();
    f.set_len(last + PAGE).unwrap();
    f.seek(SeekFrom::Start(28)).unwrap();
    f.write_all(&PAGES.to_be_bytes()).unwrap();
    f.seek(SeekFrom::Start(last)).unwrap();
    f.write_all(b"the last page").unwrap();
    drop(f);
    let from = open(&file);
    let mut to = open(&copy);
    to.execute_batch("PRAGMA synchronous=off; PRAGMA journal_mode=off")?;
    {
        let b = Backup::new(&from, &mut to)?;
        assert_eq!(step(&b, 5), (More, PAGES as i32 - 5, PAGES as i32));
        assert_eq!(step(&b, -1), (Done, 0, PAGES as i32));
    }
    assert_eq!(to.query_row("SELECT sum(x) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    drop((from, to));
    let mut f = std::fs::File::open(&copy).unwrap();
    assert_eq!(f.metadata().unwrap().len(), last + PAGE);
    f.seek(SeekFrom::Start(last)).unwrap();
    let mut b = [0; 13];
    f.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"the last page");
    drop(f);
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// About 3 MiB, which are three pieces.
const PIECES: &str = "CREATE TABLE t(x); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<3000) INSERT INTO t SELECT zeroblob(1000) FROM n";

/// Another connection reads or writes the destination: a step says that it is
/// busy and leaves it as it was, and the same backup goes on when it is free.
#[test]
fn a_destination_in_use_is_waited_for() -> Result<()> {
    let d = dir("busy-to");
    for (i, (from, _)) in kinds(&d, "from").into_iter().enumerate() {
        from.execute_batch(PIECES)?;
        for (n, held) in ["BEGIN; SELECT * FROM t", "BEGIN IMMEDIATE", "BEGIN EXCLUSIVE"].into_iter().enumerate() {
            let file = d.join(format!("to-{i}-{n}.db"));
            let mut to = open(&file);
            to.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (7)")?;
            let other = open(&file);
            other.execute_batch(held)?;
            {
                let b = Backup::new(&from, &mut to)?;
                assert_eq!(b.step(300)?, Busy, "{i} {n}");
                assert_eq!(b.step(-1)?, Busy, "{i} {n}");
                assert_eq!(other.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0))?, 7);
                other.execute_batch("COMMIT")?;
                assert_eq!(b.step(300)?, More, "{i} {n}");
                // (from the first page on it is the backup's alone)
                assert!(other.query_row("SELECT x FROM t", [], |_| Ok(())).unwrap_err().to_string().contains("locked"));
                assert_eq!(b.step(-1)?, Done, "{i} {n}");
            }
            assert_eq!((rows(&to), rows(&other)), (3000, 3000));
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// A source in a shared cache is copied in pieces too, and follows what the
/// cache's other connection commits between the steps.
#[test]
fn a_shared_cache_in_pieces() -> Result<()> {
    let d = dir("shared");
    let file = format!("file:{}?cache=shared", d.join("s.db").display()).replace('\\', "/");
    for name in ["file:ox-backup-pieces?mode=memory&cache=shared", &file] {
        let open = || Connection::open_with_flags(name, OpenFlags::default());
        let (a, b) = (open()?, open()?);
        a.execute_batch(PIECES)?;
        let mut to = Connection::open_in_memory()?;
        {
            let backup = Backup::new(&b, &mut to)?;
            assert_eq!(backup.step(300)?, More);
            a.execute_batch("INSERT INTO t VALUES (zeroblob(5000)); UPDATE t SET x='y' WHERE rowid=1")?;
            assert_eq!(backup.step(300)?, More);
            a.execute_batch("BEGIN; INSERT INTO t VALUES (1)")?;
            assert_eq!(backup.step(-1)?, Busy);
            a.execute_batch("COMMIT")?;
            assert_eq!(backup.step(-1)?, Done);
        }
        assert_eq!(rows(&to), 3002);
        assert_eq!(to.query_row("SELECT x FROM t WHERE rowid=1", [], |r| r.get::<_, String>(0))?, "y");
    }
    let _ = std::fs::remove_dir_all(&d);
    Ok(())
}

/// Both connections have the same file open: busy with a rollback journal, with
/// a write-ahead log it is written as it is.
#[test]
fn a_file_onto_itself() -> Result<()> {
    let d = dir("itself");
    for mode in ["delete", "wal"] {
        let file = d.join(format!("{mode}.db"));
        let from = open(&file);
        from.query_row(&format!("PRAGMA journal_mode={mode}"), [], |_| Ok(()))?;
        from.execute_batch(PIECES)?;
        let mut to = open(&file);
        for pages in [-1, 300] {
            let b = Backup::new(&from, &mut to)?;
            let steps = [b.step(pages)?, b.step(pages)?];
            assert_eq!(steps, if mode == "delete" { [Busy; 2] } else if pages < 0 { [Done; 2] } else { [More; 2] });
        }
        assert_eq!((rows(&from), rows(&to)), (3000, 3000), "{mode}");
        to.execute_batch("INSERT INTO t VALUES (1)")?;
        assert_eq!(rows(&from), 3001);
    }
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// Another connection writes all the time as a copy is made in pieces: each copy
/// is one state of the source, also of one that is in a `BEGIN` or beside a query
/// of another database, where nothing keeps the source between two pieces; and the
/// writer goes on.
#[test]
fn pieces_beside_a_writer() -> Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    let d = dir("beside-writer");
    let file = d.join("from.db");
    let c = open(&file);
    c.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    c.execute_batch(
        "PRAGMA synchronous=off; CREATE TABLE t(k INTEGER PRIMARY KEY, g, b); CREATE TABLE u(x);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<3000) INSERT INTO t SELECT i, 0, zeroblob(900) FROM n",
    )?;
    let (stop, writes) = (AtomicBool::new(false), AtomicU32::new(0));
    std::thread::scope(|s| {
        s.spawn(|| {
            let w = open(&file);
            w.execute_batch("PRAGMA synchronous=off").unwrap();
            while !stop.load(SeqCst) {
                // (it gets longer too)
                w.execute_batch("BEGIN IMMEDIATE; UPDATE t SET g=g+1 WHERE k%300=7; INSERT INTO u VALUES (zeroblob(3000)); COMMIT").unwrap();
                writes.fetch_add(1, SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        let copies = || -> Result<()> {
            for (how, step) in ["", "BEGIN", "query"].into_iter().flat_map(|how| [(how, -1), (how, 300), (how, 500)]) {
                for _ in 0..6 {
                    let from = open(&file);
                    from.execute_batch(if how == "BEGIN" { how } else { "" })?;
                    let mut query = from.prepare("SELECT 1 UNION ALL SELECT 2")?;
                    let mut rows = query.query([])?;
                    if how == "query" {
                        rows.next()?;
                    }
                    let mut to = Connection::open_in_memory()?;
                    {
                        let b = Backup::new(&from, &mut to)?;
                        while b.step(step)? != Done {}
                    }
                    let state = to.query_row("SELECT count(*), count(DISTINCT g) FILTER (WHERE k%300=7), max(g) - (SELECT count(*) FROM u) FROM t", [], |r| Ok([r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?]))?;
                    assert_eq!(state, [3000, 1, 0], "{how} {step}");
                    assert_eq!(to.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok", "{how} {step}");
                }
            }
            Ok(())
        };
        // (until there were commits enough beside them, which a slow machine takes
        // longer for; a writer that is kept out makes none)
        let (before, start) = (writes.load(SeqCst), std::time::Instant::now());
        let mut r = copies();
        while r.is_ok() && writes.load(SeqCst) <= before + 50 && start.elapsed().as_secs() < 60 {
            r = copies();
        }
        stop.store(true, SeqCst);
        r.unwrap();
        assert!(writes.load(SeqCst) > before + 50);
    });
    // (Windows deletes no file that is open)
    drop(c);
    std::fs::remove_dir_all(&d).unwrap();
    Ok(())
}

/// A whole copy ends beside a connection that does not rest, also where no
/// statement keeps the source as it is: in a `BEGIN` that has read nothing, and
/// beside a query of nothing in it. It is one state.
#[test]
fn a_whole_copy_that_nothing_keeps_ends_beside_a_writer() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let d = std::env::temp_dir().join(format!("ox-backup-restless-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for mode in ["wal", "delete"] {
        let path = d.join(format!("{mode}.db"));
        let open = || -> Result<Connection> {
            let c = Connection::open(&path)?;
            c.busy_timeout(Duration::from_secs(20))?;
            c.execute_batch("PRAGMA synchronous=OFF")?;
            Ok(c)
        };
        let (w, from) = (open()?, open()?);
        w.pragma_update_and_check(None, "journal_mode", mode, |_| Ok(()))?;
        w.execute_batch(
            "CREATE TABLE t(a INTEGER PRIMARY KEY, n, b);
             WITH RECURSIVE i(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM i WHERE i < 4000) INSERT INTO t SELECT i, 0, zeroblob(3900) FROM i",
        )?;
        let same = |c: &Connection| {
            c.query_row("SELECT (SELECT n FROM t WHERE a = 1) = (SELECT n FROM t WHERE a = 4000)", [], |r| r.get::<_, bool>(0))
        };
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let (w, stopped) = (w, &stop);
            s.spawn(move || {
                while !stopped.load(Relaxed) {
                    w.execute_batch("UPDATE t SET n = n + 1 WHERE a IN (1, 4000)").unwrap();
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
                for beside in [false, true] {
                    let mut query = from.prepare("SELECT 1 UNION ALL SELECT 2")?;
                    let mut rows = query.query([])?;
                    if beside {
                        rows.next()?;
                    } else {
                        from.execute_batch("BEGIN")?;
                    }
                    let mut to = Connection::open_in_memory()?;
                    let r = Backup::new(&from, &mut to)?.step(-1)?;
                    assert_eq!(r, StepResult::Done, "{mode} {beside}");
                    assert!(same(&to)?);
                    let out = d.join(format!("{mode}-{beside}.db"));
                    from.backup("main", &out, None::<fn(Progress)>)?;
                    let copy = Connection::open(&out)?;
                    assert!(same(&copy)?);
                    assert_eq!(copy.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
                    drop(rows);
                    if !beside {
                        from.execute_batch("COMMIT")?;
                    }
                }
                Ok(())
            }));
            stop.store(true, Relaxed);
            r.unwrap()
        })?;
    }
    let _ = std::fs::remove_dir_all(d);
    Ok(())
}

/// Each step waits for the source as long as the busy timeout says.
#[test]
fn every_step_has_the_whole_busy_timeout() -> Result<()> {
    let p = std::env::temp_dir().join(format!("ox-backup-each-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let from = Connection::open(&p)?;
    from.execute_batch("CREATE TABLE t(x); WITH RECURSIVE i(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM i WHERE i < 400) INSERT INTO t SELECT zeroblob(3000) FROM i")?;
    from.busy_timeout(Duration::from_millis(500))?;
    for begin in ["", "BEGIN"] {
        from.execute_batch(begin)?;
        let mut to = Connection::open_in_memory()?;
        let b = Backup::new(&from, &mut to)?;
        for i in 0..8 {
            let other = Connection::open(&p)?;
            other.execute_batch("BEGIN EXCLUSIVE")?;
            let ends = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                other.execute_batch("COMMIT").unwrap();
            });
            assert_eq!(b.step(10)?, StepResult::More, "{begin} {i}");
            ends.join().unwrap();
        }
        drop(b);
        if !begin.is_empty() {
            from.execute_batch("COMMIT")?;
        }
    }
    drop(from);
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// A backup from memory goes on after a write that changed nothing, and begins
/// again after one that did, also when another step has come between.
#[test]
fn a_write_of_nothing_is_no_change() -> Result<()> {
    let from = Connection::open_in_memory()?;
    from.execute_batch("CREATE TABLE t(a, b); WITH RECURSIVE i(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM i WHERE i < 400) INSERT INTO t SELECT i, zeroblob(3000) FROM i")?;
    let mut to = Connection::open_in_memory()?;
    let b = Backup::new(&from, &mut to)?;
    let left = |sql: &str| -> Result<i32> {
        from.execute_batch(sql)?;
        assert_eq!(b.step(50)?, More, "{sql}");
        Ok(b.progress().pagecount - b.progress().remaining)
    };
    assert_eq!(left("")?, 50);
    assert_eq!(left("UPDATE t SET b = 1 WHERE a = -1")?, 100);
    assert_eq!(left("BEGIN IMMEDIATE; COMMIT")?, 150);
    assert_eq!(left("UPDATE t SET b = 'new' WHERE a = 1")?, 50);
    assert_eq!(left("DELETE FROM t WHERE a = -1")?, 100);
    assert_eq!(left("DELETE FROM t WHERE a = 400")?, 50);
    while b.step(50)? == More {
        from.execute_batch("UPDATE t SET b = 1 WHERE a = -1")?;
    }
    drop(b);
    let all = |c: &Connection| c.query_row("SELECT count(*), sum(a), sum(length(b)), min(b) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)));
    assert_eq!(all(&to)?, all(&from)?);
    Ok(())
}

/// A backup of a file goes on after its own connection's writes, also in a
/// transaction that has read nothing, and begins again there after another's.
#[test]
fn own_writes_do_not_begin_it_again() -> Result<()> {
    for journal in ["DELETE", "WAL"] {
        let p = std::env::temp_dir().join(format!("ox-backup-own-{journal}-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let from = Connection::open(&p)?;
        from.execute_batch(&format!("PRAGMA journal_mode={journal}; CREATE TABLE t(a, b); WITH RECURSIVE i(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM i WHERE i < 400) INSERT INTO t SELECT i, zeroblob(3000) FROM i"))?;
        let other = Connection::open(&p)?;
        let mut to = Connection::open_in_memory()?;
        let b = Backup::new(&from, &mut to)?;
        let step = |by: &Connection, sql: &str| -> Result<i32> {
            by.execute_batch(sql)?;
            from.execute_batch("BEGIN")?;
            let r = b.step(50)?;
            assert_eq!(from.transaction_state(Some(MAIN_DB))?, TransactionState::None);
            from.execute_batch("COMMIT")?;
            assert_eq!(r, More, "{journal}: {sql}");
            Ok(b.progress().pagecount - b.progress().remaining)
        };
        assert_eq!(step(&from, "")?, 50);
        assert_eq!(step(&from, "UPDATE t SET b = 'one' WHERE a = 1")?, 100);
        assert_eq!(step(&from, "UPDATE t SET b = 1 WHERE a = -1")?, 150);
        assert_eq!(step(&other, "UPDATE t SET b = 'two' WHERE a = 2")?, 50);
        assert_eq!(step(&from, "UPDATE t SET b = 'three' WHERE a = 400")?, 100);
        assert_eq!(step(&other, "UPDATE t SET b = 'four' WHERE a = 4")?, 50);
        let mut steps = 0;
        loop {
            from.execute_batch("UPDATE t SET b = b || '.' WHERE a = 1; BEGIN")?;
            let r = b.step(50)?;
            from.execute_batch("COMMIT")?;
            steps += 1;
            assert!(steps < 20, "{journal}: it never ends");
            if r != More {
                break;
            }
        }
        drop(b);
        let all = |c: &Connection| c.query_row("SELECT count(*), sum(a), sum(length(b)), (SELECT b FROM t WHERE a = 1) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)));
        assert_eq!(all(&to)?, all(&from)?);
        drop((from, other));
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// Whatever is written, by whom and when around steps in a transaction that
/// has read nothing, the copy that is finished is the source as it is then.
#[test]
fn a_step_that_goes_on_misses_no_change() -> Result<()> {
    fn all(c: &Connection) -> Result<Vec<(i64, String, i64)>> {
        c.prepare("SELECT a, b, length(c) FROM t ORDER BY a")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
    }
    let d = dir("misses");
    // (nothing, or a write by one of the two before the BEGIN, in it before the
    // step or in it after the step, or one rolled back)
    let events: Vec<(u8, u8)> = std::iter::once((0, 9)).chain((1..4).flat_map(|who| (0..3).map(move |at| (who, at)))).chain([(4, 0)]).collect();
    for journal in ["DELETE", "WAL"] {
        for (i, first) in events.iter().enumerate() {
            for (j, second) in events.iter().enumerate() {
                let what = format!("{journal} {first:?} {second:?}");
                let p = d.join(format!("{journal}-{i}-{j}.db"));
                let from = Connection::open(&p)?;
                from.execute_batch(&format!(
                    "PRAGMA page_size=512; PRAGMA journal_mode={journal}; PRAGMA synchronous=OFF; CREATE TABLE t(a INTEGER PRIMARY KEY, b, c);
                     WITH RECURSIVE i(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM i WHERE i < 24) INSERT INTO t SELECT i, '', zeroblob(400) FROM i"
                ))?;
                let other = Connection::open(&p)?;
                other.execute_batch("PRAGMA synchronous=OFF")?;
                from.busy_timeout(Duration::ZERO)?;
                other.busy_timeout(Duration::ZERO)?;
                let mut to = Connection::open_in_memory()?;
                let b = Backup::new(&from, &mut to)?;
                let mut source = None;
                for step in 0..40 {
                    let (who, when) = *[first, second].get(step).copied().unwrap_or(&events[0]);
                    let row = [1, 24][step % 2];
                    // (it may be refused: the other one is writing)
                    let event = |at: u8| {
                        if at == when {
                            let _ = match who {
                                1 => from.execute_batch(&format!("UPDATE t SET b = 'own {step}' WHERE a = {row}")),
                                2 => other.execute_batch(&format!("UPDATE t SET b = 'other {step}' WHERE a = {row}")),
                                3 => other.execute_batch(&format!("INSERT INTO t(b, c) VALUES ('more', zeroblob(900)); DELETE FROM t WHERE a = {row}")),
                                _ => from.execute_batch("BEGIN; UPDATE t SET b = 'never'; ROLLBACK"),
                            };
                        }
                    };
                    event(0);
                    from.execute_batch("BEGIN")?;
                    event(1);
                    if b.step(6)? == Done {
                        source = Some(all(&other)?);
                    }
                    event(2);
                    if from.execute_batch("COMMIT").is_err() {
                        from.execute_batch("ROLLBACK")?;
                    }
                    if source.is_some() {
                        break;
                    }
                }
                drop(b);
                assert_eq!(Some(all(&to)?), source, "{what}");
                assert_eq!(to.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok", "{what}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
    Ok(())
}

/// As `own_writes_do_not_begin_it_again`, when the pages changed, or changed and
/// rolled back, are of a piece that the destination has taken.
#[test]
fn a_change_of_pages_already_taken_does_not_end_it() -> Result<()> {
    let d = dir("taken");
    for journal in ["DELETE", "WAL"] {
        for begin in [false, true] {
            for (sql, goes_on) in [
                ("UPDATE t SET b = 'some' WHERE a < 9", true),
                ("UPDATE t SET b = 'all'", true),
                // (in WAL mode the library may begin again after a rollback)
                ("BEGIN; UPDATE t SET b = 'never'; ROLLBACK", journal == "DELETE"),
                ("BEGIN; UPDATE t SET b = 'never'; ROLLBACK; UPDATE t SET b = 'one' WHERE a = 1", journal == "DELETE"),
            ] {
                let what = format!("{journal}, {begin}: {sql}");
                let p = d.join("a.db");
                let from = Connection::open(&p)?;
                // (a cache smaller than what is changed: it is written before the end)
                from.execute_batch(&format!(
                    "PRAGMA journal_mode={journal}; PRAGMA synchronous=OFF; PRAGMA cache_size=20; CREATE TABLE t(a INTEGER PRIMARY KEY, b, c);
                     WITH RECURSIVE i(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM i WHERE i < 1500) INSERT INTO t SELECT i, '', zeroblob(3000) FROM i"
                ))?;
                let mut to = Connection::open_in_memory()?;
                let b = Backup::new(&from, &mut to)?;
                let mut steps = 0;
                loop {
                    if steps == 2 || steps == 3 {
                        from.execute_batch(sql)?;
                    }
                    if begin {
                        from.execute_batch("BEGIN")?;
                    }
                    let r = b.step(400).unwrap_or_else(|e| panic!("{what}: {e}"));
                    if begin {
                        from.execute_batch("COMMIT")?;
                    }
                    steps += 1;
                    if r == Done {
                        break;
                    }
                    assert_eq!(r, More, "{what}");
                    assert!(steps < 12, "{what}: it does not end");
                }
                assert!(steps == 4 || !goes_on, "{what}: {steps} steps");
                drop(b);
                let all = |c: &Connection| c.query_row("SELECT count(*), group_concat(DISTINCT b), sum(length(c)), (SELECT b FROM t WHERE a = 1) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)));
                assert_eq!(all(&to)?, all(&from)?, "{what}");
                assert_eq!(to.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok", "{what}");
                drop(from);
                std::fs::remove_file(&p).unwrap();
            }
        }
    }
    let _ = std::fs::remove_dir_all(d);
    Ok(())
}
