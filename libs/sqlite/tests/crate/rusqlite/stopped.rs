//! After a panic that went through the engine nothing uses its instance again
//! (ox-sqlite issue 66): every call that can fail does, closing writes nothing,
//! the file is as after a crash and opens anew at once, with every committed
//! row; other databases go on. The panic is a closure's, given to ox-sqlite
//! (whose closures' panics go through the engine, in the middle of what it
//! does; those given to this crate are caught before it).
//! Safe code only.
#![forbid(unsafe_code)]

use ::ox_rusqlite::{Connection, Error, ErrorCode, Result};
use ::ox_sqlite::{FunctionFlags, Handle, Library, sqlite3_context, sqlite3_value};
use std::panic::{AssertUnwindSafe, catch_unwind};

const COMMITTED: i64 = 1000;

/// A table with an index and `COMMITTED` rows, and `boom(i)`: i, or a panic for
/// one of the rows an INSERT after it takes through it.
fn database(path: &str, mode: &str) -> Result<Connection> {
    let c = Connection::open(path)?;
    c.execute_batch(&format!(
        "PRAGMA page_size = 1024; PRAGMA journal_mode = {mode}; CREATE TABLE t(k INTEGER PRIMARY KEY, v TEXT); CREATE INDEX tv ON t(v);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {COMMITTED})
           INSERT INTO t SELECT i, printf('%060d', i * 7919 % 100003) FROM n"
    ))?;
    {
        let (mut l, db) = c.capi();
        l.sqlite3_create_function(
            db,
            "boom",
            1,
            FunctionFlags::SQLITE_UTF8,
            Some(Box::new(|l: &mut Library, ctx: Option<Handle<sqlite3_context>>, args: &[Handle<sqlite3_value>]| {
                let i = l.sqlite3_value_int64(args[0]);
                assert!(i != COMMITTED + 700, "boom");
                l.sqlite3_result_int64(ctx.unwrap(), i);
            })),
            None,
            None,
        )
        .unwrap();
    }
    Ok(c)
}

fn count(c: &Connection) -> Result<i64> {
    c.query_row("SELECT count(*) FROM t NOT INDEXED", [], |r| r.get(0))
}

fn stopped<T: std::fmt::Debug>(r: Result<T>) {
    match r {
        Err(Error::SqliteFailure(e, Some(m))) => {
            assert_eq!(e.code, ErrorCode::InternalMalfunction);
            assert!(m.contains("open the database anew"), "{m}");
        }
        r => panic!("not refused: {r:?}"),
    }
}

#[test]
fn a_panic_in_the_middle_of_a_write() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-rusqlite-stopped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let other = Connection::open(dir.join("other.db"))?;
    other.execute_batch("CREATE TABLE o(x); INSERT INTO o VALUES (1)")?;
    let insert = format!(
        "WITH RECURSIVE n(i) AS (SELECT {COMMITTED} + 1 UNION ALL SELECT i + 1 FROM n WHERE i < {COMMITTED} + 900)
           INSERT INTO t SELECT boom(i), printf('%060d', i * 7919 % 100003) FROM n"
    );
    for mode in ["delete", "wal"] {
        for transaction in [false, true] {
            let path = dir.join(format!("{mode}-{transaction}.db"));
            let path = path.to_str().unwrap();
            let c = database(path, mode)?;
            let beside = Connection::open(path)?;
            let mut select = c.prepare("SELECT count(*) FROM t")?;
            // (one whose names were asked for before, and one's never)
            let sum = |st: &mut ::ox_rusqlite::Statement<'_>| st.query_row(&[(":a", &1), (":b", &2)], |r| r.get::<_, i64>(0));
            let (mut named, mut fresh) = (c.prepare("SELECT :a + :b")?, c.prepare("SELECT :a + :b")?);
            for _ in 0..3 {
                assert_eq!(sum(&mut named)?, 3);
            }
            if transaction {
                c.execute_batch("BEGIN")?;
            }
            let p = catch_unwind(AssertUnwindSafe(|| c.execute_batch(&insert))).unwrap_err();
            assert_eq!(p.downcast_ref::<&str>(), Some(&"boom"));

            // nothing more on the connection
            stopped(c.execute("INSERT INTO t VALUES (-1, 'x')", []));
            stopped(c.execute_batch("COMMIT"));
            stopped(c.prepare("SELECT 1"));
            stopped(select.query_row([], |r| r.get::<_, i64>(0)));
            stopped(sum(&mut named));
            stopped(sum(&mut fresh));

            // the others of the file go on, after what a crash leaves
            assert_eq!(count(&beside)?, COMMITTED, "{mode} {transaction}");
            // the file has every committed row and is free at once
            let new = Connection::open(path)?;
            assert_eq!(count(&new)?, COMMITTED, "{mode} {transaction}");
            assert_eq!(new.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
            new.execute("INSERT INTO t VALUES (-1, 'after')", [])?;
            // (also once more, when SQLite has removed the log)
            drop(new);
            let new = Connection::open(path)?;
            assert_eq!(count(&new)?, COMMITTED + 1, "{mode} {transaction}");

            // and closing what stopped changes nothing
            drop((select, named, fresh));
            drop((c, beside));
            assert_eq!(count(&new)?, COMMITTED + 1);
            drop(new);
            let again = Connection::open(path)?;
            assert_eq!(count(&again)?, COMMITTED + 1);
            assert_eq!(again.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?, "ok");
        }
    }
    assert_eq!(other.query_row("SELECT x FROM o", [], |r| r.get::<_, i64>(0))?, 1);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn a_panic_of_the_programs_own_is_not_the_engines() -> Result<()> {
    let c = Connection::open_in_memory()?;
    c.create_scalar_function("mine", 0, ::ox_rusqlite::functions::FunctionFlags::SQLITE_UTF8, |_| -> Result<i64> { panic!("mine") })?;
    assert!(c.query_row("SELECT mine()", [], |r| r.get::<_, i64>(0)).is_err());
    assert_eq!(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?, 1);
    let r = catch_unwind(AssertUnwindSafe(|| c.query_row("SELECT 2", [], |_| -> Result<()> { panic!("a row's") })));
    assert!(r.is_err());
    assert_eq!(c.query_row("SELECT 3", [], |r| r.get::<_, i64>(0))?, 3);
    Ok(())
}
