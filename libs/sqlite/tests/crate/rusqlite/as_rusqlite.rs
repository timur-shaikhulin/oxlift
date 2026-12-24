//! Calls that differed from rusqlite's: what a pragma's helper asks of the
//! database, statements run by `execute`, the texts of errors, savepoints'
//! names, parameters from an iterator.
#![forbid(unsafe_code)]

use ::ox_rusqlite::{Connection, DropBehavior, Error, ErrorCode, params, params_from_iter};

fn memory() -> Connection {
    Connection::open_in_memory().unwrap()
}

/// A folder of this test's own, removed at its end.
struct Folder(std::path::PathBuf);
impl Folder {
    fn new(name: &str) -> Folder {
        let d = std::env::temp_dir().join(format!("ox-as-rusqlite-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Folder(d)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn failure(e: &Error) -> (ErrorCode, i32, Option<&str>) {
    match e {
        Error::SqliteFailure(e, m) => (e.code, e.extended_code, m.as_deref()),
        e => panic!("{e:?}"),
    }
}

/// A pragma's helper runs the pragma and nothing else.
#[test]
#[cfg(not(feature = "extra_check"))]
fn a_pragma_reads_nothing_else() {
    let d = Folder::new("pragma");
    let file = d.0.join("a.db");
    let mut x = Connection::open(&file).unwrap();
    x.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())).unwrap();
    x.execute_batch("CREATE TABLE t(a)").unwrap();
    let y = Connection::open(&file).unwrap();
    for (name, value) in [("defer_foreign_keys", 1), ("foreign_keys", 1), ("cache_size", 100), ("busy_timeout", 50)] {
        let tx = x.transaction().unwrap();
        tx.pragma_update(None, name, value).unwrap();
        assert_eq!(tx.transaction_state(None::<&str>).unwrap(), ::ox_rusqlite::TransactionState::None, "{name}");
        y.execute("INSERT INTO t VALUES(1)", []).unwrap();
        tx.execute("INSERT INTO t VALUES(2)", []).unwrap();
        tx.commit().unwrap();
    }

    // a pragma that needs no file is set though the file cannot be read
    let b = d.0.join("b.db");
    let x = Connection::open(&b).unwrap();
    x.execute_batch("CREATE TABLE t(a); BEGIN EXCLUSIVE").unwrap();
    let y = Connection::open(&b).unwrap();
    y.busy_timeout(std::time::Duration::ZERO).unwrap();
    y.pragma_update(None, "foreign_keys", true).unwrap();
    y.pragma_update(None, "busy_timeout", 5000).unwrap();

    // SQLite ignores a pragma it does not know
    let c = memory();
    c.pragma_update(None, "nope", 1).unwrap();
    assert!(matches!(c.pragma_query_value(None, "nope", |r| r.get::<_, i64>(0)), Err(Error::QueryReturnedNoRows)));
    for bad in ["", "a b", "a;b", "a\0"] {
        let e = c.pragma_update(None, bad, 1).unwrap_err();
        assert_eq!(failure(&e), (ErrorCode::ApiMisuse, 21, Some(&*format!("Invalid pragma \"{bad}\""))));
    }
}

/// With `extra_check` a pragma must be one of the library's, and a query is
/// not executed.
#[test]
#[cfg(feature = "extra_check")]
fn extra_check_checks() {
    let c = memory();
    let e = c.pragma_update(None, "nope", 1).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ApiMisuse, 21, Some("Invalid pragma \"nope\"")));
    assert_eq!(c.execute("SELECT 1 WHERE 0", []).unwrap_err(), Error::ExecuteReturnedResults);
}

/// A statement that could give rows and gives none is executed.
#[test]
#[cfg(not(feature = "extra_check"))]
fn execute_runs_what_gives_no_row() {
    let c = memory();
    c.execute_batch("CREATE TABLE t(a); INSERT INTO t VALUES(1), (2)").unwrap();
    for sql in ["PRAGMA optimize", "PRAGMA foreign_key_check", "SELECT 1 WHERE 0"] {
        assert_eq!(c.execute(sql, []).unwrap(), 2, "{sql}");
    }
    assert_eq!(c.execute("SELECT a FROM t", []).unwrap_err(), Error::ExecuteReturnedResults);
    let e = c.execute("SELECT abs(-9223372036854775808)", []).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::Unknown, 1, Some("integer overflow")));
}

/// A failed open tells the library's reason.
#[test]
fn an_opens_error_tells_why() {
    let d = Folder::new("open");
    let file = d.0.join("no").join("a.db");
    let e = Connection::open(&file).unwrap_err();
    let text = format!("unable to open database file: {}", file.display());
    assert_eq!(failure(&e), (ErrorCode::CannotOpen, 14, Some(&*text)));
    let e = Connection::open("file:x?vfs=nope").unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::Unknown, 1, Some("no such vfs: nope")));
    let e = Connection::open("file:x?mode=nope").unwrap_err();
    assert_eq!(failure(&e).2, Some("no such access mode: nope"));
}

/// Parameters are bound one at a time, up to the first one too many.
#[test]
fn an_iterator_is_not_read_past_the_parameters() {
    let c = memory();
    let mut s = c.prepare("SELECT ?1, ?2").unwrap();
    let mut asked = 0;
    let r = s.query(params_from_iter((1i64..).inspect(|_| asked += 1))).map(|_| ());
    assert_eq!(r.unwrap_err(), Error::InvalidParameterCount(3, 2));
    assert_eq!(asked, 3);
    assert!(matches!(s.query(params![u64::MAX]), Err(Error::ToSqlConversionFailure(_))));
    // too few: those there are, are bound
    let mut s = c.prepare("SELECT ?1, ?2").unwrap();
    assert_eq!(s.query([1]).map(|_| ()).unwrap_err(), Error::InvalidParameterCount(1, 2));
    assert_eq!(s.expanded_sql().unwrap(), "SELECT 1, NULL");
    let e = s.raw_bind_parameter(1usize << 40, 1).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::ParameterOutOfRange, 25, Some("column index out of range")));
}

/// Every savepoint without a name has the same one.
#[test]
fn savepoints_are_named_as_rusqlite_names_them() {
    let mut c = memory();
    c.execute_batch("CREATE TABLE t(a)").unwrap();
    {
        let s = c.savepoint().unwrap();
        s.execute("INSERT INTO t VALUES(0)", []).unwrap();
        s.execute_batch("ROLLBACK TO _rusqlite_sp").unwrap();
        s.commit().unwrap();
    }
    {
        let mut outer = c.savepoint().unwrap();
        {
            let mut inner = outer.savepoint().unwrap();
            inner.set_drop_behavior(DropBehavior::Ignore);
            inner.execute("INSERT INTO t VALUES(1)", []).unwrap();
        }
        // (it releases the inner one, the last of that name)
        outer.commit().unwrap();
    }
    assert!(!c.is_autocommit());
    c.execute_batch("ROLLBACK").unwrap();
    assert_eq!(c.query_row("SELECT count(*) FROM t", [], |r| r.get::<_, i64>(0)).unwrap(), 0);

    // nested ones still end one by one
    {
        let mut tx = c.transaction().unwrap();
        let mut a = tx.savepoint().unwrap();
        a.execute("INSERT INTO t VALUES(1)", []).unwrap();
        {
            let b = a.savepoint().unwrap();
            b.execute("INSERT INTO t VALUES(2)", []).unwrap();
        }
        {
            let b = a.savepoint_with_name("a \"b\"").unwrap();
            b.execute("INSERT INTO t VALUES(3)", []).unwrap();
            b.commit().unwrap();
        }
        a.commit().unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(c.query_row("SELECT group_concat(a) FROM t", [], |r| r.get::<_, String>(0)).unwrap(), "1,3");
    assert!(matches!(c.savepoint_with_name("select"), Err(Error::SqlInputError { .. })));
    assert!(c.savepoint_with_name("").is_err());
    assert!(c.is_autocommit());
}

/// Only a `SqliteFailure` has a library's error.
#[test]
fn a_syntax_error_has_no_sqlite_error() {
    let c = memory();
    let e = c.prepare("SELEC 1").unwrap_err();
    assert!(matches!(e, Error::SqlInputError { .. }));
    assert_eq!((e.sqlite_error(), e.sqlite_error_code(), e.sqlite_extended_error_code()), (None, None, None));
}

/// Errors with rusqlite's codes and texts.
#[test]
fn errors_say_what_rusqlites_say() {
    let mut c = memory();
    let e = c.serialize("nope").map(|_| ()).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::OutOfMemory, 7, Some("out of memory")));
    let e = c.db_config(::ox_rusqlite::config::DbConfig::SQLITE_DBCONFIG_FP_DIGITS).unwrap_err();
    assert_eq!(failure(&e), (ErrorCode::Unknown, 1, None));
}
