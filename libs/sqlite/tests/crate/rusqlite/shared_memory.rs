//! A database in memory that connections share by its name lives in one library.
//! A connection of another one is told so, by `ATTACH` and as it is opened: it
//! never gets an empty database of its own (ox-sqlite issue 258). Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::{Connection, ErrorCode, OpenFlags, Result};
use std::path::PathBuf;

/// The three ways to share, with a name that is this test's own (`file::memory:`
/// has none: one test at a time has that).
fn names(test: &str) -> [String; 3] {
    [format!("file:{test}?mode=memory&cache=shared"), format!("file:/{test}?vfs=memdb"), "file::memory:?cache=shared".into()]
}

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn file(test: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ox-shared-memory-{test}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn attach(c: &Connection, name: &str) -> Result<()> {
    c.execute("ATTACH ?1 AS m", [name]).map(|_| ())
}

fn count(c: &Connection, table: &str) -> Result<i64> {
    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
}

fn refused<T: std::fmt::Debug>(r: Result<T>, name: &str) {
    let e = r.unwrap_err();
    let name = name.trim_start_matches("file:").split('?').next().unwrap();
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::CannotOpen), "{e}");
    assert!(e.to_string().contains(&format!("\"{name}\" is in use")) && e.to_string().contains("open it by its name first"), "{e}");
}

/// Two connections of one file, or of two, that attach it; and one that attaches
/// what another has open, or opens what another has attached.
#[test]
fn a_second_library_is_refused_the_name() -> Result<()> {
    let _one = one_at_a_time();
    let (p, q) = (file("second-1"), file("second-2"));
    for name in names("second") {
        for other in [&p, &q] {
            let (a, b) = (Connection::open(&p)?, Connection::open(other)?);
            attach(&a, &name)?;
            a.execute_batch("CREATE TABLE m.t(x); INSERT INTO m.t VALUES (1)")?;
            refused(attach(&b, &name), &name);
            // (also written into the statement, each time, and in a script)
            refused(b.execute(&format!("attach database '{name}' as m"), []), &name);
            let hex: String = name.bytes().map(|b| format!("{b:02x}")).collect();
            let (start, end) = name.split_at(7);
            for named in [
                format!("[{name}]"), format!("`{name}`"), format!("('{name}')"), format!("x'{hex}'"), format!("CAST(x'{hex}' AS TEXT)"),
                format!("'{start}' /* AS */ || '{end}'"), format!("(SELECT '{name}' AS n)"), format!("printf('%s', '{name}')"),
            ] {
                refused(b.execute(&format!("ATTACH DATABASE {named} AS m"), []), &name);
            }
            refused(b.execute("ATTACH ?1 AS m", [name.as_bytes()]), &name);
            refused(b.execute("ATTACH ?1 || ?2 AS m", [start, end]), &name);
            let mut again = b.prepare("ATTACH :name AS m")?;
            refused(again.execute([&name]), &name);
            refused(again.execute([&name]), &name);
            drop(again);
            refused(b.execute_batch(&format!("CREATE TABLE IF NOT EXISTS f(x); ATTACH \"{name}\" AS m; CREATE TABLE m.t(x)")), &name);
            refused(Connection::open(&name), &name);
            assert_eq!((count(&a, "m.t")?, count(&b, "f")?), (1, 0));
            assert!(count(&b, "m.t").is_err());
        }
        // it is open: another database's connection does not reach it
        let (a, b) = (Connection::open(&name)?, Connection::open(&p)?);
        refused(attach(&b, &name), &name);
        // (what the error says to do; by a VFS that has files, which that of the
        // second name is not)
        let c = Connection::open(&name)?;
        a.execute_batch("CREATE TABLE main.t(x); INSERT INTO main.t VALUES (1), (2)")?;
        assert_eq!(count(&c, "main.t")?, 2);
        if !name.contains("vfs") {
            for x in [&a, &c] {
                x.execute("ATTACH ?1 AS f", [p.to_str().unwrap()])?;
                assert_eq!(count(x, "f.f")?, 0);
            }
        }
    }
    let _ = (std::fs::remove_file(p), std::fs::remove_file(q));
    Ok(())
}

/// The name as SQLite reads it, however it is written.
#[test]
fn a_name_however_it_is_written() -> Result<()> {
    let _one = one_at_a_time();
    let (a, b) = (Connection::open_in_memory()?, Connection::open_in_memory()?);
    attach(&a, "file:writ?mode=memory&cache=shared")?;
    for name in ["file:%77rit?cache=shared&mode=memory", "file:writ?mode=ro&mode=memory&cache=private&cache=shared#x", "file:writ?mode=%6demory&cache=share%64", "file:writ%00x?mode=memory&cache=shared"] {
        assert!(attach(&b, name).unwrap_err().to_string().contains("\"writ\" is in use"), "{name}");
    }
    // a connection opened with a shared cache attaches with one
    let c = Connection::open_with_flags("file:none?mode=memory", OpenFlags::default() | OpenFlags::SQLITE_OPEN_SHARED_CACHE)?;
    refused(attach(&c, "file:writ?mode=memory"), "writ");
    // and by the VFS and the flags it was opened with
    attach(&a, "file:/vfs?vfs=memdb").unwrap_err();
    a.execute_batch("DETACH m; ATTACH 'file:/vfs?vfs=memdb' AS m")?;
    let d = Connection::open_with_flags_and_vfs("/other", OpenFlags::default(), "memdb")?;
    refused(attach(&d, "/vfs"), "/vfs");
    refused(attach(&Connection::open("file:/third?vfs=memdb")?, "/vfs"), "/vfs");
    a.execute_batch("DETACH m; ATTACH 'file:flag?mode=memory&cache=shared' AS m")?;
    let flags = OpenFlags::default() | OpenFlags::SQLITE_OPEN_SHARED_CACHE | OpenFlags::SQLITE_OPEN_MEMORY;
    refused(Connection::open_with_flags("file:flag", flags), "flag");
    drop(Connection::open_with_flags("flag", flags)?);
    Ok(())
}

/// What nobody else can have is nobody's name.
#[test]
fn a_private_database_is_never_refused() -> Result<()> {
    let _one = one_at_a_time();
    let p = file("private");
    let (a, b) = (Connection::open(&p)?, Connection::open(&p)?);
    let file_shared = format!("file:{}?cache=shared", p.with_extension("other").display()).replace('\\', "/");
    for name in [
        ":memory:", "", "file::memory:", "file:priv?mode=memory", "file:priv?mode=memory&cache=private", "file:priv?mode=memory&x=%20",
        "file:priv?mode=memory&cache=shared&cache=private", "file:priv?vfs=memdb", "file:?mode=memory&cache=shared", &file_shared,
    ] {
        for c in [&a, &b] {
            attach(c, name).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        if name != file_shared {
            a.execute_batch("CREATE TABLE m.t(x)")?;
            assert!(count(&b, "m.t").is_err(), "{name}");
            drop([Connection::open(name)?, Connection::open(name)?]);
        }
        for c in [&a, &b] {
            c.execute_batch("DETACH m")?;
        }
    }
    drop((a, b));
    let _ = (std::fs::remove_file(p.with_extension("other")), std::fs::remove_file(p));
    Ok(())
}

/// The name is free when the last who used it has detached or closed it, or never
/// had it.
#[test]
fn a_name_is_free_again() -> Result<()> {
    let _one = one_at_a_time();
    let p = file("free");
    for name in names("free") {
        let (a, b) = (Connection::open(&p)?, Connection::open(&p)?);
        attach(&a, &name)?;
        a.execute_batch("ATTACH ':memory:' AS o; DETACH o")?;
        refused(attach(&b, &name), &name);
        a.execute_batch("DETACH m")?;
        attach(&b, &name)?;
        refused(attach(&a, &name), &name);
        drop(b);
        // an `ATTACH` that fails has nothing
        assert!(a.execute("ATTACH ?1 AS main", [&name]).is_err());
        let b = Connection::open(&p)?;
        attach(&b, &name)?;
        assert!(b.execute("ATTACH ?1 AS m", [&name]).is_err());
        assert!(b.execute_batch("DETACH nothing").is_err());
        refused(attach(&a, &name), &name);
        // nor one that is gone by a panic
        let at = name.clone();
        let r = std::thread::spawn(move || {
            attach(&b, &at).unwrap_err();
            let _b = b;
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(r.join().is_err());
        attach(&a, &name)?;
        // and by its own name, by one of two and by the last
        a.execute_batch("DETACH m")?;
        let (c, d) = (Connection::open(&name)?, Connection::open(&name)?);
        c.execute_batch("CREATE TABLE t(x)")?;
        assert_eq!(count(&d, "t")?, 0);
        drop(c);
        refused(attach(&a, &name), &name);
        d.close().unwrap();
        attach(&a, &name)?;
        assert!(count(&a, "m.t").is_err());
    }
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// Many at once: one library has it, and none an empty database.
#[test]
fn threads_that_want_one_name() -> Result<()> {
    let _one = one_at_a_time();
    let p = file("threads");
    Connection::open(&p)?.execute_batch("CREATE TABLE f(x)")?;
    for name in names("threads") {
        for round in 0..60 {
            let at_once = std::sync::Barrier::new(4);
            let had: Vec<bool> = std::thread::scope(|s| {
                let all: Vec<_> = (0..4)
                    .map(|i| {
                        let (name, at_once, p) = (&name, &at_once, &p);
                        s.spawn(move || {
                            let c = if i == 3 { None } else { Some(Connection::open(p).unwrap()) };
                            at_once.wait();
                            let (c, r) = match c {
                                Some(c) => {
                                    let r = attach(&c, name);
                                    (Some(c), r)
                                }
                                None => Connection::open(name).map_or_else(|e| (None, Err(e)), |c| (Some(c), Ok(()))),
                            };
                            // (they have it until all have tried)
                            at_once.wait();
                            drop(c);
                            r.map_err(|e| assert!(e.to_string().contains("is in use"), "{e}")).is_ok()
                        })
                    })
                    .collect();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert_eq!(had.iter().filter(|h| **h).count(), 1, "{name} {round}: {had:?}");
        }
    }
    let _ = std::fs::remove_file(p);
    Ok(())
}

/// Connections that share a library, as those of one file do where memory is
/// limited, share what they attach.
#[cfg(target_os = "linux")]
#[test]
fn connections_of_one_library_share_it() {
    let out = std::process::Command::new("sh")
        .args(["-c", "ulimit -v 7000000 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "child_of_one_library", "--ignored", "--test-threads=1"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}
#[cfg(target_os = "linux")]
#[test]
#[ignore = "run by connections_of_one_library_share_it"]
fn child_of_one_library() -> Result<()> {
    let p = file("one");
    for name in names("one") {
        let (a, b) = (Connection::open(&p)?, Connection::open(&p)?);
        attach(&a, &name)?;
        attach(&b, &name)?;
        a.execute_batch("CREATE TABLE m.t(x); INSERT INTO m.t VALUES (1)")?;
        assert_eq!(count(&b, "m.t")?, 1);
        // (another library, until both have ended)
        let c = Connection::open_in_memory()?;
        drop(a);
        refused(attach(&c, &name), &name);
        drop(b);
        attach(&c, &name)?;
        drop(c);
        // (one of them opened where one that had it attached has been closed)
        let keeps = Connection::open(&p)?;
        let a = Connection::open(&p)?;
        attach(&a, &name)?;
        drop(a);
        let again = Connection::open(&p)?;
        attach(&Connection::open_in_memory()?, &name)?;
        drop((keeps, again));
    }
    let _ = std::fs::remove_file(p);
    Ok(())
}
