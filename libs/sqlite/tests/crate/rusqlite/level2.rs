//! SQLite's Level 2 API (the crate ox-rusqlite, rusqlite's shape: D30)
//! from the safe translation: written as a rusqlite user writes it. The
//! measure of Level 2 is rusqlite's own suite; these check the
//! core on their own.
#![forbid(unsafe_code)]

use ::ox_rusqlite::types::{Null, Type, Value, ValueRef};
use ::ox_rusqlite::{
    Connection, DropBehavior, Error, ErrorCode, OpenFlags, OptionalExtension, Result, TransactionBehavior, named_params,
    params, params_from_iter,
};

fn conn() -> Connection {
    Connection::open_in_memory().unwrap()
}

#[test]
fn execute_and_query() -> Result<()> {
    let db = conn();
    db.execute_batch("CREATE TABLE foo(x INTEGER, y TEXT); INSERT INTO foo VALUES (1, 'one')")?;
    assert_eq!(db.execute("INSERT INTO foo VALUES (?1, ?2)", (2, "two"))?, 1);
    assert_eq!(db.execute("INSERT INTO foo VALUES (?1, ?2)", params![3, "three"])?, 1);
    assert_eq!(db.last_insert_rowid(), 3);
    assert_eq!(db.changes(), 1);
    assert_eq!(db.total_changes(), 3);
    let mut stmt = db.prepare("SELECT x, y FROM foo WHERE x >= ?1 ORDER BY x")?;
    assert_eq!(stmt.column_names().collect::<Vec<_>>(), vec!["x", "y"]);
    let rows: Vec<(i64, String)> = stmt.query_map([2], |r| Ok((r.get(0)?, r.get("y")?)))?.collect::<Result<_>>()?;
    assert_eq!(rows, vec![(2, "two".to_owned()), (3, "three".to_owned())]);
    let mut rows = stmt.query([0])?;
    let mut n = 0;
    while let Some(row) = rows.next()? {
        n += row.get::<_, i64>(0)?;
    }
    assert_eq!(n, 6);
    Ok(())
}

#[test]
fn query_row_and_optional() -> Result<()> {
    let db = conn();
    db.execute_batch("CREATE TABLE t(a)")?;
    let n: i64 = db.query_row("SELECT count(*) FROM t", [], |r| r.get(0))?;
    assert_eq!(n, 0);
    let none: Option<i64> = db.query_row("SELECT a FROM t", [], |r| r.get(0)).optional()?;
    assert_eq!(none, None);
    assert_eq!(db.query_row("SELECT a FROM t", [], |r| r.get::<_, i64>(0)), Err(Error::QueryReturnedNoRows));
    Ok(())
}

#[test]
fn values_round_trip() -> Result<()> {
    let db = conn();
    db.execute_batch("CREATE TABLE v(i, r, t, b, n)")?;
    let blob = vec![0u8, 1, 2, 255];
    db.execute("INSERT INTO v VALUES (?, ?, ?, ?, ?)", params![i64::MIN, 1.5, "héllo\0x", blob, Null])?;
    db.query_row("SELECT i, r, t, b, n, typeof(t) FROM v", [], |r| {
        assert_eq!(r.get::<_, i64>(0)?, i64::MIN);
        assert_eq!(r.get::<_, f64>(1)?, 1.5);
        assert_eq!(r.get::<_, String>(2)?, "héllo\0x");
        assert_eq!(r.get::<_, Vec<u8>>(3)?, vec![0u8, 1, 2, 255]);
        assert_eq!(r.get::<_, Option<String>>(4)?, None);
        assert_eq!(r.get_ref(1)?, ValueRef::Real(1.5));
        assert_eq!(r.get::<_, Value>(3)?, Value::Blob(vec![0, 1, 2, 255]));
        assert_eq!(r.get::<_, String>(5)?, "text");
        // the wrong type, an integer out of range, a bad index
        assert_eq!(r.get::<_, i64>(2), Err(Error::InvalidColumnType(2, "t".to_owned(), Type::Text)));
        assert_eq!(r.get::<_, i32>(0), Err(Error::IntegralValueOutOfRange(0, i64::MIN)));
        assert_eq!(r.get::<_, i64>(9), Err(Error::InvalidColumnIndex(9)));
        Ok(())
    })
}

#[test]
fn named_and_iterated_parameters() -> Result<()> {
    let db = conn();
    db.execute_batch("CREATE TABLE p(a, b)")?;
    db.execute("INSERT INTO p VALUES (:a, :b)", named_params! { ":a": 1, ":b": "x" })?;
    db.execute("INSERT INTO p VALUES (?, ?)", params_from_iter([2, 3]))?;
    let mut stmt = db.prepare("SELECT count(*) FROM p WHERE a IN (?, ?)")?;
    assert_eq!(stmt.parameter_count(), 2);
    assert_eq!(stmt.query_row([1, 2], |r| r.get::<_, i64>(0))?, 2);
    assert_eq!(db.execute("INSERT INTO p VALUES (?, 0)", [1, 2]), Err(Error::InvalidParameterCount(2, 1)));
    assert_eq!(
        db.execute("INSERT INTO p VALUES (:a, 1)", named_params! { ":z": 1 }),
        Err(Error::InvalidParameterName(":z".to_owned()))
    );
    Ok(())
}

#[test]
fn errors() {
    let db = conn();
    match db.execute("SELEC 1", []) {
        Err(Error::SqlInputError { error, msg, offset, .. }) => {
            assert_eq!(error.code, ErrorCode::Unknown);
            assert_eq!(msg, "near \"SELEC\": syntax error");
            assert_eq!(offset, 0);
        }
        other => panic!("{other:?}"),
    }
    db.execute_batch("CREATE TABLE u(a NOT NULL)").unwrap();
    let err = db.execute("INSERT INTO u VALUES (NULL)", []).unwrap_err();
    assert_eq!(err.sqlite_error_code(), Some(ErrorCode::ConstraintViolation));
    assert_eq!(err.to_string(), "NOT NULL constraint failed: u.a");
    assert!(matches!(db.prepare(""), Err(Error::Empty)));
    assert!(matches!(db.prepare("SELECT 1; SELECT 2"), Err(Error::MultipleStatement)));
    assert!(matches!(db.execute("SELECT 1", []), Err(Error::ExecuteReturnedResults)));
}

/// The statements after the first are prepared too, and the error of one
/// comes before `MultipleStatement` (ox-sqlite issue 121).
#[test]
fn an_error_after_the_first_statement() {
    let db = conn();
    let error = |sql: &str| db.prepare(sql).unwrap_err();
    let n = |statement: &str| vec![statement; 3000].join(";");
    for sql in ["SELECT 1; SELECT 2; SELECT 3", "SELECT 1; SELECT 2; -- the end", "SELECT 1; SELECT 2;; ;", &n("SELECT 1")] {
        assert!(matches!(error(sql), Error::MultipleStatement), "{sql}");
    }
    match error("SELECT 1; SELECT 2; bad(") {
        Error::SqlInputError { msg, sql, offset, .. } => {
            assert_eq!((&msg[..], &sql[..], offset), ("near \"bad\": syntax error", " bad(", 1));
        }
        e => panic!("{e:?}"),
    }
    for sql in ["SELECT 1; SELECT 2; SELECT * FROM missing", "SELECT 1; SELECT * FROM missing; bad("] {
        assert!(error(sql).to_string().starts_with("no such table: missing"), "{sql}");
    }
}

#[test]
fn transactions() -> Result<()> {
    let mut db = conn();
    db.execute_batch("CREATE TABLE t(a)")?;
    {
        let tx = db.transaction()?;
        tx.execute("INSERT INTO t VALUES (1)", [])?;
        // dropped: rolled back
    }
    {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO t VALUES (2)", [])?;
        tx.commit()?;
    }
    {
        let mut tx = db.transaction()?;
        tx.set_drop_behavior(DropBehavior::Commit);
        {
            let sp = tx.savepoint()?;
            sp.execute("INSERT INTO t VALUES (3)", [])?;
            // dropped: rolled back to it
        }
        let sp = tx.savepoint()?;
        sp.execute("INSERT INTO t VALUES (4)", [])?;
        sp.commit()?;
    }
    assert!(db.is_autocommit());
    let all: Vec<i64> = db.prepare("SELECT a FROM t ORDER BY a")?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    assert_eq!(all, vec![2, 4]);
    Ok(())
}

/// A blob on overflow pages, read at every offset from a file
/// (SQLite then reads a whole overflow page straight into the caller's
/// buffer when `&pBuf[-4] >= pBufStart`: C's pointer order, which crt's
/// `Ptr` keeps). Before the fix 4 of 4,092 offsets panicked.
#[test]
fn blob_read_at_every_offset() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l2-blobread-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("blob.db3");
    let data: Vec<u8> = (0..6000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    {
        let db = Connection::open(&path)?;
        db.execute_batch("PRAGMA page_size = 1024; CREATE TABLE b(x BLOB)")?;
        db.execute("INSERT INTO b VALUES (?1)", [&data])?;
    }
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let blob = db.blob_open(::ox_rusqlite::MAIN_DB, "b", "x", 1, true)?;
    assert_eq!(blob.len(), data.len());
    let mut buf = vec![0u8; 2100];
    for off in 0..data.len() {
        let n = blob.read_at(&mut buf, off)?;
        assert_eq!(&buf[..n], &data[off..off + n], "offset {off}");
        assert_eq!(n, buf.len().min(data.len() - off));
    }
    drop(blob);
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// Files have the names the system gives them, whatever way they were given
/// (ox-sqlite issue 183), and are the same ones by them.
#[cfg(windows)]
#[test]
fn a_file_has_the_name_windows_gives_it() -> Result<()> {
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("ox-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let dir = dir.to_str().unwrap().strip_prefix(r"\\?\").unwrap().to_owned();
    let list = |c: &Connection| -> Result<Vec<String>> {
        c.prepare("PRAGMA database_list")?.query_map([], |r| r.get(2))?.collect()
    };
    let [a, b] = ["a.db", "b.db"].map(|n| format!(r"{dir}\{n}"));
    let slashes = b.replace('\\', "/");
    for (first, second) in [
        (a.clone(), b.clone()),
        (a.replace('\\', "/"), slashes.clone()),
        (format!(r"{dir}\sub\..\a.db"), format!("file:/{slashes}?cache=private")),
        (format!(r"\\?\{a}"), format!(r"{dir}\sub\..\b.db")),
    ] {
        let db = Connection::open(&first)?;
        db.execute("ATTACH ?1 AS b", [&second])?;
        assert_eq!((db.path(), list(&db)?), (Some(&*a), vec![a.clone(), b.clone()]), "{first} {second}");
        // a commit in both, by journals or by logs, that another one sees
        let mode = if first == a { "DELETE" } else { "WAL" };
        db.execute_batch(&format!("PRAGMA main.journal_mode={mode}; PRAGMA b.journal_mode={mode}"))?;
        db.execute_batch(
            "BEGIN; CREATE TABLE IF NOT EXISTS main.t(a); CREATE TABLE IF NOT EXISTS b.u(a);
             INSERT INTO t VALUES (1); INSERT INTO u VALUES (1); COMMIT",
        )?;
        let other = Connection::open(&b)?;
        let count = |c: &Connection| c.query_row("SELECT count(*) FROM u", [], |r| r.get::<_, i64>(0));
        assert_eq!(count(&other)?, count(&db)?);
        assert_eq!(std::path::Path::new(&format!("{a}-wal")).exists(), mode == "WAL");
    }
    // by a relative name
    let here = std::env::current_dir().unwrap();
    let name = format!("ox-names-{}.db", std::process::id());
    let db = Connection::open(&name)?;
    let whole = here.join(&name).to_str().unwrap().to_owned();
    assert_eq!((db.path(), list(&db)?), (Some(&*whole), vec![whole.clone()]));
    db.execute_batch("CREATE TABLE t(a)")?;
    drop(db);
    std::fs::remove_file(&whole).unwrap();
    // all that it made is gone, or under these names
    let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["a.db", "b.db", "sub"]);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

/// On Windows nobody removes or renames a database that is open, as with
/// SQLite's own code for it (ox-sqlite issue 184). What SQLite itself removes
/// while it is open goes all the same: journals, logs, temporary files.
#[cfg(windows)]
#[test]
fn windows_keeps_a_database_that_is_open() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let [a, b, away] = ["a.db", "b.db", "away.db"].map(|n| dir.join(n));
    for mode in ["DELETE", "TRUNCATE", "PERSIST", "WAL"] {
        let db = Connection::open(&a)?;
        db.execute("ATTACH ?1 AS b", [b.to_str().unwrap()])?;
        db.execute_batch(&format!("PRAGMA main.journal_mode={mode}; PRAGMA b.journal_mode={mode}; PRAGMA temp_store=FILE; PRAGMA cache_size=5"))?;
        let other = Connection::open(&a)?;
        // both files in one commit, a table larger than the cache, a sort, a rollback
        db.execute_batch(
            "BEGIN; CREATE TABLE main.t(a); CREATE TABLE b.t(a);
             WITH n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<300) INSERT INTO main.t SELECT randomblob(900) FROM n;
             INSERT INTO b.t SELECT a FROM main.t; COMMIT;
             CREATE TEMP TABLE s AS SELECT a FROM main.t ORDER BY a; DROP TABLE s;
             BEGIN; DELETE FROM main.t; DELETE FROM b.t; ROLLBACK; VACUUM",
        )?;
        for file in [&a, &b] {
            // (ERROR_SHARING_VIOLATION)
            assert_eq!(std::fs::remove_file(file).unwrap_err().raw_os_error(), Some(32), "{mode}");
            assert_eq!(std::fs::rename(file, &away).unwrap_err().raw_os_error(), Some(32), "{mode}");
        }
        db.execute_batch("INSERT INTO main.t VALUES (1); INSERT INTO b.t VALUES (1)")?;
        assert_eq!(other.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 301);
        if mode == "PERSIST" {
            db.execute_batch("PRAGMA main.journal_mode=DELETE; PRAGMA b.journal_mode=DELETE")?;
        }
        drop((db, other));
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        // (a journal of the mode TRUNCATE stays, empty)
        left.retain(|n| !(mode == "TRUNCATE" && n.ends_with("-journal")));
        assert_eq!(left, ["a.db", "b.db"], "{mode}");
        std::fs::rename(&a, &away).unwrap();
        for e in std::fs::read_dir(&dir).unwrap() {
            std::fs::remove_file(e.unwrap().path()).unwrap();
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

#[test]
fn files_and_flags() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-level2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.db3");
    {
        let db = Connection::open(&path)?;
        db.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES (42)")?;
        #[cfg(windows)]
        {
            let got = db.path().unwrap();
            let got_host = got.strip_prefix('/').unwrap_or(got).replace('/', "\\");
            assert_eq!(std::fs::canonicalize(&got_host).unwrap(), std::fs::canonicalize(&path).unwrap());
        }
        #[cfg(not(windows))]
        assert_eq!(db.path(), Some(std::fs::canonicalize(&path).unwrap().to_str().unwrap()));
        assert!(!db.is_readonly(::ox_rusqlite::MAIN_DB)?);
    }
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(db.query_row("SELECT a FROM t", [], |r| r.get::<_, i64>(0))?, 42);
    assert!(db.is_readonly("main")?);
    let err = db.execute("INSERT INTO t VALUES (1)", []).unwrap_err();
    assert_eq!(err.sqlite_error_code(), Some(ErrorCode::ReadOnly));
    drop(db);
    let missing = Connection::open_with_flags(dir.join("none.db3"), OpenFlags::SQLITE_OPEN_READ_ONLY);
    assert_eq!(missing.unwrap_err().sqlite_error_code(), Some(ErrorCode::CannotOpen));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(Connection::open_in_memory()?.path(), Some(""));
    Ok(())
}

#[test]
fn statements() -> Result<()> {
    let db = conn();
    db.execute_batch("CREATE TABLE s(id INTEGER PRIMARY KEY, name TEXT)")?;
    let mut ins = db.prepare("INSERT INTO s(name) VALUES (?1)")?;
    assert_eq!(ins.insert(["a"])?, 1);
    assert_eq!(ins.insert(["b"])?, 2);
    assert!(!ins.readonly());
    ins.finalize()?;
    let mut q = db.prepare("SELECT name FROM s WHERE id = :id")?;
    assert_eq!(q.parameter_index(":id")?, Some(1));
    assert_eq!(q.parameter_name(1), Some(":id"));
    q.raw_bind_parameter(":id", 2)?;
    assert_eq!(q.expanded_sql().as_deref(), Some("SELECT name FROM s WHERE id = 2"));
    assert!(q.exists([2])?);
    assert!(!q.exists([7])?);
    assert_eq!(q.columns().next().unwrap().decl_type(), Some("TEXT"));
    assert_eq!(db.query_one("SELECT name FROM s WHERE id = 1", [], |r| r.get::<_, String>(0))?, "a");
    assert_eq!(db.query_one("SELECT name FROM s", [], |r| r.get::<_, String>(0)), Err(Error::QueryReturnedMoreThanOneRow));
    assert_eq!(db.db_name(0)?, "main");
    assert_eq!(::ox_rusqlite::version(), ::ox_sqlite::SQLITE_VERSION.to_str().unwrap());
    assert_eq!(::ox_rusqlite::version_number(), ::ox_sqlite::SQLITE_VERSION_NUMBER);
    Ok(())
}

#[test]
fn level1_is_reachable() {
    let db = conn();
    let (mut lib, handle) = db.capi();
    assert_eq!(lib.sqlite3_db_name(handle, 0), Some(c"main"));
}

// ---- callbacks

#[test]
fn scalar_aggregate_and_window_functions() -> Result<()> {
    use ::ox_rusqlite::functions::{Aggregate, Context, FunctionFlags, WindowAggregate};
    let db = conn();
    db.create_scalar_function("twice", 1, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
        Ok(ctx.get::<i64>(0)? * 2)
    })?;
    assert_eq!(db.query_row("SELECT twice(21)", [], |r| r.get::<_, i64>(0))?, 42);
    // an error, and a panic, are the statement's error
    db.create_scalar_function("fails", 0, FunctionFlags::default(), |_| -> Result<i64> {
        Err(Error::UserFunctionError("no".into()))
    })?;
    assert_eq!(db.query_row("SELECT fails()", [], |r| r.get::<_, i64>(0)).unwrap_err().to_string(), "no");
    db.create_scalar_function("panics", 0, FunctionFlags::default(), |_| -> Result<i64> { panic!("boom") })?;
    assert!(db.query_row("SELECT panics()", [], |r| r.get::<_, i64>(0)).is_err());
    struct Sum;
    impl Aggregate<i64, i64> for Sum {
        fn init(&self, _: &mut Context<'_>) -> Result<i64> {
            Ok(0)
        }
        fn step(&self, ctx: &mut Context<'_>, acc: &mut i64) -> Result<()> {
            *acc += ctx.get::<i64>(0)?;
            Ok(())
        }
        fn finalize(&self, _: &mut Context<'_>, acc: Option<i64>) -> Result<i64> {
            Ok(acc.unwrap_or(-1))
        }
    }
    impl WindowAggregate<i64, i64> for Sum {
        fn value(&self, acc: Option<&mut i64>) -> Result<i64> {
            Ok(acc.copied().unwrap_or(0))
        }
        fn inverse(&self, ctx: &mut Context<'_>, acc: &mut i64) -> Result<()> {
            *acc -= ctx.get::<i64>(0)?;
            Ok(())
        }
    }
    db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1), (2), (3)")?;
    db.create_aggregate_function("mysum", 1, FunctionFlags::default(), Sum)?;
    assert_eq!(db.query_row("SELECT mysum(x), mysum(x * 10) FROM t", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?, (6, 60));
    assert_eq!(db.query_row("SELECT mysum(x) FROM t WHERE 0", [], |r| r.get::<_, i64>(0))?, -1);
    db.create_window_function("winsum", 1, FunctionFlags::default(), Sum)?;
    let sums: Vec<i64> = db
        .prepare("SELECT winsum(x) OVER (ORDER BY x ROWS BETWEEN 1 PRECEDING AND CURRENT ROW) FROM t")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_>>()?;
    assert_eq!(sums, vec![1, 3, 5]);
    db.remove_function("twice", 1)?;
    assert!(db.prepare("SELECT twice(1)").is_err());
    Ok(())
}

/// `finalize` is not called for a partition whose frames are all empty, as in
/// rusqlite, and is for one with rows and for an aggregate over none
/// (ox-sqlite issue 259).
#[test]
fn a_window_without_rows_is_not_finalized() -> Result<()> {
    use ::ox_rusqlite::functions::{Aggregate, Context, FunctionFlags, WindowAggregate};
    use std::sync::{Arc, Mutex};
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);
    impl Log {
        fn say(&self, s: String) {
            self.0.lock().unwrap().push(s);
        }
    }
    impl Aggregate<i64, Option<i64>> for Log {
        fn init(&self, _: &mut Context<'_>) -> Result<i64> {
            Ok(0)
        }
        fn step(&self, ctx: &mut Context<'_>, acc: &mut i64) -> Result<()> {
            *acc += ctx.get::<i64>(0)?;
            self.say(format!("step {acc}"));
            Ok(())
        }
        fn finalize(&self, _: &mut Context<'_>, acc: Option<i64>) -> Result<Option<i64>> {
            self.say(format!("end {acc:?}"));
            Ok(acc)
        }
    }
    impl WindowAggregate<i64, Option<i64>> for Log {
        fn value(&self, acc: Option<&mut i64>) -> Result<Option<i64>> {
            self.say(format!("value {acc:?}"));
            Ok(acc.copied())
        }
        fn inverse(&self, ctx: &mut Context<'_>, acc: &mut i64) -> Result<()> {
            *acc -= ctx.get::<i64>(0)?;
            self.say(format!("back {acc}"));
            Ok(())
        }
    }
    let db = conn();
    let log = Log::default();
    db.create_window_function("w", 1, FunctionFlags::default(), log.clone())?;
    db.execute_batch("CREATE TABLE t(p, i, x); INSERT INTO t VALUES (1, 1, 10), (2, 1, 20), (2, 2, 30)")?;
    for (sql, gives, calls) in [
        ("SELECT w(x) OVER (ORDER BY i ROWS BETWEEN 3 FOLLOWING AND 4 FOLLOWING) FROM t WHERE p = 2",
         vec![None, None], "value None, value None"),
        ("SELECT w(x) FILTER (WHERE x > 100) OVER (ORDER BY i) FROM t WHERE p = 2",
         vec![None, None], "value None, value None"),
        ("SELECT w(x) OVER (PARTITION BY p ORDER BY i ROWS BETWEEN 2 PRECEDING AND 1 PRECEDING) FROM t ORDER BY p, i",
         vec![None, None, Some(20)], "value None, value None, step 20, value Some(20), end Some(20)"),
        ("SELECT w(x) OVER (ORDER BY i ROWS BETWEEN CURRENT ROW AND CURRENT ROW) FROM t WHERE p = 2",
         vec![Some(20), Some(30)], "step 20, value Some(20), back 0, step 30, value Some(30), end Some(30)"),
        ("SELECT w(x) FROM t WHERE 0", vec![None], "end None"),
        ("SELECT w(x) FROM t GROUP BY p ORDER BY p", vec![Some(10), Some(50)], "step 10, end Some(10), step 20, step 50, end Some(50)"),
    ] {
        log.0.lock().unwrap().clear();
        let got: Vec<Option<i64>> = db.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
        assert_eq!((got, log.0.lock().unwrap().join(", ")), (gives, calls.to_owned()), "{sql}");
    }
    Ok(())
}

#[test]
fn collations_and_hooks() -> Result<()> {
    use ::ox_rusqlite::hooks::{Action, AuthAction, Authorization};
    use std::sync::{Arc, Mutex};
    let mut db = conn();
    db.create_collation("rev", |a: &str, b: &str| b.cmp(a))?;
    db.execute_batch("CREATE TABLE t(s); INSERT INTO t VALUES ('a'), ('c'), ('b')")?;
    let v: Vec<String> = db.prepare("SELECT s FROM t ORDER BY s COLLATE rev")?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    assert_eq!(v, vec!["c", "b", "a"]);
    db.collation_needed(|c, name| c.create_collation(name, |a: &str, b: &str| a.len().cmp(&b.len())))?;
    assert_eq!(db.query_row("SELECT 'aa' < 'b' COLLATE bylength", [], |r| r.get::<_, bool>(0))?, false);
    let log = Arc::new(Mutex::new(Vec::new()));
    let l = log.clone();
    db.update_hook(Some(move |a: Action, _db: &str, tbl: &str, id: i64| l.lock().unwrap().push(format!("{a:?} {tbl} {id}"))))?;
    db.execute("INSERT INTO t VALUES ('d')", [])?;
    assert_eq!(*log.lock().unwrap(), vec!["SQLITE_INSERT t 4"]);
    db.authorizer(Some(|ctx: ::ox_rusqlite::hooks::AuthContext<'_>| match ctx.action {
        AuthAction::Delete { .. } => Authorization::Deny,
        _ => Authorization::Allow,
    }))?;
    assert_eq!(db.execute("DELETE FROM t", []).unwrap_err().sqlite_error_code(), Some(ErrorCode::AuthorizationForStatementDenied));
    db.authorizer(None::<fn(::ox_rusqlite::hooks::AuthContext<'_>) -> Authorization>)?;
    db.commit_hook(Some(|| true))?;
    assert!(db.execute("DELETE FROM t", []).is_err());
    db.commit_hook(None::<fn() -> bool>)?;
    assert_eq!(db.execute("DELETE FROM t", [])?, 4);
    Ok(())
}

#[test]
fn options_and_limits() -> Result<()> {
    use ::ox_rusqlite::config::DbConfig;
    use ::ox_rusqlite::limits::Limit;
    let db = conn();
    let fk = db.db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY)?;
    assert_eq!(db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, !fk)?, !fk);
    assert_eq!(db.db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY)?, !fk);
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 100)?;
    assert_eq!(db.limit(Limit::SQLITE_LIMIT_LENGTH)?, 100);
    assert_eq!(db.query_row("SELECT length(?1)", [&"x".repeat(200)], |r| r.get::<_, i64>(0)).unwrap_err().sqlite_error_code(), Some(ErrorCode::TooBig));
    assert!(db.set_limit(Limit::SQLITE_LIMIT_LENGTH, -1).is_err());
    let two = "WITH a AS (SELECT 1), b AS (SELECT 2) SELECT * FROM a, b";
    assert!(db.prepare(two).is_ok());
    db.set_limit(Limit::SQLITE_LIMIT_CTES, 1)?;
    assert_eq!(db.limit(Limit::SQLITE_LIMIT_CTES)?, 1);
    assert!(db.prepare(two).unwrap_err().to_string().starts_with("too many CTEs"));
    Ok(())
}

// ---- the core, completed

#[test]
fn iterators_cache_pragmas_batches() -> Result<()> {
    use ::ox_rusqlite::fallible_iterator::FallibleIterator;
    use ::ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
    use ::ox_rusqlite::{Batch, TransactionState};
    let db = conn();
    db.execute_batch("CREATE TABLE t(x INTEGER PRIMARY KEY, y TEXT NOT NULL); INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c')")?;
    // rows as rusqlite's iterators
    let mut stmt = db.prepare("SELECT x FROM t ORDER BY x")?;
    let xs: Vec<i64> = stmt.query([])?.map(|r| r.get(0)).collect()?;
    assert_eq!(xs, vec![1, 2, 3]);
    assert_eq!(stmt.query([])?.count()?, 3);
    // the statement cache: the same statement again
    for i in 1..=3 {
        let mut s = db.prepare_cached("SELECT y FROM t WHERE x = ?")?;
        assert_eq!(s.query_row([i], |r| r.get::<_, String>(0))?, ["a", "b", "c"][i as usize - 1]);
    }
    db.set_prepared_statement_cache_capacity(0);
    db.flush_prepared_statement_cache();
    // pragmas (one the library does not know: nothing, or an error with
    // `extra_check`, as rusqlite)
    assert_eq!(db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?, 0);
    db.pragma_update(None, "user_version", 7)?;
    assert_eq!(db.pragma_query_one::<i64>(None, "user_version")?, 7);
    assert_eq!(db.pragma_update(None, "no_such_pragma", 1).is_err(), cfg!(feature = "extra_check"));
    let mut cols = Vec::new();
    db.pragma(None, "table_info", "t", |r| {
        cols.push(r.get::<_, String>(1)?);
        Ok(())
    })?;
    assert_eq!(cols, vec!["x", "y"]);
    // a batch's statements, one at a time
    let mut batch = Batch::new(&db, "SELECT 1; ; SELECT 2; -- end");
    let mut n = 0;
    while let Some(mut s) = batch.next()? {
        n += s.query_row([], |r| r.get::<_, i64>(0))?;
    }
    assert_eq!(n, 3);
    // transactions' state, metadata
    assert_eq!(db.transaction_state(None::<&str>)?, TransactionState::None);
    db.execute_batch("BEGIN; INSERT INTO t VALUES (4, 'd')")?;
    assert_eq!(db.transaction_state(Some("main"))?, TransactionState::Write);
    db.execute_batch("COMMIT")?;
    assert!(db.table_exists(None, "t")?);
    assert!(!db.column_exists(None, "t", "z")?);
    let (ty, _, not_null, pk, _) = db.column_metadata(None, "t", "y")?;
    assert_eq!((ty.as_deref(), not_null, pk), (Some(c"TEXT"), true, false));
    let s = db.prepare("SELECT y AS why FROM t")?;
    let md: Vec<_> = s.columns_with_metadata().map(|c| (c.name().to_owned(), c.origin_name().map(str::to_owned))).collect();
    assert_eq!(md, vec![("why".to_owned(), Some("y".to_owned()))]);
    db.release_memory()?;
    Ok(())
}

// ---- objects

#[test]
fn blobs_backups_serialized_sessions() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use ::ox_rusqlite::backup::{Backup, StepResult};
    use ::ox_rusqlite::blob::ZeroBlob;
    use ::ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
    use ::ox_rusqlite::session::{ConflictAction, ConflictType, Session};
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut db = conn();
    db.execute_batch("CREATE TABLE b(x BLOB)")?;
    db.execute("INSERT INTO b VALUES (?1)", [ZeroBlob(8)])?;
    // a blob, incrementally
    {
        let mut blob = db.blob_open(::ox_rusqlite::MAIN_DB, "b", "x", 1, false)?;
        assert_eq!(blob.len(), 8);
        blob.write_all(b"abcd")?;
        assert_eq!(blob.write(b"efghijk")?, 4);
        blob.seek(SeekFrom::Start(2))?;
        let mut buf = [0u8; 3];
        blob.read_exact(&mut buf)?;
        assert_eq!(&buf, b"cde");
        let mut all = [0u8; 8];
        blob.read_at_exact(&mut all, 0)?;
        assert_eq!(&all, b"abcdefgh");
    }
    // serialized and copied into another connection (another instance)
    let data = db.serialize(::ox_rusqlite::MAIN_DB)?;
    let mut other = conn();
    other.deserialize_read_exact(::ox_rusqlite::MAIN_DB, &data[..], data.len(), false)?;
    assert_eq!(other.query_row("SELECT x FROM b", [], |r| r.get::<_, Vec<u8>>(0))?, b"abcdefgh");
    // a backup between the two
    db.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, a); INSERT INTO t VALUES (1, 1), (2, 2)")?;
    {
        let backup = Backup::new(&db, &mut other)?;
        assert_eq!(backup.step(-1)?, StepResult::Done);
        assert_eq!(backup.progress().remaining, 0);
    }
    assert_eq!(other.query_row("SELECT sum(a) FROM t", [], |r| r.get::<_, i64>(0))?, 3);
    // a session's changeset, iterated and applied
    let mut session = Session::new(&db)?;
    session.attach(Some("t"))?;
    db.execute("INSERT INTO t VALUES (3, 3)", [])?;
    db.execute("UPDATE t SET a = 20 WHERE id = 2", [])?;
    let cs = session.changeset()?;
    drop(session);
    let mut it = cs.iter()?;
    let mut ops = Vec::new();
    while let Some(item) = it.next()? {
        ops.push(format!("{:?}", item.op()?.code()));
    }
    assert_eq!(ops.len(), 2);
    other.execute("UPDATE t SET a = 2000 WHERE id = 2", [])?;
    other.apply(&cs, None::<fn(&str) -> bool>, |kind, item| {
        assert_eq!(kind, ConflictType::SQLITE_CHANGESET_DATA);
        assert_eq!(item.conflict(1).unwrap().as_i64().unwrap(), 2000);
        ConflictAction::SQLITE_CHANGESET_REPLACE
    })?;
    assert_eq!(other.query_row("SELECT group_concat(a) FROM (SELECT a FROM t ORDER BY id)", [], |r| r.get::<_, String>(0))?, "1,20,3");
    assert_eq!(cs.invert()?.iter()?.count()?, 2);
    Ok(())
}

// ---- conversions: std's here; other crates' behind features,
// measured by rusqlite's own tests

#[test]
fn non_zero_and_wide_tuples() -> Result<()> {
    use std::num::NonZeroU32;
    let db = conn();
    let n = NonZeroU32::new(7).unwrap();
    assert_eq!(db.query_row("SELECT ?1", [n], |r| r.get::<_, NonZeroU32>(0))?, n);
    assert!(db.query_row("SELECT 0", [], |r| r.get::<_, NonZeroU32>(0)).is_err());
    let t: (i32, i32, i32, i32, i32, i32, i32, i32, i32, i32) =
        db.query_row("SELECT 1, 2, 3, 4, 5, 6, 7, 8, 9, 10", [], |r| r.try_into())?;
    assert_eq!(t.9, 10);
    Ok(())
}

// ---- virtual tables: rusqlite's traits, safe

#[test]
fn a_virtual_table_with_the_traits() -> Result<()> {
    use ::ox_rusqlite::vtab::{Context, CreateVTab, Filters, IndexConstraintOp, IndexInfo, Module, VTab, VTabConnection, VTabCursor, VTabKind};
    use std::borrow::Cow;
    use std::ffi::CStr;
    /// `upto(N)`: 1 to N; `value = ?` used by the plan.
    struct Upto(i64);
    struct Cur { n: i64, i: i64, only: Option<i64> }
    impl VTab for Upto {
        type Aux = ();
        type Cursor<'a> = Cur;
        fn connect(_db: &mut VTabConnection<'_>, _aux: Option<&()>, _m: &str, _d: &str, _t: &str, args: &[&str]) -> Result<(Cow<'static, CStr>, Self)> {
            let n = args.first().copied().unwrap_or("3").trim().parse().unwrap_or(3);
            Ok((Cow::Borrowed(c"CREATE TABLE x(value INTEGER)"), Upto(n)))
        }
        fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
            let eq = info.constraints().position(|c| c.is_usable() && c.column() == 0 && c.operator() == IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_EQ);
            if let Some(i) = eq {
                let mut u = info.constraint_usage(i);
                u.set_argv_index(1);
                u.set_omit(true);
                info.set_idx_num(1);
                info.set_estimated_cost(1.0);
            } else {
                info.set_estimated_cost(self.0 as f64);
            }
            Ok(true)
        }
        fn open(&self) -> Result<Cur> {
            Ok(Cur { n: self.0, i: 0, only: None })
        }
    }
    impl CreateVTab for Upto {
        const KIND: VTabKind = VTabKind::Default;
    }
    impl VTabCursor for Cur {
        fn filter(&mut self, idx_num: i32, _s: Option<&CStr>, args: &Filters<'_>) -> Result<()> {
            self.only = if idx_num == 1 { Some(args.get::<i64>(0)?) } else { None };
            self.i = self.only.unwrap_or(1);
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            self.i = if self.only.is_some() { self.n + 1 } else { self.i + 1 };
            Ok(())
        }
        fn eof(&self) -> bool {
            self.i > self.n || self.only.is_some_and(|v| v < 1)
        }
        fn column(&self, ctx: &mut Context<'_>, _i: i32) -> Result<()> {
            ctx.set_result(self.i)
        }
        fn rowid(&self) -> Result<i64> {
            Ok(self.i)
        }
    }
    let db = conn();
    const MODULE: Module<Upto> = Module::read_only_module();
    db.create_module("upto", &MODULE, None)?;
    db.execute_batch("CREATE VIRTUAL TABLE u USING upto(5)")?;
    assert_eq!(db.query_row("SELECT sum(value), count(*) FROM u", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?, (15, 5));
    assert_eq!(db.query_row("SELECT value FROM u WHERE value = 4", [], |r| r.get::<_, i64>(0))?, 4);
    Ok(())
}

// ---- rusqlite's whole vtab: writable tables, transactions, the
// plan's questions, IN constraints taken whole, subtypes

#[test]
fn a_writable_virtual_table_with_transactions() -> Result<()> {
    use ::ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
    use ::ox_rusqlite::functions::{Context as FnContext, FunctionFlags, SqlFnArg, SubType};
    use ::ox_rusqlite::vtab::{
        ConflictMode, Context, CreateVTab, DistinctMode, Filters, IndexConstraintOp, IndexInfo, Inserts, Module, TransactionVTab, UpdateVTab,
        Updates, VTab, VTabConnection, VTabCursor, VTabKind,
    };
    use std::borrow::Cow;
    use std::ffi::{CStr, c_int};
    use std::sync::{Arc, Mutex};

    // what the table saw, in order
    static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
    fn log(s: String) {
        LOG.lock().unwrap().push(s);
    }
    fn taken() -> Vec<String> {
        std::mem::take(&mut *LOG.lock().unwrap())
    }
    type Rows = Arc<Mutex<Vec<(i64, i64, Option<String>)>>>; // rowid, value, note

    /// `kv`: rows of (value, note), writable, told of transactions.
    struct Kv(Rows);
    struct Cur {
        rows: Rows,
        at: Vec<(i64, i64, Option<String>)>,
        i: usize,
    }
    impl VTab for Kv {
        type Aux = ();
        type Cursor<'a> = Cur;
        fn connect(_: &mut VTabConnection<'_>, _: Option<&()>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Self)> {
            Ok((Cow::Borrowed(c"CREATE TABLE x(value INTEGER, note TEXT)"), Kv(Arc::default())))
        }
        fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
            let mut eq = None;
            for (i, (c, mut u)) in info.constraints_and_usages().enumerate() {
                if c.is_usable() && c.column() == 0 && c.operator() == IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_EQ && eq.is_none() {
                    u.set_argv_index(1);
                    u.set_omit(true);
                    eq = Some(i);
                }
            }
            log(format!("distinct {:?}", info.distinct()));
            assert!(info.collation(99).is_err() && info.is_in_constraint(99).is_err() && info.rhs_value(99).is_err());
            if let Some(i) = eq {
                assert_eq!(info.collation(i)?, "BINARY");
                let whole = info.is_in_constraint(i)?;
                if whole {
                    assert!(info.set_in_constraint(i, true)?);
                }
                if let Some(v) = info.rhs_value(i)? {
                    log(format!("rhs {:?}", v));
                }
                info.set_idx_num(if whole { 2 } else { 1 });
                info.set_idx_str(if whole { "in" } else { "eq" })?;
                info.set_estimated_cost(1.0);
            } else {
                info.set_estimated_cost(100.0);
            }
            Ok(true)
        }
        fn open(&self) -> Result<Cur> {
            Ok(Cur { rows: self.0.clone(), at: Vec::new(), i: 0 })
        }
    }
    impl CreateVTab for Kv {
        const KIND: VTabKind = VTabKind::Default;
    }
    impl UpdateVTab for Kv {
        fn delete(&mut self, arg: ValueRef<'_>) -> Result<()> {
            let id = arg.as_i64()?;
            log(format!("delete {id}"));
            self.0.lock().unwrap().retain(|r| r.0 != id);
            Ok(())
        }
        fn insert(&mut self, args: &Inserts<'_>) -> Result<i64> {
            let mut rows = self.0.lock().unwrap();
            let id = args.get::<Option<i64>>(1)?.unwrap_or(rows.iter().map(|r| r.0).max().unwrap_or(0) + 1);
            log(format!("insert {id} {:?} subtype {}", args.on_conflict(), args.get_subtype(2)));
            rows.push((id, args.get(2)?, args.get(3)?));
            Ok(id)
        }
        fn update(&mut self, args: &Updates<'_>) -> Result<()> {
            let (old, new): (i64, i64) = (args.get(0)?, args.get(1)?);
            log(format!("update {old} {new} {:?} unchanged {} {}", args.on_conflict(), args.no_change(2), args.no_change(3)));
            let mut rows = self.0.lock().unwrap();
            let r = rows.iter_mut().find(|r| r.0 == old).expect("the row");
            r.0 = new;
            if !args.no_change(2) {
                r.1 = args.get(2)?;
            }
            if !args.no_change(3) {
                r.2 = args.get(3)?;
            }
            Ok(())
        }
    }
    impl TransactionVTab for Kv {
        fn begin(&mut self) -> Result<()> {
            log("begin".into());
            Ok(())
        }
        fn sync(&mut self) -> Result<()> {
            log("sync".into());
            Ok(())
        }
        fn commit(&mut self) -> Result<()> {
            log("commit".into());
            Ok(())
        }
        fn rollback(&mut self) -> Result<()> {
            log("rollback".into());
            Ok(())
        }
    }
    impl VTabCursor for Cur {
        fn filter(&mut self, idx_num: c_int, idx_str: Option<&CStr>, args: &Filters<'_>) -> Result<()> {
            let rows = self.rows.lock().unwrap().clone();
            let want: Option<Vec<i64>> = match idx_num {
                1 => {
                    log(format!("filter {idx_str:?} subtype {}", args.get_subtype(0)));
                    Some(vec![args.get(0)?])
                }
                2 => {
                    let mut want = Vec::new();
                    let mut values = args.in_values(0)?;
                    while let Some(v) = values.next()? {
                        want.push(v.get::<i64>(0)?);
                    }
                    log(format!("filter {idx_str:?} {want:?}"));
                    Some(want)
                }
                _ => None,
            };
            self.at = rows.into_iter().filter(|r| want.as_ref().is_none_or(|w| w.contains(&r.1))).collect();
            self.i = 0;
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            self.i += 1;
            Ok(())
        }
        fn eof(&self) -> bool {
            self.i >= self.at.len()
        }
        fn column(&self, ctx: &mut Context<'_>, i: c_int) -> Result<()> {
            if ctx.no_change() {
                return Ok(());
            }
            let r = &self.at[self.i];
            if i == 0 { ctx.set_result(r.1) } else { ctx.set_result(&r.2) }
        }
        fn rowid(&self) -> Result<i64> {
            Ok(self.at[self.i].0)
        }
    }

    let db = conn();
    db.create_scalar_function("set_subtype", 2, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_RESULT_SUBTYPE, |ctx: &mut FnContext<'_>| -> Result<(SqlFnArg, SubType)> {
        Ok((ctx.get_arg(0), Some(ctx.get::<u32>(1)?)))
    })?;
    const MODULE: Module<Kv> = Module::update_module_with_tx();
    const NO_SYNC: Module<Kv> = Module::update_module_with_tx().without_sync();
    const _NO_ROWID: Module<Kv> = Module::update_module().without_rowid();
    db.create_module("kv", &MODULE, None)?;
    db.create_module("kv_nosync", &NO_SYNC, None)?;
    db.execute_batch("CREATE VIRTUAL TABLE t USING kv; CREATE VIRTUAL TABLE u USING kv_nosync")?;
    taken();

    // writes, in a transaction: begin, the changes, sync, commit
    db.execute_batch("BEGIN; INSERT INTO t VALUES (1, 'one'), (2, 'two'), (3, 'three'); INSERT OR REPLACE INTO t(rowid, value) VALUES (10, 4); COMMIT")?;
    assert_eq!(taken(), ["begin", "insert 1 Abort subtype 0", "insert 2 Abort subtype 0", "insert 3 Abort subtype 0", "insert 10 Replace subtype 0", "sync", "commit"]);
    db.execute("INSERT INTO t(value) VALUES (set_subtype(5, 77))", [])?;
    assert!(taken().contains(&"insert 11 Abort subtype 77".to_owned()));
    db.execute("UPDATE t SET note = 'deux' WHERE value = 2", [])?;
    let l = taken();
    assert!(l.contains(&"update 2 2 Abort unchanged true false".to_owned()), "{l:?}");
    assert!(l.contains(&"rhs Integer(2)".to_owned()), "{l:?}");
    assert_eq!(db.query_row("SELECT note FROM t WHERE value = 2", [], |r| r.get::<_, String>(0))?, "deux");
    db.execute("DELETE FROM t WHERE value = 1", [])?;
    assert!(taken().contains(&"delete 1".to_owned()));
    db.execute_batch("BEGIN; INSERT INTO t VALUES (9, 'gone'); ROLLBACK")?;
    let l = taken();
    assert!(l.contains(&"rollback".to_owned()) && !l.contains(&"commit".to_owned()), "{l:?}");
    db.execute_batch("BEGIN; INSERT INTO u VALUES (1, 'x'); COMMIT")?;
    let l = taken();
    assert!(l.contains(&"commit".to_owned()) && !l.contains(&"sync".to_owned()), "without_sync: {l:?}");

    // reads: by value (its plan's text, the argument's subtype), IN taken whole
    let v: Vec<i64> = db.prepare("SELECT value FROM t WHERE value = set_subtype(3, 99)")?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    assert_eq!(v, [3]);
    assert!(taken().contains(&"filter Some(\"eq\") subtype 99".to_owned()));
    let mut v: Vec<i64> = db.prepare("SELECT value FROM t WHERE value IN (2, 4, 7)")?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    v.sort();
    assert_eq!(v, [2, 4]);
    let l = taken();
    assert!(l.iter().any(|s| s.starts_with("filter Some(\"in\") [")), "{l:?}");
    let _: Vec<i64> = db.prepare("SELECT DISTINCT value FROM t")?.query_map([], |r| r.get(0))?.collect::<Result<_>>()?;
    let l = taken();
    assert!(l.contains(&format!("distinct {:?}", DistinctMode::Distinct)), "{l:?}");
    let _ = ConflictMode::Fail;
    Ok(())
}

// ---- the rest of rusqlite's items

#[test]
fn an_eponymous_virtual_table() -> Result<()> {
    use ::ox_rusqlite::vtab::{Context, CreateVTab, Filters, IndexInfo, Module, VTab, VTabConnection, VTabCursor, VTabKind};
    use std::borrow::Cow;
    use std::ffi::{CStr, c_int};
    struct Two;
    struct Cur(i64);
    impl VTab for Two {
        type Aux = ();
        type Cursor<'a> = Cur;
        fn connect(_: &mut VTabConnection<'_>, _: Option<&()>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Self)> {
            Ok((Cow::Borrowed(c"CREATE TABLE x(v)"), Two))
        }
        fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
            Ok(true)
        }
        fn open(&self) -> Result<Cur> {
            Ok(Cur(0))
        }
    }
    // (xCreate is xConnect: usable by its name, and by CREATE VIRTUAL TABLE)
    impl CreateVTab for Two {
        const KIND: VTabKind = VTabKind::Eponymous;
    }
    impl VTabCursor for Cur {
        fn filter(&mut self, _: c_int, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
            self.0 = 1;
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            self.0 += 1;
            Ok(())
        }
        fn eof(&self) -> bool {
            self.0 > 2
        }
        fn column(&self, ctx: &mut Context<'_>, _: c_int) -> Result<()> {
            ctx.set_result(self.0)
        }
        fn rowid(&self) -> Result<i64> {
            Ok(self.0)
        }
    }
    let db = conn();
    const MODULE: Module<Two> = Module::read_only_module();
    db.create_module("two", &MODULE, None)?;
    assert_eq!(db.query_row("SELECT sum(v) FROM two", [], |r| r.get::<_, i64>(0))?, 3);
    db.execute_batch("CREATE VIRTUAL TABLE t USING two; DROP TABLE t")?;
    Ok(())
}

#[test]
fn errors_conversions_serialize_and_checkpoints() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use ::ox_rusqlite::serialize::Data;
    use ::ox_rusqlite::types::FromSqlError;
    use ::ox_rusqlite::wal::CheckpointMode;
    use std::num::{NonZeroU64, NonZeroUsize};
    let mut db = conn();
    // an error the application sets, and its extended code
    db.set_errmsg(19, Some(c"set by hand"))?;
    let e = db.execute_batch("SELECT * FROM nowhere").unwrap_err();
    assert_eq!(e.sqlite_extended_error_code(), Some(1));
    assert_eq!(Error::InvalidQuery.sqlite_extended_error_code(), None);
    // Value from a ValueRef: text must be UTF-8
    assert_eq!(Value::try_from(ValueRef::Text(b"ok"))?, Value::Text("ok".into()));
    assert!(matches!(Value::try_from(ValueRef::Text(&[0xff])), Err(FromSqlError::Utf8Error(_))));
    // the empty tuple from a row, and the row's statement
    db.query_row("SELECT 1", [], |r| {
        let () = <()>::try_from(r)?;
        assert_eq!(AsRef::<::ox_rusqlite::Statement<'_>>::as_ref(r).column_count(), 1);
        Ok(())
    })?;
    // u64, usize and their NonZero: fallible past i64
    let v: NonZeroU64 = db.query_row("SELECT ?1", [NonZeroU64::new(7).unwrap()], |r| r.get(0))?;
    assert_eq!(v.get(), 7);
    assert!(db.query_row::<i64, _, _>("SELECT ?1", [NonZeroU64::new(u64::MAX).unwrap()], |r| r.get(0)).is_err());
    let v: NonZeroUsize = db.query_row("SELECT 3", [], |r| r.get(0))?;
    assert_eq!(v.get(), 3);
    // serialized: `:memory:` by a copy (as C: NOCOPY gives nothing for
    // it), a deserialized database (memdb) from the library's own memory
    db.execute_batch("CREATE TABLE t(x); INSERT INTO t VALUES (1)")?;
    let data = db.serialize("main")?;
    assert!(matches!(data, Data::Owned(_)));
    let bytes = data.to_vec();
    let mut db2 = conn();
    db2.deserialize_bytes("main", Box::leak(bytes.into_boxed_slice()))?;
    let shared = db2.serialize("main")?;
    assert!(matches!(shared, Data::Shared(_)));
    assert_eq!(&shared[..16], b"SQLite format 3\0");
    drop(shared);
    assert_eq!(db2.query_row("SELECT x FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    // a checkpoint that does nothing
    db.wal_checkpoint_v2(None::<&str>, CheckpointMode::NOOP)?;
    Ok(())
}

// ---- errors that read as rusqlite's

#[test]
fn errors_display_as_rusqlites() {
    let db = conn();
    db.execute_batch("CREATE TABLE t(x UNIQUE); INSERT INTO t VALUES (1)").unwrap();
    let e = db.execute("INSERT INTO t VALUES (1)", []).unwrap_err();
    assert_eq!(e.to_string(), "UNIQUE constraint failed: t.x");
    assert_eq!(e.sqlite_error_code(), Some(ErrorCode::ConstraintViolation));
    assert_eq!(Error::SqliteFailure(::ox_rusqlite::ffi::Error::new(19), None).to_string(), "Error code 19: constraint failed");
    assert_eq!(Error::QueryReturnedNoRows.to_string(), "Query returned no rows");
}

#[test]
fn a_codes_text_is_kept_once() {
    use ::ox_rusqlite::ffi::{code_to_str, Error as Code, SQLITE_BUSY, SQLITE_IOERR_READ, SQLITE_OK};
    let busy: &'static str = code_to_str(SQLITE_BUSY);
    assert_eq!((busy, code_to_str(SQLITE_OK), code_to_str(SQLITE_IOERR_READ)), ("database is locked", "not an error", "disk I/O error"));
    for code in [SQLITE_BUSY, SQLITE_IOERR_READ, 12345, -1] {
        assert_eq!(Code::new(code).to_string(), format!("Error code {code}: {}", code_to_str(code)));
    }
    // the same text again, from another thread too
    assert!(std::ptr::eq(busy, code_to_str(SQLITE_BUSY)));
    assert!(std::ptr::eq(busy, std::thread::spawn(|| code_to_str(SQLITE_BUSY)).join().unwrap()));
}

// ---- control: an interrupt from another thread, file control

#[test]
fn interrupted_from_another_thread() -> Result<()> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let mut db = conn();
    let handle = db.get_interrupt_handle();
    // a progress handler of the user's still runs beside the handle's
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    db.progress_handler(100, Some(move || {
        c.fetch_add(1, Ordering::SeqCst);
        false
    }))?;
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        handle.interrupt();
    });
    let r = db.query_row("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n", [], |r| r.get::<_, i64>(0));
    t.join().unwrap();
    assert_eq!(r.unwrap_err().sqlite_error_code(), Some(::ox_rusqlite::ErrorCode::OperationInterrupted));
    assert!(calls.load(Ordering::SeqCst) > 0);
    // the connection works on
    assert_eq!(db.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?, 1);
    Ok(())
}

#[test]
fn file_control_ops() -> Result<()> {
    use ::ox_rusqlite::FileControl;
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l2ctl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = ::ox_rusqlite::Connection::open(dir.join("f.db"))?;
    db.execute_batch("CREATE TABLE t(x)")?;
    let mut v = 0u32;
    db.file_control(::ox_rusqlite::DEFAULT_NAME, FileControl::DataVersion(&mut v))?;
    let mut reserve = -1;
    db.file_control(Some("main"), FileControl::ReserveBytes(&mut reserve))?;
    assert_eq!(reserve, 0);
    let mut moved = -1;
    db.file_control(::ox_rusqlite::DEFAULT_NAME, FileControl::HasMoved(&mut moved))?;
    assert_eq!(moved, 0);
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
    Ok(())
}

#[test]
fn wal_backup_to_memory_and_restore_readonly() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use ::ox_rusqlite::backup::{Backup, Progress};
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l2-walbkp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let wal_path = dir.join("src.db");
    let src = Connection::open(&wal_path)?;
    src.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; CREATE TABLE t(v); INSERT INTO t VALUES ('wal-ok');")?;

    let mut dst = Connection::open_in_memory()?;
    Backup::new(&src, &mut dst)?.run_to_completion(5, std::time::Duration::ZERO, None)?;
    assert_eq!(dst.query_row("SELECT v FROM t", [], |r| r.get::<_, String>(0))?, "wal-ok");
    drop(src);

    // Make the source read-only; Connection::restore opens it READ_ONLY.
    let set_readonly = |ro: bool| -> std::io::Result<()> {
        let mut perms = std::fs::metadata(&wal_path)?.permissions();
        perms.set_readonly(ro);
        std::fs::set_permissions(&wal_path, perms)
    };
    set_readonly(true)?;

    // A file it cannot write is read in WAL mode too, and once it has left it.
    // (Where the system lets this user write the file all the same, an
    // administrator's account or a container's root, nothing makes the
    // opener read-only and this step has nothing to show.)
    let enforced = std::fs::OpenOptions::new().write(true).open(&wal_path).is_err();
    let mut restored = Connection::open_in_memory()?;
    if enforced {
        restored.restore(::ox_rusqlite::MAIN_DB, &wal_path, None::<fn(Progress)>)?;
        assert_eq!(restored.query_row("SELECT v FROM t", [], |r| r.get::<_, String>(0))?, "wal-ok");
    }
    set_readonly(false)?;
    // (the reader left an empty -wal and a -shm, made read-only like
    // the file then was, as C SQLite makes them)
    if enforced {
        assert_eq!(std::fs::metadata(dir.join("src.db-wal"))?.len(), 0);
    }
    if enforced {
        std::fs::remove_file(dir.join("src.db-wal"))?;
        std::fs::remove_file(dir.join("src.db-shm"))?;
    }
    Connection::open(&wal_path)?.execute_batch("PRAGMA journal_mode = DELETE")?;
    set_readonly(true)?;
    restored.restore(::ox_rusqlite::MAIN_DB, &wal_path, None::<fn(Progress)>)?;
    assert_eq!(restored.query_row("SELECT v FROM t", [], |r| r.get::<_, String>(0))?, "wal-ok");
    assert!(restored.restore(::ox_rusqlite::MAIN_DB, dir.join("does_not_exist.db"), None::<fn(Progress)>).is_err());

    set_readonly(false)?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A value of 60 MB on a new connection (ox-sqlite issue 16).
#[cfg(not(windows))]
#[test]
fn a_big_blob_on_a_new_connection() -> Result<()> {
    let db = conn();
    db.execute_batch("CREATE TABLE b(x BLOB)")?;
    db.execute("INSERT INTO b VALUES (?1)", [&vec![7u8; 60_000_000]])?;
    assert_eq!(db.query_row("SELECT length(x) FROM b", [], |r| r.get::<_, i64>(0))?, 60_000_000);
    Ok(())
}

#[test]
fn serialize_savepoint_and_drop_panic_unwind() -> Result<()> {
    let mut db = conn();
    db.execute_batch("CREATE TABLE t(x INT)")?;
    assert!(db.serialize("no_such_schema").is_err());

    // Quoted savepoint name cannot inject SQL, and embedded NUL is rejected.
    let sp = db.savepoint_with_name("sp\"; CREATE TABLE pwn(x); --")?;
    sp.execute("INSERT INTO t VALUES (1)", [])?;
    sp.commit()?;
    assert!(!db.table_exists(None, "pwn")?);
    assert_eq!(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);
    assert!(matches!(db.savepoint_with_name("bad\0sp"), Err(Error::NulError(_))));

    // Unexpected drop still panics, while unwinding drop downgrades cleanly instead of aborting.
    let mut db = db;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut tx = db.transaction().unwrap();
        tx.set_drop_behavior(DropBehavior::Panic);
        tx.execute("INSERT INTO t VALUES (2)", []).unwrap();
    }));
    assert!(r.is_err());
    db.execute_batch("ROLLBACK")?;
    assert_eq!(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);

    let r2 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut tx = db.transaction().unwrap();
        tx.set_drop_behavior(DropBehavior::Panic);
        tx.execute("INSERT INTO t VALUES (3)", []).unwrap();
        panic!("outer unwind");
    }));
    assert!(r2.is_err());
    assert_eq!(db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0))?, 1);

    // A commit that fails under DropBehavior::Panic panics too, as rusqlite's.
    db.execute_batch("PRAGMA foreign_keys = ON; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(pid INTEGER REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED);")?;
    let r3 = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut tx = db.transaction().unwrap();
        tx.set_drop_behavior(DropBehavior::Panic);
        tx.execute("INSERT INTO c VALUES (99)", []).unwrap();
        tx.commit()
    }));
    assert!(r3.is_err());
    assert!(!db.is_autocommit());
    db.execute_batch("ROLLBACK")?;
    Ok(())
}

#[test]
fn batch_prepare_reprepare_bind_and_utf16_value() -> Result<()> {
    use ::ox_rusqlite::functions::FunctionFlags;
    use std::sync::{Arc, Mutex};
    let db = conn();
    let seen = Arc::new(Mutex::new(Vec::<i64>::new()));
    let s2 = seen.clone();
    db.create_scalar_function("rec", 1, FunctionFlags::default(), move |c| {
        let v = c.get::<i64>(0)?;
        s2.lock().unwrap().push(v);
        Ok(v)
    })?;
    db.execute_batch("SELECT rec(10) UNION ALL SELECT rec(20); CREATE TABLE eb(v INT); INSERT INTO eb VALUES (7);")?;
    // (a query is stepped once, as rusqlite does: its later rows are not computed)
    assert_eq!(*seen.lock().unwrap(), vec![10]);
    assert_eq!(db.query_row("SELECT v FROM eb", [], |r| r.get::<_, i64>(0))?, 7);
    assert!(matches!(db.execute_batch("SELECT 1;\0CREATE TABLE x(a)"), Err(Error::NulError(_))));
    assert!(matches!(db.prepare("SELECT 1; ; SELECT 2"), Err(Error::MultipleStatement)));
    assert!(db.prepare("SELECT 1; ; -- trailing\n").is_ok());

    // Post-DDL auto-reprepare refreshes column metadata.
    db.execute_batch("CREATE TABLE alt(a INT); INSERT INTO alt VALUES (1);")?;
    let mut stmt = db.prepare("SELECT * FROM alt")?;
    assert_eq!(stmt.column_count(), 1);
    db.execute_batch("ALTER TABLE alt ADD COLUMN b INT DEFAULT 99")?;
    assert_eq!(stmt.query_row([], |r| r.get::<_, i64>("b"))?, 99);
    assert_eq!(stmt.column_names().collect::<Vec<_>>(), vec!["a", "b"]);
    assert_eq!(stmt.column_name(1)?, "b");
    assert_eq!(stmt.columns().count(), 2);

    // Parameter count validation happens up front.
    let mut ins = db.prepare("INSERT INTO alt VALUES (?1, ?2)")?;
    assert!(matches!(ins.execute(params_from_iter([1, 2, 3])), Err(Error::InvalidParameterCount(3, 2))));

    // UTF-16 database text passes through value_of cleanly as UTF-8.
    let dir = std::env::temp_dir().join(format!("ox-sqlite-l2-u16-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let u16db = Connection::open(dir.join("u16.db"))?;
    u16db.execute_batch("PRAGMA encoding = 'UTF-16le'; CREATE TABLE t(x TEXT);")?;
    u16db.create_scalar_function("echo_txt", 1, FunctionFlags::default(), |c| c.get::<String>(0))?;
    assert_eq!(u16db.query_row("SELECT echo_txt('héllo-世界')", [], |r| r.get::<_, String>(0))?, "héllo-世界");
    drop(u16db);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn progress_interrupt_pragma_and_blob_seek() -> Result<()> {
    use std::io::{Seek, SeekFrom};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let mut db = conn();
    let ops = Arc::new(AtomicUsize::new(0));
    let ops2 = ops.clone();
    db.progress_handler(1, Some(move || {
        ops2.fetch_add(1, Ordering::SeqCst);
        false
    }))?;
    let ih = db.get_interrupt_handle();
    let n: i64 = db.query_row(
        "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 50) SELECT count(*) FROM c",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(n, 50);
    assert!(ops.load(Ordering::SeqCst) > 0);
    db.progress_handler(i32::MAX, Some(|| false))?;
    ih.interrupt();
    assert!(db.is_interrupted());
    assert_eq!(db.query_row("SELECT 1", [], |r| r.get::<_, i32>(0))?, 1);

    // Pragma case insensitivity, cache preservation, and NUL guards.
    db.set_prepared_statement_cache_capacity(1);
    {
        let mut cached = db.prepare_cached("SELECT 55")?;
        assert_eq!(cached.query_row([], |r| r.get::<_, i32>(0))?, 55);
    }
    // (rusqlite's `extra_check` looks for the name as it is written)
    let upper = db.pragma_query_one::<i64>(None, "USER_VERSION");
    if cfg!(feature = "extra_check") {
        assert!(upper.is_err());
    } else {
        assert_eq!(upper?, 0);
    }
    assert!(matches!(db.pragma_update(None, "user_version", "1\0;"), Err(Error::NulError(_))));
    assert!(matches!(db.pragma_query_one::<i64>(Some("m\0ain"), "user_version"), Err(Error::NulError(_))));

    // Blob seek overflow guards.
    db.execute_batch("CREATE TABLE bt(b BLOB); INSERT INTO bt VALUES (zeroblob(8));")?;
    let rowid = db.last_insert_rowid();
    let mut blob = db.blob_open(::ox_rusqlite::MAIN_DB, "bt", "b", rowid, true)?;
    assert!(blob.seek(SeekFrom::Start(u64::MAX)).is_err());
    assert!(blob.seek(SeekFrom::Current(i64::MAX)).is_err());
    assert!(blob.seek(SeekFrom::End(i64::MIN)).is_err());
    Ok(())
}

#[test]
fn vtab_unwind_safety_and_error_reuse() -> Result<()> {
    use ::ox_rusqlite::vtab::{Context, CreateVTab, Filters, IndexInfo, Module, VTab, VTabConnection, VTabCursor, VTabKind};
    use std::borrow::Cow;
    use std::ffi::CStr;

    struct BoomTab;
    struct BoomCur { drop_panics: bool, eof_panics: bool }
    impl VTab for BoomTab {
        type Aux = ();
        type Cursor<'a> = BoomCur;
        fn connect(_: &mut VTabConnection<'_>, _: Option<&()>, _: &str, _: &str, _: &str, args: &[&str]) -> Result<(Cow<'static, CStr>, Self)> {
            let _ = args;
            Ok((Cow::Borrowed(c"CREATE TABLE x(a)"), BoomTab))
        }
        fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
            Ok(true)
        }
        fn open(&self) -> Result<Self::Cursor<'_>> {
            Ok(BoomCur { drop_panics: true, eof_panics: false })
        }
    }
    impl CreateVTab for BoomTab {
        const KIND: VTabKind = VTabKind::Default;
        fn destroy(&self) -> Result<()> {
            panic!("boom destroy")
        }
    }
    impl VTabCursor for BoomCur {
        fn filter(&mut self, _: std::ffi::c_int, _: Option<&CStr>, args: &Filters<'_>) -> Result<()> {
            self.eof_panics = !args.is_empty();
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            Ok(())
        }
        fn eof(&self) -> bool {
            if self.eof_panics { panic!("boom eof"); }
            true
        }
        fn column(&self, ctx: &mut Context<'_>, _: std::ffi::c_int) -> Result<()> {
            ctx.set_result(1i64)
        }
        fn rowid(&self) -> Result<i64> {
            Ok(1)
        }
    }
    impl Drop for BoomCur {
        fn drop(&mut self) {
            if self.drop_panics {
                panic!("boom cursor drop");
            }
        }
    }

    let db = conn();
    const MODULE: Module<BoomTab> = Module::read_only_module();
    db.create_module("boom", &MODULE, None)?;
    db.execute_batch("CREATE VIRTUAL TABLE bt USING boom()")?;
    assert_eq!(db.query_row("SELECT count(*) FROM bt WHERE a = 1", [], |r| r.get::<_, i64>(0))?, 0);
    assert!(db.execute_batch("DROP TABLE bt").is_err());
    Ok(())
}

#[cfg(feature = "time")]
#[test]
fn offset_datetime_non_ascii_byte_boundary() -> Result<()> {
    let db = conn();
    let res: Result<::time::OffsetDateTime> = db.query_row("SELECT '2026-01-' || char(233)", [], |r| r.get(0));
    assert!(matches!(res, Err(Error::FromSqlConversionFailure(_, _, _))));
    Ok(())
}

/// Text that is not UTF-8 is text that is no time (of the other types of
/// `time` it is an error of its encoding), and a blob is no text.
#[cfg(feature = "time")]
#[test]
fn offset_datetime_of_text_that_is_not_utf8() -> Result<()> {
    let db = conn();
    for hex in ["ff", "323032362d30312d303120ff303a30303a3030", "323032362d30312d30312031303a30303a30302bff"] {
        let sql = format!("SELECT CAST(x'{hex}' AS TEXT)");
        let res: Result<::time::OffsetDateTime> = db.query_row(&sql, [], |r| r.get(0));
        assert!(matches!(res, Err(Error::FromSqlConversionFailure(0, Type::Text, _))), "{hex}: {res:?}");
        let res: Result<::time::PrimitiveDateTime> = db.query_row(&sql, [], |r| r.get(0));
        assert!(matches!(res, Err(Error::Utf8Error(0, _))), "{hex}: {res:?}");
    }
    let res: Result<::time::OffsetDateTime> = db.query_row("SELECT x'323032362d30312d3031'", [], |r| r.get(0));
    assert!(matches!(res, Err(Error::InvalidColumnType(0, _, Type::Blob))), "{res:?}");
    for (text, unix) in [("2026-01-02 03:04:05+01:00", 1767319445), ("2026-01-02T03:04", 1767323040), ("2026-01-02 03:04:05:000 +01:00", 1767319445)] {
        let t: ::time::OffsetDateTime = db.query_row("SELECT ?1", [text], |r| r.get(0)).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(t.unix_timestamp(), unix, "{text}");
    }
    Ok(())
}

/// A value longer than SQLite takes (and than C's int counts) is SQLite's
/// error, bound or a function's result: not a panic, and the parameter is
/// NULL (ox-sqlite issues 34 and 35).
#[test]
fn a_value_too_big_is_an_error() {
    use ox_rusqlite::functions::FunctionFlags;
    use ox_rusqlite::types::{Assign, ToSql};
    struct Big(Vec<u8>, bool);
    impl ToSql for Big {
        fn to_sql(&self, a: Assign<'_>) -> ox_rusqlite::Result<()> {
            if self.1 { ValueRef::Text(&self.0) } else { ValueRef::Blob(&self.0) }.to_sql(a)
        }
    }
    let code = |e: ox_rusqlite::Error| (e.sqlite_error().expect("SQLite's error").extended_code.get(), e.to_string());
    let db = Connection::open_in_memory().unwrap();
    for text in [false, true] {
        // (zero pages, never read)
        let big = Big(vec![0; (1 << 31) + 16], text);
        let mut st = db.prepare("SELECT typeof(?1)").unwrap();
        st.raw_bind_parameter(1, "old").unwrap();
        assert_eq!(code(st.raw_bind_parameter(2, &big).unwrap_err()).0, 25);
        assert_eq!(code(st.raw_bind_parameter(1, &big).unwrap_err()), (18, "string or blob too big".to_string()));
        assert_eq!(st.raw_query().next().unwrap().unwrap().get::<_, String>(0).unwrap(), "null");
        db.create_scalar_function("big", 0, FunctionFlags::SQLITE_UTF8, move |_| {
            let v = vec![0; (1 << 31) + 16];
            Ok(if text { Value::Text(String::from_utf8(v).unwrap()) } else { Value::Blob(v) })
        })
        .unwrap();
        let e = db.query_row("SELECT length(big())", [], |r| r.get::<_, i64>(0)).unwrap_err();
        assert_eq!(code(e), (18, "string or blob too big".to_string()));
    }
    // (SQL too: the text is Rust's, of the length that is no `i32`)
    let sql = String::from_utf8(vec![0; 1 << 31]).unwrap();
    let e = db.prepare(&sql).unwrap_err();
    assert_eq!(code(e), (18, i32::try_from(sql.len()).unwrap_err().to_string()));
}

/// A panic in a hook is caught and the statement goes on, as in rusqlite
/// (ox-sqlite issue 60): it neither rolls the commit back nor interrupts.
#[test]
fn a_panic_in_a_hook_changes_nothing() -> Result<()> {
    let count = |db: &Connection| db.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0));
    let mut db = conn();
    db.execute_batch("CREATE TABLE t(a)")?;
    db.commit_hook(Some(|| -> bool { panic!("commit") }))?;
    assert_eq!(db.execute("INSERT INTO t VALUES (1)", [])?, 1);
    db.execute_batch("BEGIN; INSERT INTO t VALUES (2); COMMIT")?;
    assert_eq!(count(&db)?, 2);
    db.commit_hook(None::<fn() -> bool>)?;

    db.progress_handler(1, Some(|| -> bool { panic!("progress") }))?;
    assert_eq!(count(&db)?, 2);
    // (beside an interrupt handle's flag)
    let handle = db.get_interrupt_handle();
    db.progress_handler(1, Some(|| -> bool { panic!("progress") }))?;
    assert_eq!(count(&db)?, 2);
    drop(handle);

    let path = std::env::temp_dir().join(format!("ox-wal-hook-{}.db", std::process::id()));
    let mut db = Connection::open(&path)?;
    db.query_row("PRAGMA journal_mode=wal", [], |_| Ok(()))?;
    db.execute_batch("CREATE TABLE t(a)")?;
    db.wal_hook(Some(|_: &mut ::ox_rusqlite::hooks::Wal<'_>, _: i32| -> Result<()> { panic!("wal") }))?;
    let r = db.execute("INSERT INTO t VALUES (1)", []);
    let n = count(&db);
    drop(db);
    std::fs::remove_file(&path).unwrap();
    assert_eq!((r?, n?), (1, 1));
    Ok(())
}

/// A panic in a virtual table's method is the statement's error, with its
/// message as in rusqlite, and the table can be used after it.
#[test]
fn an_error_of_an_open_has_its_extended_code() {
    let dir = std::env::temp_dir().join(format!("ox-sqlite-open-code-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // (1550: SQLITE_CANTOPEN_SYMLINK)
    let code = |path: &std::path::Path, flags| {
        Connection::open_with_flags(path, OpenFlags::default() | flags).unwrap_err().sqlite_extended_error_code()
    };
    assert_eq!(code(&dir.join("no/t.db"), OpenFlags::empty()), Some(14));
    #[cfg(unix)]
    {
        Connection::open(dir.join("t.db")).unwrap().execute_batch("CREATE TABLE t(a)").unwrap();
        std::os::unix::fs::symlink("t.db", dir.join("l.db")).unwrap();
        assert_eq!(code(&dir.join("l.db"), OpenFlags::SQLITE_OPEN_NOFOLLOW), Some(1550));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_panic_in_a_virtual_table_is_an_error() -> Result<()> {
    use ::ox_rusqlite::vtab::{
        Context, CreateVTab, Filters, IndexInfo, Inserts, Module, TransactionVTab, UpdateVTab, Updates, VTab, VTabConnection, VTabCursor, VTabKind,
    };
    use std::borrow::Cow;
    use std::ffi::{CStr, c_int};
    use std::sync::Mutex;

    // the method that panics
    static AT: Mutex<&str> = Mutex::new("");
    fn at(method: &str) {
        let hit = *AT.lock().unwrap() == method;
        if hit {
            HITS.fetch_add(1, Ordering::Relaxed);
        }
        assert!(!hit, "{method}");
    }
    use std::sync::atomic::{AtomicUsize, Ordering};
    static HITS: AtomicUsize = AtomicUsize::new(0);
    struct Tab;
    struct Cur(i64);
    impl VTab for Tab {
        type Aux = ();
        type Cursor<'a> = Cur;
        fn connect(_: &mut VTabConnection<'_>, _: Option<&()>, _: &str, _: &str, _: &str, _: &[&str]) -> Result<(Cow<'static, CStr>, Self)> {
            at("connect");
            Ok((Cow::Borrowed(c"CREATE TABLE x(a)"), Tab))
        }
        fn best_index(&self, _: &mut IndexInfo) -> Result<bool> {
            at("best_index");
            Ok(true)
        }
        fn open(&self) -> Result<Cur> {
            at("open");
            Ok(Cur(1))
        }
    }
    impl VTabCursor for Cur {
        fn filter(&mut self, _: c_int, _: Option<&CStr>, _: &Filters<'_>) -> Result<()> {
            at("filter");
            Ok(())
        }
        fn next(&mut self) -> Result<()> {
            at("next");
            self.0 += 1;
            Ok(())
        }
        fn eof(&self) -> bool {
            at("eof");
            self.0 > 2
        }
        fn column(&self, ctx: &mut Context<'_>, _: c_int) -> Result<()> {
            at("column");
            ctx.set_result(self.0)
        }
        fn rowid(&self) -> Result<i64> {
            at("rowid");
            Ok(self.0)
        }
    }
    impl CreateVTab for Tab {
        const KIND: VTabKind = VTabKind::Default;
        fn create(
            db: &mut VTabConnection<'_>,
            aux: Option<&()>,
            module: &str,
            database: &str,
            table: &str,
            args: &[&str],
        ) -> Result<(Cow<'static, CStr>, Self)> {
            at("create");
            Self::connect(db, aux, module, database, table, args)
        }
        fn destroy(&self) -> Result<()> {
            at("destroy");
            Ok(())
        }
    }
    impl UpdateVTab for Tab {
        fn delete(&mut self, _: ValueRef<'_>) -> Result<()> {
            at("delete");
            Ok(())
        }
        fn insert(&mut self, _: &Inserts<'_>) -> Result<i64> {
            at("insert");
            Ok(3)
        }
        fn update(&mut self, _: &Updates<'_>) -> Result<()> {
            at("update");
            Ok(())
        }
    }
    impl TransactionVTab for Tab {
        fn begin(&mut self) -> Result<()> {
            at("begin");
            Ok(())
        }
        fn sync(&mut self) -> Result<()> {
            at("sync");
            Ok(())
        }
        fn commit(&mut self) -> Result<()> {
            at("commit");
            Ok(())
        }
        fn rollback(&mut self) -> Result<()> {
            at("rollback");
            Ok(())
        }
    }

    const MODULE: Module<Tab> = Module::update_module_with_tx();
    let db = conn();
    db.create_module("tab", &MODULE, None)?;
    db.execute_batch("CREATE VIRTUAL TABLE v USING tab()")?;
    let sum = || db.query_row("SELECT sum(a + rowid) FROM v", [], |r| r.get::<_, i64>(0));
    for (method, sql) in [
        ("create", "CREATE VIRTUAL TABLE w USING tab()"),
        ("connect", "CREATE VIRTUAL TABLE w USING tab()"),
        ("best_index", "SELECT a FROM v"),
        ("open", "SELECT a FROM v"),
        ("filter", "SELECT a FROM v"),
        ("next", "SELECT a FROM v"),
        ("column", "SELECT a FROM v"),
        ("rowid", "SELECT rowid FROM v"),
        ("insert", "INSERT INTO v VALUES (1)"),
        ("update", "UPDATE v SET a = 1"),
        ("delete", "DELETE FROM v"),
        ("begin", "INSERT INTO v VALUES (1)"),
        ("sync", "INSERT INTO v VALUES (1)"),
        ("destroy", "DROP TABLE v"),
    ] {
        *AT.lock().unwrap() = method;
        let all = || -> Result<()> {
            let mut st = db.prepare(sql)?;
            let mut rows = st.raw_query();
            while rows.next()?.is_some() {}
            Ok(())
        };
        let e = all().expect_err(method);
        *AT.lock().unwrap() = "";
        // (SQLite does not take the message of a table it could not drop)
        let message = if method == "destroy" { "SQL logic error" } else { "unwinding panic" };
        assert_eq!(e.to_string(), message, "{method}");
        assert_eq!(sum()?, 6, "{method}");
    }
    // where there is no error to give: a cursor is at its end, and SQLite does
    // not ask how a commit or a rollback of a table went
    for (method, sql, changed) in [
        ("eof", "SELECT a FROM v", 0),
        ("commit", "INSERT INTO v VALUES (1)", 1),
        ("rollback", "BEGIN; INSERT INTO v VALUES (1); ROLLBACK", 1),
    ] {
        *AT.lock().unwrap() = method;
        HITS.store(0, Ordering::Relaxed);
        let before = db.total_changes();
        let r = db.execute_batch(sql);
        *AT.lock().unwrap() = "";
        assert_eq!(r, Ok(()), "{method}");
        assert!(HITS.load(Ordering::Relaxed) > 0, "{method}");
        assert_eq!(db.total_changes() - before, changed, "{method}");
        assert_eq!(sum()?, 6, "{method}");
    }
    db.execute_batch("DROP TABLE v")
}

/// `Rows` shows a row only while it is at one: not before the first, after
/// an error in the middle, or after the last.
/// The values of the row before are never those of the next.
#[test]
fn rows_at_no_row_show_none() {
    use ::ox_rusqlite::fallible_streaming_iterator::FallibleStreamingIterator;
    let db = conn();
    db.execute_batch("CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 'one'), (2, NULL), (-9223372036854775808, 'low'), (4, x'0405');").unwrap();
    let mut s = db.prepare("SELECT abs(a), b FROM t ORDER BY rowid").unwrap();
    let mut rows = s.query([]).unwrap();
    assert!(rows.get().is_none());
    rows.advance().unwrap();
    let r = rows.get().unwrap();
    assert_eq!((r.get::<_, i64>(0).unwrap(), r.get::<_, Option<String>>(1).unwrap()), (1, Some("one".into())));
    // (a panic of the program's own between two rows changes nothing)
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rows.get().unwrap();
        panic!("between two rows");
    }));
    assert!(panicked.is_err());
    assert_eq!(rows.get().unwrap().get::<_, i64>(0).unwrap(), 1);
    rows.advance().unwrap();
    let r = rows.get().unwrap();
    assert_eq!((r.get::<_, i64>(0).unwrap(), r.get::<_, Option<String>>(1).unwrap()), (2, None));
    // (the third row's `abs` overflows)
    assert!(rows.advance().is_err());
    assert!(rows.get().is_none());
    drop(rows);
    let mut s = db.prepare("SELECT b FROM t WHERE a > 1 ORDER BY rowid").unwrap();
    let mut rows = s.query([]).unwrap();
    rows.advance().unwrap();
    assert_eq!(rows.get().unwrap().get::<_, Option<Vec<u8>>>(0).unwrap(), None);
    rows.advance().unwrap();
    assert_eq!(rows.get().unwrap().get::<_, Vec<u8>>(0).unwrap(), [4, 5]);
    rows.advance().unwrap();
    assert!(rows.get().is_none());
}
